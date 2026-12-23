//! Build the Python objects that the generated tables declare.

use super::spec::{
    Body, Expr, Factory, Field, Initial, Item, Method, Pydantic, Record, full, module_string,
};
use super::{helpers, native};
use pyo3::exceptions::PyTypeError;
use pyo3::prelude::*;
use pyo3::types::{PyDict, PyList, PyString, PyTuple};

/// The module `name`, created and attached to its parent on first use.
pub fn module<'py>(py: Python<'py>, name: &str) -> PyResult<Bound<'py, PyModule>> {
    let name = &*full(name);
    let modules = py.import("sys")?.getattr("modules")?;
    if modules.contains(name)? {
        return Ok(modules.get_item(name)?.cast_into::<PyModule>()?);
    }
    let created = PyModule::new(py, name)?;
    modules.set_item(name, &created)?;
    if let Some((parent, child)) = name.rsplit_once('.') {
        module(py, parent)?.add(child, &created)?;
    }
    Ok(created)
}

fn attribute<'py>(py: Python<'py>, owner: &str, name: &str) -> PyResult<Bound<'py, PyAny>> {
    py.import(&*full(owner))?.getattr(name)
}

fn values<'py>(py: Python<'py>, items: &[Expr]) -> PyResult<Vec<Bound<'py, PyAny>>> {
    items.iter().map(|item| value(py, item)).collect()
}

/// A constant: nothing inside it needs a lookup.
fn constant<'py>(py: Python<'py>, expression: &Expr) -> PyResult<Option<Bound<'py, PyAny>>> {
    Ok(Some(match expression {
        Expr::None => py.None().into_bound(py),
        Expr::Ellipsis => attribute(py, "builtins", "Ellipsis")?,
        Expr::Str(text) => PyString::new(py, text).into_any(),
        Expr::Int(number) => number.into_pyobject(py)?.into_any(),
        Expr::Bool(flag) => flag.into_pyobject(py)?.to_owned().into_any(),
        Expr::EmptyFrozenset => attribute(py, "builtins", "frozenset")?.call0()?,
        _ => return Ok(None),
    }))
}

pub fn value<'py>(py: Python<'py>, expression: &Expr) -> PyResult<Bound<'py, PyAny>> {
    Ok(match expression {
        Expr::Ref(owner, name) => attribute(py, owner, name)?,
        Expr::Sub(base, argument) => value(py, base)?.get_item(value(py, argument)?)?,
        Expr::Or(left, right) => py
            .import("operator")?
            .call_method1("or_", (value(py, left)?, value(py, right)?))?,
        Expr::List(items) => PyList::new(py, values(py, items)?)?.into_any(),
        Expr::Tuple(items) => PyTuple::new(py, values(py, items)?)?.into_any(),
        other => {
            constant(py, other)?.ok_or_else(|| PyTypeError::new_err("not a constant expression"))?
        }
    })
}

fn named<'py>(py: Python<'py>, entries: &[(&str, Expr)]) -> PyResult<Bound<'py, PyDict>> {
    let table = PyDict::new(py);
    for (name, expression) in entries {
        table.set_item(name, value(py, expression)?)?;
    }
    Ok(table)
}

fn publish(py: Python<'_>, owner: &str, name: &str, object: &Bound<'_, PyAny>) -> PyResult<()> {
    module(py, owner)?.add(name, object)
}

/// A class from a namespace, as a `class` statement makes it.
pub fn new_class<'py>(
    py: Python<'py>,
    name: &str,
    bases: &Bound<'py, PyTuple>,
    namespace: &Bound<'py, PyDict>,
) -> PyResult<Bound<'py, PyAny>> {
    let body = py
        .import("operator")?
        .call_method1("methodcaller", ("update", namespace))?;
    py.import("types")?
        .call_method1("new_class", (name, bases, py.None(), body))
}

fn namespace<'py>(py: Python<'py>, owner: &str, doc: Option<&str>) -> PyResult<Bound<'py, PyDict>> {
    let table = PyDict::new(py);
    table.set_item("__module__", module_string(py, owner))?;
    if let Some(doc) = doc {
        table.set_item("__doc__", doc)?;
    }
    Ok(table)
}

fn factory<'py>(py: Python<'py>, factory: &Factory) -> PyResult<Bound<'py, PyAny>> {
    match factory {
        Factory::Named(owner, name) => attribute(py, owner, name),
        Factory::EmptyMappingProxy(owner, qualified) => {
            helpers::empty_mapping(py, owner, qualified)
        }
    }
}

