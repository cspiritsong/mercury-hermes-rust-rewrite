//! THROWAWAY lab wiring. Remove this file with the `sdk-lab` feature when the real load seam lands.
//!
//! The crate compiles this module only for its tests and with the `sdk-lab` feature, which is off by
//! default. The built host then still does nothing with it, unless `SDK_TOOLS_PATH` names the pinned
//! `tools.py`. The dispatcher `host.py` has no change: the wiring replaces two of its attributes.

use super::bridge;
use super::plugin::Plugin;
use super::spec::PACKAGE;
use pyo3::prelude::*;
use pyo3::sync::PyOnceLock;
use pyo3::types::PyDict;
use std::path::{Path, PathBuf};

fn tools_path() -> Option<PathBuf> {
    std::env::var_os("SDK_TOOLS_PATH").map(PathBuf::from)
}

/// Install the SDK for a script or a worker, when the lab names `tools.py`.
pub fn install(py: Python<'_>) -> PyResult<()> {
    match tools_path() {
        Some(tools) => install_once(py, &tools),
        None => Ok(()),
    }
}

/// Install the SDK and make the dispatcher load SDK plugins, when the lab names `tools.py`.
pub fn wire(py: Python<'_>, dispatcher: &Bound<'_, PyModule>) -> PyResult<()> {
    match tools_path() {
        Some(tools) => wire_with(py, dispatcher, &tools),
        None => Ok(()),
    }
}

pub fn install_once(py: Python<'_>, tools: &Path) -> PyResult<()> {
    let modules = py.import("sys")?.getattr("modules")?;
    if modules.contains(PACKAGE)? {
        return Ok(());
    }
    super::install(py, tools)
}

pub fn wire_with(py: Python<'_>, dispatcher: &Bound<'_, PyModule>, tools: &Path) -> PyResult<()> {
    install_once(py, tools)?;
    let original = dispatcher.getattr("load")?.unbind();
    dispatcher.setattr("load", Bound::new(py, Loader { original })?)
}

/// The dispatcher's `load`. A module that exports a `Plugin` gets an entry point in its place.
#[pyclass(frozen)]
struct Loader {
    original: Py<PyAny>,
}

#[pymethods]
impl Loader {
    fn __call__<'py>(
        &self,
        plugin_dir: Bound<'py, PyAny>,
        name: Bound<'py, PyAny>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let py = name.py();
        let module = self.original.bind(py).call1((plugin_dir, name))?;
        let Some(plugin) = declaration(&module)? else {
            return Ok(module);
        };
        let entry = PyDict::new(py);
        entry.set_item("register", Bound::new(py, Register { plugin })?)?;
        py.import("types")?
            .getattr("SimpleNamespace")?
            .call((), Some(&entry))
    }
}

/// The exported `Plugin`. A `register` function that the declaration does not own wins, as in the
/// pinned loader.
fn declaration(module: &Bound<'_, PyAny>) -> PyResult<Option<Py<Plugin>>> {
    let names = module.getattr("__dict__")?.cast_into::<PyDict>()?;
    let Some(exported) = names.get_item("plugin")? else {
        return Ok(None);
    };
    let Ok(plugin) = exported.cast_into::<Plugin>() else {
        return Ok(None);
    };
    if let Some(register) = names.get_item("register")?
        && register.is_callable()
        && !plugin.get().owns(&register)?
    {
        return Ok(None);
    }
    Ok(Some(plugin.unbind()))
}

/// What the dispatcher calls as `register(ctx)`.
#[pyclass(frozen)]
struct Register {
    plugin: Py<Plugin>,
}

#[pymethods]
impl Register {
    fn __call__(&self, host: &Bound<'_, PyAny>) -> PyResult<()> {
        let original = host.getattr("_call_tool")?.unbind();
        host.setattr("_call_tool", Bound::new(host.py(), CallTool { original })?)?;
        bridge::activate(self.plugin.bind(host.py()), host)
    }
}

static CURRENT: PyOnceLock<Py<PyAny>> = PyOnceLock::new();

/// A `ContextVar` with the running call and its session ID. Tool calls run beside each other.
fn current(py: Python<'_>) -> PyResult<&Bound<'_, PyAny>> {
    CURRENT
        .get_or_try_init(py, || {
            py.import("contextvars")?
                .getattr("ContextVar")?
                .call1(("sdk_call",))
                .map(Bound::unbind)
        })
        .map(|variable| variable.bind(py))
}

/// The running call, or `None`, and the ID of its session, or an empty text.
pub fn current_call(py: Python<'_>) -> PyResult<(Bound<'_, PyAny>, Bound<'_, PyAny>)> {
    current(py)?
        .call_method1("get", ((py.None(), ""),))?
        .extract()
}

/// The host's `_call_tool`, which has the running call and the session that a handler does not get.
#[pyclass(frozen)]
struct CallTool {
    original: Py<PyAny>,
}

#[pymethods]
impl CallTool {
    #[pyo3(signature = (params, running=None))]
    fn __call__<'py>(
        &self,
        params: Bound<'py, PyDict>,
        running: Option<Bound<'py, PyAny>>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let py = params.py();
        let session = match params.get_item("context")? {
            Some(context) => context.call_method1("get", ("session_id",))?,
            None => py.None().into_bound(py),
        };
        let session = if session.is_none() {
            "".into_pyobject(py)?.into_any()
        } else {
            session
        };
        let token = current(py)?.call_method1("set", ((&running, session),))?;
        let result = self.original.bind(py).call1((params, running));
        current(py)?.call_method1("reset", (token,))?;
        result
    }
}
