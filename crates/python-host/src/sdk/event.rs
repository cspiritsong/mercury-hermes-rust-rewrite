//! `Event.__post_init__` of the pinned Nous SDK: presence names, detached values, field checks.

use super::construct::module;
use super::copier::Copier;
use super::spec::{full, module_string};
use pyo3::exceptions::{PyKeyError, PyTypeError, PyValueError};
use pyo3::prelude::*;
use pyo3::sync::PyOnceLock;
use pyo3::types::{PyDict, PyList, PyString, PyTuple, PyType};

/// Nous caches the field types of each class with `functools.cache`.
static SCHEMAS: PyOnceLock<Py<PyDict>> = PyOnceLock::new();
static NEW_TYPE: PyOnceLock<Py<PyAny>> = PyOnceLock::new();
static IS_TYPED_DICT: PyOnceLock<Py<PyAny>> = PyOnceLock::new();
static GET_ORIGIN: PyOnceLock<Py<PyAny>> = PyOnceLock::new();
static GET_ARGS: PyOnceLock<Py<PyAny>> = PyOnceLock::new();
static UNION: PyOnceLock<Py<PyAny>> = PyOnceLock::new();
static LITERAL: PyOnceLock<Py<PyAny>> = PyOnceLock::new();
static JSON: PyOnceLock<Py<PyAny>> = PyOnceLock::new();
static SET: PyOnceLock<Py<PyAny>> = PyOnceLock::new();
static FROZEN_SET: PyOnceLock<Py<PyAny>> = PyOnceLock::new();
static SET_ATTRIBUTE: PyOnceLock<Py<PyAny>> = PyOnceLock::new();
static ANNOTATIONS: PyOnceLock<Py<PyAny>> = PyOnceLock::new();
static FIELDS: PyOnceLock<Py<PyAny>> = PyOnceLock::new();

fn typed_dict_matches(
    py: Python<'_>,
    annotation: &Bound<'_, PyAny>,
    value: &Bound<'_, PyAny>,
) -> PyResult<bool> {
    if !value.is_exact_instance_of::<PyDict>() {
        return Ok(false);
    }
    let set = SET.import(py, "builtins", "set")?;
    let keys = set.call1((value,))?;
    let required = annotation.getattr("__required_keys__")?;
    let allowed = set.call1((annotation.getattr("__annotations__")?,))?;
    Ok(required.call_method1("issubset", (&keys,))?.is_truthy()?
        && keys.call_method1("issubset", (allowed,))?.is_truthy()?)
}

fn union_matches(
    py: Python<'_>,
    arguments: &Bound<'_, PyAny>,
    value: &Bound<'_, PyAny>,
) -> PyResult<bool> {
    for argument in arguments.try_iter()? {
        if matches(py, &argument?, value)? {
            return Ok(true);
        }
    }
    Ok(false)
}

