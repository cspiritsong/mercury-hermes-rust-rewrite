//! The check code of the six records that have one, as the pinned Nous SDK writes it. Each check
//! calls the Python operations that Nous calls, so that an error type and its message come from the
//! same place, also for a value that replaces a method.

use super::copier::Copier;
use super::event::assign;
use super::spec::full;
use pyo3::basic::CompareOp;
use pyo3::exceptions::{PyTypeError, PyValueError};
use pyo3::prelude::*;
use pyo3::sync::PyOnceLock;
use pyo3::types::{PyFloat, PyInt, PySet, PyString, PyTuple};

static BUTTON_PREFIX: PyOnceLock<Py<PyAny>> = PyOnceLock::new();
static ROUTE_PATH: PyOnceLock<Py<PyAny>> = PyOnceLock::new();

fn truth(instance: &Bound<'_, PyAny>, name: &str) -> PyResult<bool> {
    instance.getattr(name)?.is_truthy()
}

fn refused<T>(message: &'static str) -> PyResult<T> {
    Err(PyValueError::new_err(message))
}

/// `ValueError(f"{prefix}{value}")`. Python joins the text, so that any `str` value is kept.
fn refused_value<T>(prefix: &str, value: &Bound<'_, PyAny>) -> PyResult<T> {
    let py = value.py();
    let text = py.import("builtins")?.getattr("format")?.call1((value,))?;
    let message = PyString::new(py, prefix).call_method1("__add__", (text,))?;
    Err(PyValueError::new_err(message.unbind()))
}

fn is_tuple(value: &Bound<'_, PyAny>) -> PyResult<bool> {
    value.is_instance(&value.py().get_type::<PyTuple>())
}

fn has_dashes(instance: &Bound<'_, PyAny>) -> PyResult<bool> {
    instance
        .getattr("name")?
        .call_method1("startswith", ("--",))?
        .is_truthy()
}

fn cli_name(instance: &Bound<'_, PyAny>) -> PyResult<()> {
    let key = instance
        .getattr("name")?
        .call_method1("removeprefix", ("--",))?
        .call_method1("replace", ("-", "_"))?;
    if !key.call_method0("isidentifier")?.is_truthy()?
        || key.call_method1("startswith", ("_",))?.is_truthy()?
        || PySet::new(instance.py(), ["func", "command", "help"])?.contains(&key)?
    {
        return refused_value("Invalid CLI argument: ", &instance.getattr("name")?);
    }
    Ok(())
}

fn cli_kind(instance: &Bound<'_, PyAny>) -> PyResult<()> {
    let py = instance.py();
    if truth(instance, "flag")? && !has_dashes(instance)? {
        return refused("Boolean flags must start with --");
    }
    if truth(instance, "negatable")? && !truth(instance, "flag")? {
        return refused("Only a flag can be negatable");
    }
    let kinds = PyTuple::new(
        py,
        [
            py.get_type::<PyString>(),
            py.get_type::<PyInt>(),
            py.get_type::<PyFloat>(),
        ],
    )?;
    if !kinds.contains(instance.getattr("kind")?)? {
        return Err(PyTypeError::new_err("CLI kind must be str, int or float"));
    }
    Ok(())
}

fn cli_combination(instance: &Bound<'_, PyAny>) -> PyResult<()> {
    if truth(instance, "flag")?
        && (truth(instance, "choices")?
            || !instance.getattr("default")?.is_none()
            || !instance
                .getattr("kind")?
                .is(instance.py().get_type::<PyString>()))
    {
        return refused("Flags cannot declare values");
    }
    if truth(instance, "flag")? && truth(instance, "repeat")? {
        return refused("Flags cannot be repeated");
    }
    if truth(instance, "optional")? && has_dashes(instance)? {
        return refused("Use optional only on a positional");
    }
    if truth(instance, "repeat")? && !has_dashes(instance)? {
        return refused("Repeat an option, not a positional");
    }
    Ok(())
}

/// `CliArgument.__post_init__`.
pub fn cli_argument(instance: &Bound<'_, PyAny>) -> PyResult<()> {
    cli_name(instance)?;
    cli_kind(instance)?;
    cli_combination(instance)?;
    instance.call_method0("_validate_values")?;
    Ok(())
}

fn cli_default_shape(instance: &Bound<'_, PyAny>) -> PyResult<()> {
    if is_tuple(&instance.getattr("default")?)? && !truth(instance, "repeat")? {
        return refused("Tuple defaults require repeat=True");
    }
    if truth(instance, "repeat")?
        && !instance.getattr("default")?.is_none()
        && !is_tuple(&instance.getattr("default")?)?
    {
        return refused("repeat defaults must be a tuple");
    }
    Ok(())
}

