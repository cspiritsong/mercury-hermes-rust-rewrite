//! A hand-written method as Python sees a function: it binds to an instance, and it has the name,
//! qualified name and signature of the Nous method.

use super::spec::{Port, module_string};
use super::{checks, context, event};
use pyo3::exceptions::PyTypeError;
use pyo3::prelude::*;
use pyo3::sync::PyOnceLock;
use pyo3::types::{PyDict, PyList, PyTuple};

static METHOD_TYPE: PyOnceLock<Py<PyAny>> = PyOnceLock::new();

fn run<'py>(port: Port, instance: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    match port {
        Port::InvocationServices => return context::services(instance),
        Port::InvocationSession => return context::session(instance),
        Port::ToolCallInterrupted => return context::interrupted(instance),
        Port::ServicesDataDir => return context::data_dir(instance),
        Port::EventPostInit => event::post_event(instance),
        Port::CliArgumentPostInit => checks::cli_argument(instance),
        Port::CliArgumentValidateValues => checks::cli_argument_values(instance),
        Port::CliResultPostInit => checks::cli_result(instance),
        Port::ForwardPostInit => checks::forward(instance),
        Port::ButtonPostInit => checks::button(instance),
        Port::HttpRoutePostInit => checks::http_route(instance),
        Port::PlatformPostInit => checks::platform(instance),
    }?;
    Ok(instance.py().None().into_bound(instance.py()))
}

#[pyclass(frozen, dict, name = "function")]
struct NativeMethod {
    port: Port,
    qualified: String,
}

#[pymethods]
impl NativeMethod {
    fn __get__<'py>(
        slf: &Bound<'py, Self>,
        instance: &Bound<'py, PyAny>,
        _owner: &Bound<'py, PyAny>,
    ) -> PyResult<Bound<'py, PyAny>> {
        if instance.is_none() {
            return Ok(slf.clone().into_any());
        }
        METHOD_TYPE
            .import(slf.py(), "types", "MethodType")?
            .call1((slf, instance))
    }

    /// The only parameter is `self`, with the messages that a Python function gives.
    #[pyo3(signature = (*args))]
    fn __call__<'py>(&self, args: &Bound<'py, PyTuple>) -> PyResult<Bound<'py, PyAny>> {
        let name = &self.qualified;
        match args.len() {
            0 => Err(PyTypeError::new_err(format!(
                "{name}() missing 1 required positional argument: 'self'"
            ))),
            1 => run(self.port, &args.get_item(0)?),
            given => Err(PyTypeError::new_err(format!(
                "{name}() takes 1 positional argument but {given} were given"
            ))),
        }
    }

    fn __repr__(slf: &Bound<'_, Self>) -> String {
        format!("<function {} at {:p}>", slf.get().qualified, slf.as_ptr())
    }
}

/// `inspect.Signature` of `(self) -> None`.
fn own_signature(py: Python<'_>) -> PyResult<Bound<'_, PyAny>> {
    let inspect = py.import("inspect")?;
    let parameter = inspect.getattr("Parameter")?;
    let own = parameter.call1(("self", parameter.getattr("POSITIONAL_OR_KEYWORD")?))?;
    let options = PyDict::new(py);
    options.set_item("return_annotation", py.None())?;
    inspect
        .getattr("Signature")?
        .call((PyList::new(py, [own])?,), Some(&options))
}

/// The property `class.name` of module `owner`, around a ported getter.
pub fn property<'py>(
    py: Python<'py>,
    port: Port,
    owner: &str,
    class: &str,
    name: &str,
) -> PyResult<Bound<'py, PyAny>> {
    let qualified = format!("{class}.{name}");
    let getter = Bound::new(
        py,
        NativeMethod {
            port,
            qualified: qualified.clone(),
        },
    )?;
    getter.setattr("__module__", module_string(py, owner))?;
    getter.setattr("__name__", name)?;
    getter.setattr("__qualname__", qualified)?;
    getter.setattr("__doc__", py.None())?;
    py.import("builtins")?.call_method1("property", (getter,))
}

/// The method `class.name` of module `owner`.
pub fn method<'py>(
    py: Python<'py>,
    port: Port,
    owner: &str,
    class: &str,
    name: &str,
) -> PyResult<Bound<'py, PyAny>> {
    let qualified = format!("{class}.{name}");
    let object = Bound::new(
        py,
        NativeMethod {
            port,
            qualified: qualified.clone(),
        },
    )?
    .into_any();
    let annotations = PyDict::new(py);
    annotations.set_item("return", py.None())?;
    object.setattr("__module__", module_string(py, owner))?;
    object.setattr("__name__", name)?;
    object.setattr("__qualname__", qualified)?;
    object.setattr("__doc__", py.None())?;
    object.setattr("__annotations__", annotations)?;
    object.setattr("__signature__", own_signature(py)?)?;
    Ok(object)
}
