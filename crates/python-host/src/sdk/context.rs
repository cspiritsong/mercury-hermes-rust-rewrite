//! What a call context gives a plugin: the ported getters, and the services object of this host.

use super::helpers::{not_offered, refusal};
use super::spec::full;
use pyo3::exceptions::PyRuntimeError;
use pyo3::prelude::*;
use pyo3::types::PyDict;

/// A context field that the host binds, or the error of the pinned SDK when it is not bound.
fn bound<'py>(
    instance: &Bound<'py, PyAny>,
    field: &str,
    missing: &'static str,
) -> PyResult<Bound<'py, PyAny>> {
    let value = instance.getattr(field)?;
    if value.is_none() {
        return Err(PyRuntimeError::new_err(missing));
    }
    Ok(value)
}

/// `_Invocation.services`.
pub fn services<'py>(instance: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    bound(
        instance,
        "_services",
        "No profile services bound to this invocation",
    )
}

/// `_Invocation.session`.
pub fn session<'py>(instance: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    bound(instance, "_session", "No session bound to this invocation")
}

/// `ToolCall.interrupted`.
pub fn interrupted<'py>(instance: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    instance.getattr("_interrupted")?.call0()
}

/// `Services.data_dir`.
pub fn data_dir<'py>(instance: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    instance.getattr("_directory")?.call0()
}

/// A service that this host does not have. Reading any part of it raises.
#[pyclass(frozen)]
struct Refused {
    part: String,
}

#[pymethods]
impl Refused {
    fn __getattr__(&self, name: &str) -> PyResult<()> {
        Err(refusal(&format!("{}.{name}", self.part)))
    }
}

pub fn refused<'py>(py: Python<'py>, part: String) -> PyResult<Bound<'py, PyAny>> {
    Ok(Bound::new(py, Refused { part })?.into_any())
}

/// The data folder of the plugin in the serving profile, through the host's own storage helper.
#[pyclass(frozen)]
struct DataDirectory {
    host: Py<PyAny>,
}

#[pymethods]
impl DataDirectory {
    fn __call__<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let host = self.host.bind(py);
        let storage = host.getattr("_compat")?;
        if storage.is_none() {
            return Err(refusal("Services.data_dir without a profile"));
        }
        storage.call_method1("plugin_data_dir", (host.getattr("plugin_id")?,))
    }
}

/// `Services` for one activation. Only the data folder works; each other part refuses by name.
pub fn host_services<'py>(host: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    let py = host.py();
    let class = py.import(&*full(".services"))?.getattr("Services")?;
    let missing = py.import("dataclasses")?.getattr("MISSING")?;
    let values = PyDict::new(py);
    for field in py
        .import("dataclasses")?
        .call_method1("fields", (&class,))?
        .try_iter()?
    {
        let field = field?;
        let name: String = field.getattr("name")?.extract()?;
        // A field with a default (`state`) keeps it: the pinned default also refuses each use.
        if !field.getattr("default_factory")?.is(&missing) {
            continue;
        }
        let part = format!("Services.{}", name.trim_start_matches('_'));
        let value = if name == "_directory" {
            let host = host.clone().unbind();
            Bound::new(py, DataDirectory { host })?.into_any()
        } else if name.starts_with('_') {
            not_offered(py, part, false)?
        } else {
            refused(py, part)?
        };
        values.set_item(name, value)?;
    }
    class.call((), Some(&values))
}
