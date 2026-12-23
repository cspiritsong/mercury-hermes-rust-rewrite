//! Walk each module body. Every statement is recorded, or it is an error.

use crate::expr::{Binding, Context, PACKAGE, Symbols, full_module, kind, list, text};
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use pyo3::types::{PyBytes, PyString};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

/// Shipped unchanged by the route (`tools`) or a test harness (`testing`): only their class names
/// are recorded, so that the coverage report can name them.
const NAMES_ONLY: [&str; 2] = ["testing", "tools"];

fn refused(module: &str, node: &Bound<'_, PyAny>, what: &str) -> PyErr {
    let line = node
        .getattr("lineno")
        .and_then(|line| line.extract::<usize>())
        .unwrap_or(0);
    PyValueError::new_err(format!("{module}.py line {line}: unsupported {what}"))
}

fn import_source(node: &Bound<'_, PyAny>) -> PyResult<String> {
    let module: Option<String> = node.getattr("module")?.extract()?;
    let level: usize = node.getattr("level")?.extract()?;
    Ok(match (level, module) {
        (0, Some(module)) => module,
        (1, Some(module)) => format!("{PACKAGE}.{module}"),
        _ => PACKAGE.to_owned(),
    })
}

fn bind_import(node: &Bound<'_, PyAny>, table: &mut BTreeMap<String, Binding>) -> PyResult<()> {
    let from_import = kind(node)? == "ImportFrom";
    for alias in list(node, "names")? {
        let name = text(&alias, "name")?;
        let renamed: Option<String> = alias.getattr("asname")?.extract()?;
        if !from_import {
            let local =
                renamed.unwrap_or_else(|| name.split('.').next().unwrap_or(&name).to_owned());
            table.insert(local, Binding::Module(name));
            continue;
        }
        let source = import_source(node)?;
        let local = renamed.unwrap_or_else(|| name.clone());
        // `from . import x` binds a submodule.
        let binding = if source == PACKAGE && node.getattr("module")?.is_none() {
            Binding::Module(format!("{PACKAGE}.{name}"))
        } else {
            Binding::Imported {
                module: source,
                name,
            }
        };
        table.insert(local, binding);
    }
    Ok(())
}

fn bindings(tree: &Bound<'_, PyAny>) -> PyResult<BTreeMap<String, Binding>> {
    let mut table = BTreeMap::new();
    for statement in list(tree, "body")? {
        match kind(&statement)?.as_str() {
            "Import" | "ImportFrom" => bind_import(&statement, &mut table)?,
            "ClassDef" | "FunctionDef" | "AsyncFunctionDef" => {
                table.insert(text(&statement, "name")?, Binding::Local);
            }
            "Assign" => {
                for target in list(&statement, "targets")? {
                    if kind(&target)? == "Name" {
                        table.insert(text(&target, "id")?, Binding::Local);
                    }
                }
            }
            "AnnAssign" => {
                let target = statement.getattr("target")?;
                if kind(&target)? == "Name" {
                    table.insert(text(&target, "id")?, Binding::Local);
                }
            }
            _ => {}
        }
    }
    Ok(table)
}

/// The same indentation rule as the CPython compiler uses for `__doc__`.
fn clean_docstring(py: Python<'_>, raw: &str) -> PyResult<String> {
    let expanded: String = PyString::new(py, raw)
        .call_method0("expandtabs")?
        .extract()?;
    let mut lines = expanded.split('\n');
    let first = lines.next().unwrap_or_default().trim_start_matches(' ');
    let rest: Vec<&str> = lines.collect();
    let margin = rest
        .iter()
        .filter_map(|line| line.find(|character| character != ' '))
        .min()
        .unwrap_or(0);
    let mut cleaned = first.to_owned();
    for line in rest {
        let indent = line
            .len()
            .saturating_sub(line.trim_start_matches(' ').len());
        cleaned.push('\n');
        cleaned.push_str(line.get(indent.min(margin)..).unwrap_or_default());
    }
    Ok(cleaned)
}

fn string_statement(statement: &Bound<'_, PyAny>) -> PyResult<Option<String>> {
    if kind(statement)? != "Expr" {
        return Ok(None);
    }
    let value = statement.getattr("value")?;
    if kind(&value)? != "Constant" {
        return Ok(None);
    }
    Ok(value.getattr("value")?.extract::<String>().ok())
}

fn is_ellipsis_statement(statement: &Bound<'_, PyAny>) -> PyResult<bool> {
    if kind(statement)? != "Expr" {
        return Ok(false);
    }
    let value = statement.getattr("value")?;
    if kind(&value)? != "Constant" {
        return Ok(false);
    }
    Ok(kind(&value.getattr("value")?)? == "ellipsis")
}