/// `any(type(value) is not self.kind for value in values)`.
fn any_other_kind(instance: &Bound<'_, PyAny>, values: &Bound<'_, PyAny>) -> PyResult<bool> {
    for value in values.try_iter()? {
        if !value?.get_type().is(&instance.getattr("kind")?) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn cli_value_types(instance: &Bound<'_, PyAny>) -> PyResult<()> {
    let default = instance.getattr("default")?;
    let values = if default.is_none() {
        PyTuple::empty(instance.py()).into_any()
    } else if is_tuple(&default)? {
        default
    } else {
        PyTuple::new(instance.py(), [default])?.into_any()
    };
    if any_other_kind(instance, &values)? {
        return Err(PyTypeError::new_err("CLI defaults must match kind"));
    }
    if any_other_kind(instance, &instance.getattr("choices")?)? {
        return Err(PyTypeError::new_err("CLI choices must match kind"));
    }
    Ok(())
}

fn cli_membership(instance: &Bound<'_, PyAny>) -> PyResult<()> {
    if !truth(instance, "choices")? || instance.getattr("default")?.is_none() {
        return Ok(());
    }
    if truth(instance, "repeat")? && is_tuple(&instance.getattr("default")?)? {
        for value in instance.getattr("default")?.try_iter()? {
            if !instance.getattr("choices")?.contains(value?)? {
                return refused("CLI default values must be in choices");
            }
        }
        return Ok(());
    }
    let default = instance.getattr("default")?;
    if !instance.getattr("choices")?.contains(default)? {
        return refused("CLI default must be in choices");
    }
    Ok(())
}

/// `CliArgument._validate_values`.
pub fn cli_argument_values(instance: &Bound<'_, PyAny>) -> PyResult<()> {
    cli_default_shape(instance)?;
    cli_value_types(instance)?;
    cli_membership(instance)
}

/// `CliResult.__post_init__`: an exact `int` from 0 to 255.
pub fn cli_result(instance: &Bound<'_, PyAny>) -> PyResult<()> {
    let status = instance.getattr("status")?;
    if !status.get_type().is(instance.py().get_type::<PyInt>()) || status.extract::<u8>().is_err() {
        return refused("CLI status must be between 0 and 255");
    }
    Ok(())
}

/// `Forward.__post_init__`: store a detached copy of a visible value.
pub fn forward(instance: &Bound<'_, PyAny>) -> PyResult<()> {
    let py = instance.py();
    let unavailable = py.import(&*full(".middleware"))?.getattr("Unavailable")?;
    if instance.getattr("value")?.is_instance(&unavailable)? {
        return Ok(());
    }
    let copied = Copier::new().detach(py, &instance.getattr("value")?, 0)?;
    assign(instance, "value", &copied)
}

/// `pattern.fullmatch(value)` of the `re` module, with its errors for a value that is not text.
fn matches_fully(
    cache: &PyOnceLock<Py<PyAny>>,
    pattern: &str,
    value: &Bound<'_, PyAny>,
) -> PyResult<bool> {
    let py = value.py();
    cache
        .get_or_try_init(py, || {
            py.import("re")?
                .call_method1("compile", (pattern,))
                .map(Bound::unbind)
        })?
        .bind(py)
        .call_method1("fullmatch", (value,))?
        .is_truthy()
}

/// `Button.__post_init__`.
pub fn button(instance: &Bound<'_, PyAny>) -> PyResult<()> {
    let prefix = instance.getattr("prefix")?;
    if !matches_fully(&BUTTON_PREFIX, "[a-z][a-z0-9-]{3,15}", &prefix)? {
        return refused(
            "A button prefix is 4-16 lowercase letters, digits or hyphens, starting with a letter",
        );
    }
    Ok(())
}

/// `{".", ".."} & set(path.split("/"))`.
fn has_dot_segment(path: &Bound<'_, PyAny>) -> PyResult<bool> {
    let py = path.py();
    let dots = PySet::new(py, [".", ".."])?;
    let parts = path.call_method1("split", ("/",))?;
    let parts = py.import("builtins")?.getattr("set")?.call1((parts,))?;
    dots.bitand(parts)?.is_truthy()
}

/// `HttpRoute.__post_init__`.
pub fn http_route(instance: &Bound<'_, PyAny>) -> PyResult<()> {
    let methods = PyTuple::new(instance.py(), ["GET", "POST", "PUT", "PATCH", "DELETE"])?;
    if !methods.contains(instance.getattr("method")?)? {
        return refused_value("Unsupported HTTP method: ", &instance.getattr("method")?);
    }
    let pattern = r"(?:/[A-Za-z0-9._~-]+|/\{[a-z_][a-z0-9_]*\})+";
    if !matches_fully(&ROUTE_PATH, pattern, &instance.getattr("path")?)?
        || has_dot_segment(&instance.getattr("path")?)?
    {
        return refused("A route path starts with / and uses plain segments or {name} parameters");
    }
    Ok(())
}

/// `Platform.__post_init__`. Pydantic turns the error into its `ValidationError`.
pub fn platform(instance: &Bound<'_, PyAny>) -> PyResult<()> {
    if !truth(instance, "name")?
        || instance
            .getattr("name")?
            .rich_compare(
                instance
                    .getattr("name")?
                    .call_method0("strip")?
                    .call_method0("lower")?,
                CompareOp::Ne,
            )?
            .is_truthy()?
        || !instance
            .getattr("label")?
            .call_method0("strip")?
            .is_truthy()?
    {
        return refused("Expected a lowercase platform name and a display label");
    }
    Ok(())
}
