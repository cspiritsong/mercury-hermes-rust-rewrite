//! The hand-written parts that field defaults need, and the refusal for parts that are not ported.

use super::construct::{module, new_class};
use super::spec::{full, module_string};
use pyo3::exceptions::{PyRuntimeError, PyTypeError};
use pyo3::prelude::*;
use pyo3::types::{PyDict, PyTuple};

pub fn refusal(part: &str) -> PyErr {
    PyRuntimeError::new_err(format!("SDK part {part} is not offered by Mercury"))
}

/// What an unported method or `__post_init__` is: a call raises.
#[pyclass(frozen)]
struct NotOffered {
    part: String,
}

#[pymethods]
impl NotOffered {
    #[pyo3(signature = (*_args, **_kwargs))]
    fn __call__(
        &self,
        _args: &Bound<'_, PyTuple>,
        _kwargs: Option<&Bound<'_, PyDict>>,
    ) -> PyResult<()> {
        Err(refusal(&self.part))
    }
}

/// An unported property. It is not a `property` object: a slotted dataclass reads `fget.__code__`.
#[pyclass(frozen)]
struct NotOfferedProperty {
    part: String,
}

#[pymethods]
impl NotOfferedProperty {
    fn __get__<'py>(
        slf: &Bound<'py, Self>,
        instance: &Bound<'py, PyAny>,
        _owner: &Bound<'py, PyAny>,
    ) -> PyResult<Bound<'py, PyAny>> {
        if instance.is_none() {
            return Ok(slf.clone().into_any());
        }
        Err(refusal(&slf.get().part))
    }
}

pub fn not_offered(py: Python<'_>, part: String, property: bool) -> PyResult<Bound<'_, PyAny>> {
    Ok(if property {
        Bound::new(py, NotOfferedProperty { part })?.into_any()
    } else {
        Bound::new(py, NotOffered { part })?.into_any()
    })
}

enum Kind {
    PrintLine,
    NeverInterrupted,
    UnavailableState,
    EmptyMapping,
}

/// A default function. It carries the module and names of the Python function that it replaces.
#[pyclass(frozen, dict, name = "function")]
struct Function {
    kind: Kind,
}

fn one<'py>(args: &Bound<'py, PyTuple>, name: &str) -> PyResult<Bound<'py, PyAny>> {
    if args.len() != 1 {
        return Err(PyTypeError::new_err(format!(
            "{name}() takes exactly 1 argument ({} given)",
            args.len()
        )));
    }
    args.get_item(0)
}

#[pymethods]
impl Function {
    #[pyo3(signature = (*args))]
    fn __call__<'py>(
        &self,
        py: Python<'py>,
        args: &Bound<'py, PyTuple>,
    ) -> PyResult<Bound<'py, PyAny>> {
        match self.kind {
            Kind::PrintLine => {
                let options = PyDict::new(py);
                options.set_item("flush", true)?;
                py.import("builtins")?.call_method(
                    "print",
                    (one(args, "_print_line")?,),
                    Some(&options),
                )
            }
            Kind::NeverInterrupted => py
                .import("threading")?
                .call_method0("Event")?
                .call_method1("wait", (one(args, "_never_interrupted")?,)),
            Kind::UnavailableState => py
                .import(&*full(".services"))?
                .getattr("_UnavailableState")?
                .call0(),
            Kind::EmptyMapping => py
                .import("types")?
                .call_method1("MappingProxyType", (PyDict::new(py),)),
        }
    }

    fn __repr__(slf: &Bound<'_, Self>) -> PyResult<String> {
        let name: String = slf.getattr("__qualname__")?.extract()?;
        Ok(format!("<function {name} at {:p}>", slf.as_ptr()))
    }

    /// A name, as a Python function reduces: `copy` keeps the object, `pickle` stores the name.
    fn __reduce__<'py>(slf: &Bound<'py, Self>) -> PyResult<Bound<'py, PyAny>> {
        slf.getattr("__qualname__")
    }
}

/// A method of `_UnavailableState`: every operation raises.
#[pyclass(frozen)]
struct Unavailable;

#[pymethods]
impl Unavailable {
    #[pyo3(signature = (*_args, **_kwargs))]
    fn __call__(
        &self,
        _args: &Bound<'_, PyTuple>,
        _kwargs: Option<&Bound<'_, PyDict>>,
    ) -> PyResult<()> {
        Err(PyRuntimeError::new_err("state service is unavailable"))
    }
}

/// `_UnavailableState`, a plain Python class as in Nous, so that `copy` and `pickle` treat its
/// instances as Nous does.
fn unavailable_state(py: Python<'_>) -> PyResult<()> {
    let body = PyDict::new(py);
    body.set_item("__module__", module_string(py, ".services"))?;
    for name in ["get", "set", "delete"] {
        body.set_item(name, Bound::new(py, Unavailable)?)?;
    }
    let class = new_class(py, "_UnavailableState", &PyTuple::empty(py), &body)?;
    module(py, ".services")?.add("_UnavailableState", class)
}

fn function<'py>(
    py: Python<'py>,
    kind: Kind,
    owner: &str,
    qualified: &str,
) -> PyResult<Bound<'py, PyAny>> {
    let object = Bound::new(py, Function { kind })?.into_any();
    let name = qualified.rsplit('.').next().unwrap_or(qualified);
    object.setattr("__module__", module_string(py, owner))?;
    object.setattr("__name__", name)?;
    object.setattr("__qualname__", qualified)?;
    Ok(object)
}

pub fn empty_mapping<'py>(
    py: Python<'py>,
    owner: &str,
    qualified: &str,
) -> PyResult<Bound<'py, PyAny>> {
    function(py, Kind::EmptyMapping, owner, qualified)
}

pub fn install(py: Python<'_>) -> PyResult<()> {
    for (owner, name, kind) in [
        (".commands", "_print_line", Kind::PrintLine),
        (".commands", "_never_interrupted", Kind::NeverInterrupted),
        (".services", "_unavailable_state", Kind::UnavailableState),
    ] {
        module(py, owner)?.add(name, function(py, kind, owner, name)?)?;
    }
    unavailable_state(py)
}