fn method(context: &Context<'_, '_>, node: &Bound<'_, PyAny>) -> PyResult<Value> {
    let mut role = "method".to_owned();
    for decorator in list(node, "decorator_list")? {
        if kind(&decorator)? == "Name" {
            role = text(&decorator, "id")?;
        } else {
            role = context.encode(&decorator)?.to_string();
        }
    }
    Ok(json!({ "name": text(node, "name")?, "role": role }))
}

fn decorator(context: &Context<'_, '_>, node: &Bound<'_, PyAny>) -> PyResult<Value> {
    if kind(node)? != "Call" {
        return Ok(json!({ "func": context.encode(node)?, "kwargs": {} }));
    }
    Ok(json!({
        "func": context.encode(&node.getattr("func")?)?,
        "kwargs": context.keywords(node)?,
    }))
}

fn encoded(
    context: &Context<'_, '_>,
    node: &Bound<'_, PyAny>,
    list_name: &str,
) -> PyResult<Vec<Value>> {
    list(node, list_name)?
        .iter()
        .map(|item| context.encode(item))
        .collect()
}

fn decorators(context: &Context<'_, '_>, node: &Bound<'_, PyAny>) -> PyResult<Vec<Value>> {
    list(node, "decorator_list")?
        .iter()
        .map(|item| decorator(context, item))
        .collect()
}

#[derive(Default)]
struct Body {
    doc: Option<String>,
    fields: Vec<Value>,
    methods: Vec<Value>,
    assigns: Vec<Value>,
    classes: Vec<Value>,
}

fn annotated(context: &Context<'_, '_>, node: &Bound<'_, PyAny>) -> PyResult<Value> {
    let target = node.getattr("target")?;
    if kind(&target)? != "Name" {
        return Err(refused(context.module, node, "annotated target"));
    }
    let value = node.getattr("value")?;
    let default = if value.is_none() {
        Value::Null
    } else {
        context.encode(&value)?
    };
    Ok(json!({
        "name": text(&target, "id")?,
        "annotation": context.encode(&node.getattr("annotation")?)?,
        "default": default,
    }))
}

fn assigned(context: &Context<'_, '_>, node: &Bound<'_, PyAny>) -> PyResult<Value> {
    let targets = list(node, "targets")?;
    let [target] = targets.as_slice() else {
        return Err(refused(context.module, node, "chained assignment"));
    };
    if kind(target)? != "Name" {
        return Err(refused(context.module, node, "assignment target"));
    }
    Ok(json!({
        "name": text(target, "id")?,
        "value": context.encode(&node.getattr("value")?)?,
    }))
}

fn class_statement(
    context: &Context<'_, '_>,
    statement: &Bound<'_, PyAny>,
    position: usize,
    body: &mut Body,
) -> PyResult<()> {
    if let Some(docstring) = string_statement(statement)? {
        // Later strings are attribute docstrings; they do not exist at run time.
        if position == 0 {
            body.doc = Some(clean_docstring(context.py, &docstring)?);
        }
        return Ok(());
    }
    if is_ellipsis_statement(statement)? {
        return Ok(());
    }
    match kind(statement)?.as_str() {
        "AnnAssign" => body.fields.push(annotated(context, statement)?),
        "Assign" => body.assigns.push(assigned(context, statement)?),
        "FunctionDef" | "AsyncFunctionDef" => body.methods.push(method(context, statement)?),
        "ClassDef" => body.classes.push(class(context, statement)?),
        "Pass" => {}
        other => return Err(refused(context.module, statement, other)),
    }
    Ok(())
}

fn class(context: &Context<'_, '_>, node: &Bound<'_, PyAny>) -> PyResult<Value> {
    let mut body = Body::default();
    for (position, statement) in list(node, "body")?.iter().enumerate() {
        class_statement(context, statement, position, &mut body)?;
    }
    if !list(node, "keywords")?.is_empty() {
        return Err(refused(context.module, node, "class keyword"));
    }
    Ok(json!({
        "kind": "class",
        "name": text(node, "name")?,
        "bases": encoded(context, node, "bases")?,
        "decorators": decorators(context, node)?,
        "doc": body.doc,
        "fields": body.fields,
        "methods": body.methods,
        "assigns": body.assigns,
        "classes": body.classes,
    }))
}

fn type_checking_only(context: &Context<'_, '_>, node: &Bound<'_, PyAny>) -> PyResult<()> {
    let test = node.getattr("test")?;
    if kind(&test)? == "Name" && text(&test, "id")? == "TYPE_CHECKING" {
        return Ok(());
    }
    Err(refused(context.module, node, "conditional statement"))
}