/// The `dataclasses.field(...)` of one field.
fn specification<'py>(py: Python<'py>, field: &Field) -> PyResult<Bound<'py, PyAny>> {
    let options = PyDict::new(py);
    match &field.initial {
        Initial::Required => {}
        Initial::Value(expression) => options.set_item("default", value(py, expression)?)?,
        Initial::Factory(maker) => options.set_item("default_factory", factory(py, maker)?)?,
    }
    if !field.repr {
        options.set_item("repr", false)?;
    }
    if !field.compare {
        options.set_item("compare", false)?;
    }
    if let Some(keyword_only) = field.kw_only {
        options.set_item("kw_only", keyword_only)?;
    }
    py.import("dataclasses")?
        .call_method("field", (), Some(&options))
}

/// What the class body holds for one method. A ported property is added to the finished class:
/// `dataclass(slots=True)` reads `fget.__code__` of a property in the body.
fn member<'py>(
    py: Python<'py>,
    owner: &str,
    class: &str,
    method: &Method,
) -> PyResult<Option<Bound<'py, PyAny>>> {
    Ok(match method.body {
        Body::NotOffered { property } => {
            let part = format!("{class}.{}", method.name);
            Some(helpers::not_offered(py, part, property)?)
        }
        Body::Ported(port) => Some(native::method(py, port, owner, class, method.name)?),
        Body::PortedProperty(_) => None,
    })
}

/// The class body apart from the fields: docstring and methods.
fn record_namespace<'py>(py: Python<'py>, record: &Record) -> PyResult<Bound<'py, PyDict>> {
    let table = PyDict::new(py);
    if let Some(doc) = record.doc {
        table.set_item("__doc__", doc)?;
    }
    for method in record.methods {
        if let Some(object) = member(py, record.module, record.name, method)? {
            table.set_item(method.name, object)?;
        }
    }
    Ok(table)
}

/// The class body of a protocol placeholder: a method with each name that Nous has.
fn protocol_namespace<'py>(
    py: Python<'py>,
    owner: &str,
    name: &str,
    doc: Option<&str>,
    methods: &[&str],
) -> PyResult<Bound<'py, PyDict>> {
    let table = namespace(py, owner, doc)?;
    for method in methods {
        let part = format!("{name}.{method}");
        table.set_item(method, helpers::not_offered(py, part, false)?)?;
    }
    Ok(table)
}

fn dataclass<'py>(py: Python<'py>, record: &Record) -> PyResult<Bound<'py, PyAny>> {
    let fields = PyList::empty(py);
    for field in record.fields {
        fields.append((
            field.name,
            value(py, &field.annotation)?,
            specification(py, field)?,
        ))?;
    }
    let options = PyDict::new(py);
    options.set_item("bases", PyTuple::new(py, values(py, record.bases)?)?)?;
    options.set_item("namespace", record_namespace(py, record)?)?;
    options.set_item("frozen", record.frozen)?;
    options.set_item("slots", record.slots)?;
    options.set_item("kw_only", record.kw_only)?;
    options.set_item("module", module_string(py, record.module))?;
    py.import("dataclasses")?
        .call_method("make_dataclass", (record.name, fields), Some(&options))
}

/// The class body of a pydantic dataclass: annotations and defaults as a `class` statement has them.
fn pydantic_body<'py>(py: Python<'py>, record: &Record) -> PyResult<Bound<'py, PyDict>> {
    let body = record_namespace(py, record)?;
    body.set_item("__module__", module_string(py, record.module))?;
    body.set_item("__qualname__", record.name)?;
    let annotations = PyDict::new(py);
    for field in record.fields {
        annotations.set_item(field.name, value(py, &field.annotation)?)?;
        match &field.initial {
            Initial::Required => {}
            Initial::Value(expression) => body.set_item(field.name, value(py, expression)?)?,
            Initial::Factory(_) => body.set_item(field.name, specification(py, field)?)?,
        }
    }
    body.set_item("__annotations__", annotations)?;
    Ok(body)
}