fn list_matches(
    py: Python<'_>,
    arguments: &Bound<'_, PyAny>,
    value: &Bound<'_, PyAny>,
) -> PyResult<bool> {
    if !value.is_exact_instance_of::<PyList>() {
        return Ok(false);
    }
    let item = arguments.get_item(0)?;
    for element in value.try_iter()? {
        if !matches(py, &item, &element?)? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// The part of `_matches` that depends on `get_origin` and `get_args`.
fn generic_matches(
    py: Python<'_>,
    annotation: &Bound<'_, PyAny>,
    value: &Bound<'_, PyAny>,
) -> PyResult<bool> {
    let origin = GET_ORIGIN
        .import(py, "typing", "get_origin")?
        .call1((annotation,))?;
    if origin.is(py.get_type::<PyDict>()) {
        return Ok(value.is_instance_of::<PyDict>());
    }
    let arguments = GET_ARGS
        .import(py, "typing", "get_args")?
        .call1((annotation,))?;
    // `typing.Union` and `types.UnionType` are one class since CPython 3.14.
    if origin.is(UNION.import(py, "typing", "Union")?) {
        return union_matches(py, &arguments, value);
    }
    if origin.is(py.get_type::<PyList>()) {
        return list_matches(py, &arguments, value);
    }
    if origin.is(LITERAL.import(py, "typing", "Literal")?) {
        return Ok(value.is_exact_instance_of::<PyString>() && arguments.contains(value)?);
    }
    Ok(value.get_type().is(annotation))
}

/// Nous `_matches`.
fn matches(
    py: Python<'_>,
    annotation: &Bound<'_, PyAny>,
    value: &Bound<'_, PyAny>,
) -> PyResult<bool> {
    if annotation.is_instance(NEW_TYPE.import(py, "typing", "NewType")?)? {
        return Ok(value.get_type().is(annotation.getattr("__supertype__")?));
    }
    // The name is built only once: this runs for each field of each event.
    let json = JSON.get_or_try_init(py, || {
        py.import(&*full(".projection"))?
            .getattr("Json")
            .map(Bound::unbind)
    })?;
    if annotation.is(json) {
        return Ok(true);
    }
    if IS_TYPED_DICT
        .import(py, "typing", "is_typeddict")?
        .call1((annotation,))?
        .is_truthy()?
    {
        return typed_dict_matches(py, annotation, value);
    }
    generic_matches(py, annotation, value)
}

/// The checked fields of one class with their evaluated annotations, computed once for each class.
fn schema<'py>(py: Python<'py>, class: &Bound<'py, PyType>) -> PyResult<Bound<'py, PyTuple>> {
    let cache = SCHEMAS
        .get_or_init(py, || PyDict::new(py).unbind())
        .bind(py);
    if let Some(found) = cache.get_item(class)? {
        return Ok(found.cast_into::<PyTuple>()?);
    }
    let hints = PyDict::new(py);
    let options = PyDict::new(py);
    options.set_item("eval_str", true)?;
    let get_annotations = ANNOTATIONS.import(py, "inspect", "get_annotations")?;
    let bases = class.getattr("__mro__")?.cast_into::<PyTuple>()?;
    for base in bases.iter().rev() {
        hints.call_method1("update", (get_annotations.call((base,), Some(&options))?,))?;
    }
    let mut entries = Vec::new();
    let fields = FIELDS.import(py, "dataclasses", "fields")?;
    for field in fields.call1((class,))?.try_iter()? {
        let name: String = field?.getattr("name")?.extract()?;
        if name == "present" || name == "empty_ids" {
            continue;
        }
        let annotation = hints
            .get_item(&name)?
            .ok_or_else(|| PyKeyError::new_err(name.clone()))?;
        entries.push((name, annotation));
    }
    let entries = PyTuple::new(py, entries)?;
    cache.set_item(class, &entries)?;
    Ok(entries)
}

/// `object.__setattr__`, which writes through a frozen dataclass.
pub fn assign(instance: &Bound<'_, PyAny>, name: &str, value: &Bound<'_, PyAny>) -> PyResult<()> {
    let py = instance.py();
    let set_attribute = SET_ATTRIBUTE.get_or_try_init(py, || {
        py.get_type::<PyAny>()
            .getattr("__setattr__")
            .map(Bound::unbind)
    })?;
    set_attribute.bind(py).call1((instance, name, value))?;
    Ok(())
}

pub fn post_event(instance: &Bound<'_, PyAny>) -> PyResult<()> {
    let py = instance.py();
    let frozen_set = FROZEN_SET.import(py, "builtins", "frozenset")?;
    for name in ["present", "empty_ids"] {
        let keys = frozen_set.call1((instance.getattr(name)?,))?;
        for key in keys.try_iter()? {
            if !key?.is_exact_instance_of::<PyString>() {
                return Err(PyTypeError::new_err("expected field names"));
            }
        }
        assign(instance, name, &keys)?;
    }
    let mut copier = Copier::new();
    let class = instance.get_type();
    for entry in schema(py, &class)?.iter() {
        let (name, annotation): (String, Bound<'_, PyAny>) = entry.extract()?;
        let detached = copier.detach(py, &instance.getattr(name.as_str())?, 0)?;
        if !matches(py, &annotation, &detached)? {
            let kind: String = class.getattr("__name__")?.extract()?;
            return Err(PyTypeError::new_err(format!("{kind}: invalid {name}")));
        }
        assign(instance, &name, &detached)?;
    }
    Ok(())
}

pub fn install(py: Python<'_>) -> PyResult<()> {
    let namespace = PyDict::new(py);
    namespace.set_item("__module__", module_string(py, ".projection"))?;
    let exception = py.import("builtins")?.getattr("type")?.call1((
        "UnrepresentableValue",
        (py.get_type::<PyValueError>(),),
        namespace,
    ))?;
    module(py, ".projection")?.add("UnrepresentableValue", exception)?;
    Ok(())
}