fn module_statement(
    context: &Context<'_, '_>,
    statement: &Bound<'_, PyAny>,
    items: &mut Vec<Value>,
) -> PyResult<()> {
    if string_statement(statement)?.is_some() {
        return Ok(());
    }
    match kind(statement)?.as_str() {
        "Import" | "ImportFrom" => {}
        "ClassDef" => items.push(class(context, statement)?),
        "FunctionDef" | "AsyncFunctionDef" => {
            items.push(json!({ "kind": "function", "name": text(statement, "name")? }));
        }
        "Assign" => {
            let mut item = assigned(context, statement)?;
            item["kind"] = json!("assign");
            items.push(item);
        }
        "AnnAssign" => {
            let field = annotated(context, statement)?;
            items.push(
                json!({ "kind": "assign", "name": field["name"], "value": field["default"] }),
            );
        }
        "If" => type_checking_only(context, statement)?,
        "Expr" => items.push(json!({
            "kind": "statement",
            "value": context.encode(&statement.getattr("value")?)?,
        })),
        other => return Err(refused(context.module, statement, other)),
    }
    Ok(())
}

/// Every `class` statement in the file, at any depth.
fn all_classes<'py>(py: Python<'py>, tree: &Bound<'py, PyAny>) -> PyResult<Vec<Bound<'py, PyAny>>> {
    let ast = py.import("ast")?;
    let mut found = Vec::new();
    for node in ast.call_method1("walk", (tree,))?.try_iter()? {
        let node = node?;
        if kind(&node)? == "ClassDef" {
            found.push(node);
        }
    }
    Ok(found)
}

fn count_classes(items: &[Value]) -> usize {
    items
        .iter()
        .filter(|item| item["kind"] == "class")
        .map(|item| {
            let nested = item["classes"].as_array().map_or(&[][..], Vec::as_slice);
            count_classes(nested).saturating_add(1)
        })
        .sum()
}

/// Names, bases and decorators only, for the modules that are not generated.
fn names_only(context: &Context<'_, '_>, tree: &Bound<'_, PyAny>) -> PyResult<Vec<Value>> {
    let mut items = Vec::new();
    for node in all_classes(context.py, tree)? {
        items.push(json!({
            "kind": "class",
            "name": text(&node, "name")?,
            "bases": encoded(context, &node, "bases")?,
            "decorators": decorators(context, &node)?,
        }));
    }
    Ok(items)
}

fn module_items(context: &Context<'_, '_>, tree: &Bound<'_, PyAny>) -> PyResult<Vec<Value>> {
    if NAMES_ONLY.contains(&context.module) {
        return names_only(context, tree);
    }
    let mut items = Vec::new();
    for statement in list(tree, "body")? {
        module_statement(context, &statement, &mut items)?;
    }
    let total = all_classes(context.py, tree)?.len();
    let recorded = count_classes(&items);
    if total != recorded {
        return Err(PyValueError::new_err(format!(
            "{}.py has {total} classes but {recorded} are reachable from the module body",
            context.module
        )));
    }
    Ok(items)
}

/// One entry per imported name, so that the generator can repeat each re-export.
fn imports(context: &Context<'_, '_>) -> PyResult<Vec<Value>> {
    let Some(table) = context.symbols.get(context.module) else {
        return Ok(Vec::new());
    };
    let mut found = Vec::new();
    for (local, binding) in table {
        if matches!(binding, Binding::Imported { .. }) {
            let target = context.resolve_name(local)?;
            found.push(json!({ "name": local, "target": target }));
        }
    }
    Ok(found)
}

fn digest(py: Python<'_>, source: &str) -> PyResult<String> {
    py.import("hashlib")?
        .call_method1("sha256", (PyBytes::new(py, source.as_bytes()),))?
        .call_method0("hexdigest")?
        .extract()
}

fn scan_all(py: Python<'_>, files: &[(String, String)]) -> PyResult<Value> {
    let ast = py.import("ast")?;
    let mut trees = Vec::new();
    let mut symbols = Symbols::new();
    for (stem, source) in files {
        let tree = ast.call_method1("parse", (source, format!("{stem}.py")))?;
        symbols.insert(stem.clone(), bindings(&tree)?);
        trees.push((stem, source, tree));
    }
    let mut modules = Map::new();
    for (stem, source, tree) in trees {
        let context = Context {
            py,
            symbols: &symbols,
            module: stem,
        };
        modules.insert(
            stem.clone(),
            json!({
                "name": full_module(stem),
                "sha256": digest(py, source)?,
                "names_only": NAMES_ONLY.contains(&stem.as_str()),
                "imports": imports(&context)?,
                "items": module_items(&context, &tree)?,
            }),
        );
    }
    Ok(Value::Object(modules))
}

pub fn modules(py: Python<'_>, files: &[(String, String)]) -> Result<Value, String> {
    scan_all(py, files).map_err(|error| error.to_string())
}
