//! Bind one `Plugin` declaration to the plugin host's registrars, as the pinned `Activation` does.

use super::context::{host_services, refused};
use super::helpers::not_offered;
use super::lab;
use super::plugin::{Plugin, sdk};
use super::{guard, spec::full};
use pyo3::prelude::*;
use pyo3::types::{PyDict, PyString};

/// The model sees at most this much of an error, as in the pinned host.
const ERROR_LIMIT: usize = 2_048;

/// `json.dumps(value, allow_nan=False, ensure_ascii=False)`.
fn dumps<'py>(value: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    let options = PyDict::new(value.py());
    options.set_item("allow_nan", false)?;
    options.set_item("ensure_ascii", false)?;
    value
        .py()
        .import("json")?
        .call_method("dumps", (value,), Some(&options))
}

/// `str(message)`, cut at the limit with a mark.
fn bounded<'py>(message: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    let text = message.str()?;
    if text.len()? <= ERROR_LIMIT {
        return Ok(text.into_any());
    }
    text.get_item(pyo3::types::PySlice::new(
        text.py(),
        0,
        isize::try_from(ERROR_LIMIT)?,
        1,
    ))?
    .add("… [truncated]")
}

/// Whether the call that runs now was cancelled.
#[pyclass(frozen)]
struct Interrupted {
    running: Py<PyAny>,
}

#[pymethods]
impl Interrupted {
    fn __call__(&self, py: Python<'_>) -> PyResult<bool> {
        let running = self.running.bind(py);
        Ok(!running.is_none() && running.getattr("_cancelled")?.is_truthy()?)
    }
}

#[pyclass(frozen)]
struct ToolHandler {
    tool: Py<PyAny>,
    services: Py<PyAny>,
}

impl ToolHandler {
    fn call_context<'py>(
        &self,
        py: Python<'py>,
        task_id: Option<Bound<'py, PyAny>>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let (running, session_id) = lab::current_call(py)?;
        let options = PyDict::new(py);
        let running = running.unbind();
        options.set_item("task_id", task_id)?;
        options.set_item("_interrupted", Bound::new(py, Interrupted { running })?)?;
        options.set_item("_services", &self.services)?;
        options.set_item("_session", refused(py, "SessionService".to_owned())?)?;
        sdk(py, ".invocation", "ToolCall")?.call((session_id,), Some(&options))
    }
}

#[pymethods]
impl ToolHandler {
    #[pyo3(signature = (arguments, task_id=None))]
    fn __call__<'py>(
        &self,
        arguments: Bound<'py, PyAny>,
        task_id: Option<Bound<'py, PyAny>>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let py = arguments.py();
        let tool = self.tool.bind(py);
        let payload = PyDict::new(py);
        let values = match tool.call_method1("parse", (arguments,)) {
            Ok(values) => values,
            Err(error) if error.is_instance(py, &sdk(py, ".tools", "ArgumentError")?) => {
                let text = error.value(py).str()?.add(" The tool was NOT invoked.")?;
                payload.set_item("error", bounded(&text)?)?;
                payload.set_item("error_type", "invalid_arguments")?;
                return dumps(&payload);
            }
            Err(error) => return Err(error),
        };
        let call = self.call_context(py, task_id)?;
        let result = tool.call_method1("run", (call, values))?;
        if result.is_instance_of::<PyString>() {
            return Ok(result);
        }
        if result.is_instance(&sdk(py, ".tools", "ToolError")?)? {
            payload.set_item("error", bounded(&result.getattr("message")?)?)?;
            // The class refuses a detail with the name `error`, so this adds fields only.
            payload.call_method1("update", (result.getattr("details")?,))?;
            return dumps(&payload);
        }
        dumps(&result)
    }
}

/// `check(services) is True`.
#[pyclass(frozen)]
struct Availability {
    check: Py<PyAny>,
    services: Py<PyAny>,
}

#[pymethods]
impl Availability {
    fn __call__(&self, py: Python<'_>) -> PyResult<bool> {
        let answer = self.check.bind(py).call1((&self.services,))?;
        Ok(answer.is(pyo3::types::PyBool::new(py, true)))
    }
}

