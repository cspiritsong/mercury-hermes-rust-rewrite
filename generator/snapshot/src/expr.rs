//! Encode one Python expression as data. Names are resolved to the module that defines them.

use pyo3::prelude::*;
use pyo3::types::{PyBool, PyFloat, PyInt, PyString};
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub const PACKAGE: &str = "hermes_sdk";

/// What a module-level name stands for.
pub enum Binding {
    Local,
    Module(String),
    Imported { module: String, name: String },
}

pub type Symbols = BTreeMap<String, BTreeMap<String, Binding>>;

pub fn full_module(stem: &str) -> String {
    if stem == "__init__" {
        PACKAGE.to_owned()
    } else {
        format!("{PACKAGE}.{stem}")
    }
}

fn stem_of(module: &str) -> Option<&str> {
    if module == PACKAGE {
        return Some("__init__");
    }
    module.strip_prefix(PACKAGE)?.strip_prefix('.')
}

pub struct Context<'a, 'py> {
    pub py: Python<'py>,
    pub symbols: &'a Symbols,
    pub module: &'a str,
}

pub fn kind(node: &Bound<'_, PyAny>) -> PyResult<String> {
    node.get_type().name()?.extract()
}

pub fn text(node: &Bound<'_, PyAny>, attribute: &str) -> PyResult<String> {
    node.getattr(attribute)?.extract()
}

pub fn list<'py>(node: &Bound<'py, PyAny>, attribute: &str) -> PyResult<Vec<Bound<'py, PyAny>>> {
    node.getattr(attribute)?.try_iter()?.collect()
}

impl Context<'_, '_> {
    /// Follow imports inside the package until the defining module is found.
    fn resolve(&self, stem: &str, name: &str, depth: usize) -> PyResult<Value> {
        let binding = self.symbols.get(stem).and_then(|table| table.get(name));
        match binding {
            Some(Binding::Local) => Ok(json!({ "ref": [full_module(stem), name] })),
            Some(Binding::Module(module)) => Ok(json!({ "module": module })),
            Some(Binding::Imported {
                module,
                name: original,
            }) => match stem_of(module) {
                Some(next) if depth < 16 => self.resolve(next, original, depth.saturating_add(1)),
                _ => Ok(json!({ "ref": [module, original] })),
            },
            None if self.py.import("builtins")?.hasattr(name)? => {
                Ok(json!({ "ref": ["builtins", name] }))
            }
            None => Ok(json!({ "unresolved": name })),
        }
    }

    /// Resolve a name of the current module.
    pub fn resolve_name(&self, name: &str) -> PyResult<Value> {
        self.resolve(self.module, name, 0)
    }

    fn all(&self, nodes: &[Bound<'_, PyAny>]) -> PyResult<Vec<Value>> {
        nodes.iter().map(|node| self.encode(node)).collect()
    }

    fn constant(&self, value: &Bound<'_, PyAny>) -> PyResult<Value> {
        if value.is_none() {
            return Ok(json!({ "none": true }));
        }
        if value.is_exact_instance_of::<PyBool>() {
            return Ok(json!({ "bool": value.extract::<bool>()? }));
        }
        if value.is_exact_instance_of::<PyInt>() {
            return Ok(json!({ "int": value.extract::<i64>()? }));
        }
        if value.is_exact_instance_of::<PyString>() {
            return Ok(json!({ "str": value.extract::<String>()? }));
        }
        if value.is_exact_instance_of::<PyFloat>() {
            return Ok(json!({ "float": value.repr()?.extract::<String>()? }));
        }
        if value.is(self.py.import("builtins")?.getattr("Ellipsis")?) {
            return Ok(json!({ "ellipsis": true }));
        }
        Ok(json!({ "unsupported": kind(value)? }))
    }

    fn attribute(&self, node: &Bound<'_, PyAny>) -> PyResult<Value> {
        let value = self.encode(&node.getattr("value")?)?;
        let name = text(node, "attr")?;
        Ok(match value["module"].as_str() {
            Some(module) => json!({ "ref": [module, name] }),
            None => json!({ "unsupported": "Attribute" }),
        })
    }

    pub fn keywords(&self, node: &Bound<'_, PyAny>) -> PyResult<Value> {
        let mut found = serde_json::Map::new();
        for keyword in list(node, "keywords")? {
            let name: Option<String> = keyword.getattr("arg")?.extract()?;
            found.insert(
                name.unwrap_or_else(|| "**".to_owned()),
                self.encode(&keyword.getattr("value")?)?,
            );
        }
        Ok(Value::Object(found))
    }

    fn dictionary(&self, node: &Bound<'_, PyAny>) -> PyResult<Value> {
        let mut pairs = Vec::new();
        for (key, value) in list(node, "keys")?.iter().zip(list(node, "values")?) {
            pairs.push(json!([self.encode(key)?, self.encode(&value)?]));
        }
        Ok(json!({ "dict": pairs }))
    }

    fn lambda(&self, node: &Bound<'_, PyAny>) -> PyResult<Value> {
        let arguments = node.getattr("args")?;
        if list(&arguments, "args")?.is_empty() && list(&arguments, "kwonlyargs")?.is_empty() {
            return Ok(json!({ "lambda": self.encode(&node.getattr("body")?)? }));
        }
        Ok(json!({ "unsupported": "Lambda with arguments" }))
    }

    pub fn encode(&self, node: &Bound<'_, PyAny>) -> PyResult<Value> {
        let kind_name = kind(node)?;
        Ok(match kind_name.as_str() {
            "Constant" => self.constant(&node.getattr("value")?)?,
            "Name" => self.resolve_name(&text(node, "id")?)?,
            "Attribute" => self.attribute(node)?,
            "Subscript" => json!({ "sub": [
                self.encode(&node.getattr("value")?)?,
                self.encode(&node.getattr("slice")?)?,
            ] }),
            "BinOp" if kind(&node.getattr("op")?)? == "BitOr" => json!({ "or": [
                self.encode(&node.getattr("left")?)?,
                self.encode(&node.getattr("right")?)?,
            ] }),
            "List" => json!({ "list": self.all(&list(node, "elts")?)? }),
            "Tuple" => json!({ "tuple": self.all(&list(node, "elts")?)? }),
            "Call" => json!({
                "call": self.encode(&node.getattr("func")?)?,
                "args": self.all(&list(node, "args")?)?,
                "kwargs": self.keywords(node)?,
            }),
            "Lambda" => self.lambda(node)?,
            "Dict" => self.dictionary(node)?,
            _ => json!({ "unsupported": kind_name }),
        })
    }
}
