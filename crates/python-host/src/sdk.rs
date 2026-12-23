//! The plugin SDK of the upstream agent, built in Rust: its record types from generated tables, and
//! the first slice of behaviour, which is one tool and one guard. The package name is in
//! `sdk/spec.rs`. Declarations, messages and docstrings follow the upstream SDK
//! (MIT, Copyright (c) 2025 Nous Research, see `LICENSE-UPSTREAM-AGENT`).

use pyo3::exceptions::PyOSError;
use pyo3::prelude::*;
use pyo3::types::PyList;
use std::path::Path;

mod bridge;
mod checks;
mod construct;
mod context;
mod copier;
mod event;
mod generated;
mod guard;
mod helpers;
pub mod lab;
mod memory;
mod native;
mod plugin;
#[cfg(test)]
mod slice_tests;
mod spec;
#[cfg(test)]
mod tests;

/// The route uses the upstream `tools.py` unchanged. It reads tool signatures and arguments.
fn load_tools(py: Python<'_>, path: &Path) -> PyResult<()> {
    let path = path
        .to_str()
        .ok_or_else(|| PyOSError::new_err("the tools.py path is not UTF-8"))?;
    let util = py.import("importlib.util")?;
    let name = spec::full(".tools");
    let specification = util.call_method1("spec_from_file_location", (&*name, path))?;
    let tools = util.call_method1("module_from_spec", (&specification,))?;
    py.import("sys")?
        .getattr("modules")?
        .set_item(&*name, &tools)?;
    specification
        .getattr("loader")?
        .call_method1("exec_module", (&tools,))?;
    construct::module(py, spec::PACKAGE)?.add("tools", tools)
}

/// Make the SDK package. `tools` is the path of the pinned `tools.py`.
fn install(py: Python<'_>, tools: &Path) -> PyResult<()> {
    construct::module(py, spec::PACKAGE)?.add("__path__", PyList::empty(py))?;
    helpers::install(py)?;
    event::install(py)?;
    for item in generated::ITEMS {
        construct::define(py, item)?;
    }
    for item in generated::REEXPORTS {
        construct::define(py, item)?;
    }
    guard::install(py)?;
    memory::install(py)?;
    load_tools(py, tools)?;
    plugin::install(py)
}