#[pyclass(frozen)]
struct GuardHandler {
    subscription: Py<PyAny>,
    services: Py<PyAny>,
    plugin_id: Py<PyAny>,
}

#[pymethods]
impl GuardHandler {
    #[pyo3(signature = (**payload))]
    fn __call__<'py>(
        &self,
        py: Python<'py>,
        payload: Option<Bound<'py, PyDict>>,
    ) -> PyResult<Option<Bound<'py, PyDict>>> {
        let subscription = self.subscription.bind(py);
        let hook = subscription.getattr("hook")?;
        let payload = payload.unwrap_or_else(|| PyDict::new(py));
        let event = guard::project(&hook.getattr("event")?, &payload)?;
        let options = PyDict::new(py);
        options.set_item("_services", &self.services)?;
        options.set_item("_session", refused(py, "SessionService".to_owned())?)?;
        let context =
            sdk(py, ".invocation", "HookContext")?.call((&self.plugin_id,), Some(&options))?;
        let answer = subscription.getattr("callback")?.call1((context, event))?;
        guard::lower(&hook, &answer)
    }
}

/// Run the setup function. The host calls the cleanup that it gives once, at unload.
fn run_setup<'py>(
    setup: &Bound<'py, PyAny>,
    host: &Bound<'py, PyAny>,
    services: &Bound<'py, PyAny>,
) -> PyResult<()> {
    let py = host.py();
    let context = py
        .import(&*full(".services"))?
        .getattr("SetupContext")?
        .call1((
            host.getattr("plugin_id")?,
            services,
            host.getattr("on_unload")?,
            not_offered(py, "SetupContext.spawn".to_owned(), false)?,
        ))?;
    let cleanup = setup.call1((context,))?;
    if !cleanup.is_none() {
        host.call_method1("on_unload", (cleanup,))?;
    }
    Ok(())
}

fn register_tool<'py>(
    tool: &Bound<'py, PyAny>,
    host: &Bound<'py, PyAny>,
    services: &Bound<'py, PyAny>,
) -> PyResult<()> {
    let py = host.py();
    let handler = ToolHandler {
        tool: tool.clone().unbind(),
        services: services.clone().unbind(),
    };
    let toolset = tool.getattr("toolset")?;
    let toolset = if toolset.is_none() {
        host.getattr("plugin_id")?
    } else {
        toolset
    };
    let options = PyDict::new(py);
    options.set_item("description", tool.getattr("summary")?)?;
    options.set_item("emoji", tool.getattr("emoji")?)?;
    let check = tool.getattr("available")?;
    if !check.is_none() {
        let check = Availability {
            check: check.unbind(),
            services: services.clone().unbind(),
        };
        options.set_item("check_fn", Bound::new(py, check)?)?;
    }
    // `requires_env` is not passed on. In the pinned SDK it only describes the tool, and this
    // host would hide a tool whose variable is not set.
    host.call_method(
        "register_tool",
        (
            tool.getattr("name")?,
            toolset,
            tool.getattr("schema")?,
            Bound::new(py, handler)?,
        ),
        Some(&options),
    )?;
    Ok(())
}

/// Setup first, then the tools, then the guards.
pub fn activate<'py>(plugin: &Bound<'py, Plugin>, host: &Bound<'py, PyAny>) -> PyResult<()> {
    let py = host.py();
    let services = host_services(host)?;
    if let Some(setup) = plugin.get().initializer(py) {
        run_setup(&setup, host, &services)?;
    }
    for tool in plugin.get().tools(py).iter() {
        register_tool(&tool, host, &services)?;
    }
    for subscription in plugin.get().subscriptions(py).iter() {
        let name = subscription.getattr("hook")?.getattr("name")?;
        let handler = GuardHandler {
            subscription: subscription.unbind(),
            services: services.clone().unbind(),
            plugin_id: host.getattr("plugin_id")?.unbind(),
        };
        host.call_method1("register_hook", (name, Bound::new(py, handler)?))?;
    }
    Ok(())
}
