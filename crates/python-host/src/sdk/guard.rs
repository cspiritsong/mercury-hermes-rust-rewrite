//! A guard call: the hook payload as a typed event, and the plugin's answer as a host decision.
//! These follow `projection.project` and `hooks.lower` of the pinned SDK for `tool.before_call`.

use super::construct::{module, new_class};
use super::helpers::refusal;
use super::plugin::sdk;
use super::spec::module_string;
use pyo3::exceptions::PyTypeError;
use pyo3::prelude::*;
use pyo3::types::{PyDict, PyFrozenSet, PyString, PyTuple};

/// The fields that a payload can give to an event: each name, and whether the event needs it.
fn payload_fields(class: &Bound<'_, PyAny>) -> PyResult<Vec<(String, bool)>> {
    let dataclasses = class.py().import("dataclasses")?;
    let missing = dataclasses.getattr("MISSING")?;
    let mut found = Vec::new();
    for field in dataclasses.call_method1("fields", (class,))?.try_iter()? {
        let field = field?;
        let name: String = field.getattr("name")?.extract()?;
        if name != "present" && name != "empty_ids" {
            found.push((name, field.getattr("default")?.is(&missing)));
        }
    }
    Ok(found)
}

fn payload_value<'py>(
    class: &Bound<'py, PyAny>,
    payload: &Bound<'py, PyDict>,
    name: &str,
    required: bool,
) -> PyResult<Option<Bound<'py, PyAny>>> {
    let value = payload.get_item(name)?;
    if required && value.is_none() {
        let kind = class.getattr("__name__")?;
        return Err(PyTypeError::new_err(format!("{kind}: missing {name}")));
    }
    // This host sends no trace. A value here would need the projection of the pinned SDK.
    if name == "middleware_trace" && value.as_ref().is_some_and(|trace| !trace.is_none()) {
        return Err(refusal("ToolProposed.middleware_trace"));
    }
    Ok(value)
}

/// True for a text value without a character, as an absent ID arrives.
fn is_empty_text(value: &Bound<'_, PyAny>) -> PyResult<bool> {
    Ok(value.is_instance_of::<PyString>() && value.is_empty()?)
}

/// The event of `class` from the hook's keyword arguments. Unknown arguments are ignored. An empty
/// ID becomes `None`, and the event names it in `empty_ids`.
pub fn project<'py>(
    class: &Bound<'py, PyAny>,
    payload: &Bound<'py, PyDict>,
) -> PyResult<Bound<'py, PyAny>> {
    let py = class.py();
    let values = PyDict::new(py);
    let mut empty_ids = Vec::new();
    for (name, required) in payload_fields(class)? {
        let Some(value) = payload_value(class, payload, &name, required)? else {
            continue;
        };
        if name.ends_with("_id") && is_empty_text(&value)? {
            values.set_item(&name, py.None())?;
            empty_ids.push(name);
        } else {
            values.set_item(name, value)?;
        }
    }
    let present = PyFrozenSet::new(py, values.keys())?;
    values.set_item("present", present)?;
    values.set_item("empty_ids", PyFrozenSet::new(py, empty_ids)?)?;
    class.call((), Some(&values))
}

/// The error of the pinned SDK for an answer that is not a valid decision.
fn invalid<T>(py: Python<'_>, message: &str) -> PyResult<T> {
    let error = sdk(py, ".hooks", "InvalidResult")?.call1((message,))?;
    Err(PyErr::from_value(error))
}

/// Check one field of an answer. `false` leaves it out of the decision: only a field of an approval
/// may be `None`.
fn keeps_field(name: &str, value: &Bound<'_, PyAny>, blocks: bool) -> PyResult<bool> {
    if value.is_none() && !blocks {
        return Ok(false);
    }
    if !value.is_exact_instance_of::<PyString>() {
        return invalid(value.py(), &format!("{name}: invalid field type"));
    }
    if blocks && value.is_empty()? {
        return invalid(value.py(), "block requires a nonempty message");
    }
    Ok(true)
}

/// The host decision for one answer. An answer of another kind is an error, and the host blocks a
/// call when its guard fails.
pub fn lower<'py>(
    hook: &Bound<'py, PyAny>,
    answer: &Bound<'py, PyAny>,
) -> PyResult<Option<Bound<'py, PyDict>>> {
    let py = hook.py();
    if answer.is_none() {
        return Ok(None);
    }
    let name: String = hook.getattr("name")?.extract()?;
    let kind = answer.get_type();
    if !hook.getattr("actions")?.contains(&kind)? {
        return invalid(py, &format!("{name}: wrong action"));
    }
    let blocks = kind.is(sdk(py, ".actions", "ToolBlock")?);
    let decision = PyDict::new(py);
    decision.set_item("action", if blocks { "block" } else { "approve" })?;
    for field in kind.getattr("__match_args__")?.try_iter()? {
        let field = field?.cast_into::<PyString>()?;
        let value = answer.getattr(&field)?;
        if keeps_field(&name, &value, blocks)? {
            decision.set_item(field, value)?;
        }
    }
    Ok(Some(decision))
}

pub fn install(py: Python<'_>) -> PyResult<()> {
    let body = PyDict::new(py);
    body.set_item("__module__", module_string(py, ".hooks"))?;
    let bases = PyTuple::new(py, [py.get_type::<PyTypeError>()])?;
    let class = new_class(py, "InvalidResult", &bases, &body)?;
    module(py, ".hooks")?.add("InvalidResult", class)
}