fn pydantic_dataclass<'py>(
    py: Python<'py>,
    record: &Record,
    extra: &Pydantic,
) -> PyResult<Bound<'py, PyAny>> {
    let body = pydantic_body(py, record)?;
    let bases = PyTuple::new(py, values(py, record.bases)?)?;
    let plain = new_class(py, record.name, &bases, &body)?;
    let options = PyDict::new(py);
    options.set_item("frozen", record.frozen)?;
    options.set_item("slots", record.slots)?;
    options.set_item("kw_only", record.kw_only)?;
    let pydantic = py.import("pydantic")?;
    options.set_item(
        "config",
        pydantic.call_method("ConfigDict", (), Some(&named(py, extra.config)?))?,
    )?;
    let dataclasses = py.import("pydantic.dataclasses")?;
    let class = dataclasses
        .call_method("dataclass", (), Some(&options))?
        .call1((plain,))?;
    if !extra.rebuild.is_empty() {
        let options = PyDict::new(py);
        options.set_item("_types_namespace", named(py, extra.rebuild)?)?;
        dataclasses.call_method("rebuild_dataclass", (&class,), Some(&options))?;
    }
    Ok(class)
}

fn record(py: Python<'_>, record: &Record) -> PyResult<()> {
    let class = match &record.pydantic {
        Some(extra) => pydantic_dataclass(py, record, extra)?,
        None => dataclass(py, record)?,
    };
    for method in record.methods {
        if let Body::PortedProperty(port) = method.body {
            let property = native::property(py, port, record.module, record.name, method.name)?;
            class.setattr(method.name, property)?;
        }
    }
    publish(py, record.module, record.name, &class)
}

fn typed_dict(
    py: Python<'_>,
    owner: &str,
    name: &str,
    doc: Option<&str>,
    fields: &[(&str, Expr)],
) -> PyResult<()> {
    let class = py
        .import("typing")?
        .call_method1("TypedDict", (name, named(py, fields)?))?;
    class.setattr("__module__", module_string(py, owner))?;
    class.setattr("__doc__", doc)?;
    publish(py, owner, name, &class)
}

fn string_enum(
    py: Python<'_>,
    owner: &str,
    name: &str,
    doc: Option<&str>,
    members: &[(&str, &str)],
) -> PyResult<()> {
    let options = PyDict::new(py);
    options.set_item("module", module_string(py, owner))?;
    options.set_item("qualname", name)?;
    let members = PyList::new(py, members)?;
    let class = py
        .import("enum")?
        .call_method("StrEnum", (name, members), Some(&options))?;
    if let Some(doc) = doc {
        class.setattr("__doc__", doc)?;
    }
    publish(py, owner, name, &class)
}

/// `NewType` and `TypeVar` take their module from the calling Python frame; there is none here.
fn typing_object(
    py: Python<'_>,
    owner: &str,
    name: &str,
    object: &Bound<'_, PyAny>,
) -> PyResult<()> {
    object.setattr("__module__", module_string(py, owner))?;
    publish(py, owner, name, object)
}

pub fn define(py: Python<'_>, item: &Item) -> PyResult<()> {
    match item {
        Item::Record(spec) => record(py, spec),
        Item::Subclass {
            module: owner,
            name,
            doc,
            base,
        } => {
            let bases = PyTuple::new(py, [value(py, base)?])?;
            let class = new_class(py, name, &bases, &namespace(py, owner, *doc)?)?;
            publish(py, owner, name, &class)
        }
        Item::TypedDict {
            module: owner,
            name,
            doc,
            fields,
        } => typed_dict(py, owner, name, *doc, fields),
        Item::StrEnum {
            module: owner,
            name,
            doc,
            members,
        } => string_enum(py, owner, name, *doc, members),
        Item::Protocol {
            module: owner,
            name,
            doc,
            bases,
            methods,
        } => {
            let bases = PyTuple::new(py, values(py, bases)?)?;
            let body = protocol_namespace(py, owner, name, *doc, methods)?;
            let class = new_class(py, name, &bases, &body)?;
            publish(py, owner, name, &class)
        }
        Item::NewType {
            module: owner,
            name,
            supertype,
        } => {
            let object = py
                .import("typing")?
                .call_method1("NewType", (name, value(py, supertype)?))?;
            typing_object(py, owner, name, &object)
        }
        Item::TypeVar {
            module: owner,
            name,
            options,
        } => {
            let object =
                py.import("typing")?
                    .call_method("TypeVar", (name,), Some(&named(py, options)?))?;
            typing_object(py, owner, name, &object)
        }
        Item::Alias {
            module: owner,
            name,
            value: expression,
        } => publish(py, owner, name, &value(py, expression)?),
        Item::Reexport {
            module: owner,
            name,
            from_module,
            from_name,
        } => publish(py, owner, name, &attribute(py, from_module, from_name)?),
    }
}
