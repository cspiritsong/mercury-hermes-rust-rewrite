//! `Plugin` with the declarations of the first slice: a tool, a guard and one setup function.
//! The pinned `tools.py` reads each signature. The checks and messages here are those of the pinned
//! `plugin.py`. Each other declaration of the pinned class refuses by name.

use super::construct::{module, new_class};
use super::helpers::refusal;
use super::spec::{full, module_string};
use pyo3::exceptions::{PyAttributeError, PyTypeError, PyValueError};
use pyo3::prelude::*;
use pyo3::sync::PyOnceLock;
use pyo3::types::{PyBool, PyDict, PyList, PyString, PyTuple};

/// The public names of the pinned class that this host does not offer.
const NOT_OFFERED: [&str; 33] = [
    "include",
    "provider",
    "providers",
    "provider_factories",
    "model_provider",
    "model_factories",
    "speech",
    "speech_factories",
    "memory",
    "memory_factory",
    "extensions",
    "command",
    "cli_command",
    "rpc",
    "auxiliary_task",
    "skill",
    "blueprint",
    "blueprints",
    "locale_dir",
    "idle_task",
    "platform",
    "platforms",
    "button",
    "http_route",
    "endpoints",
    "surfaces",
    "approval_transport",
    "system_prompt_section",
    "redaction_patterns",
    "session_env",
    "wrappers",
    "middleware",
    "declarations",
];

pub fn sdk<'py>(py: Python<'py>, owner: &str, name: &str) -> PyResult<Bound<'py, PyAny>> {
    py.import(&*full(owner))?.getattr(name)
}

/// An option as the caller gave it. `None` is a given value, so an absent one needs its own form.
struct Given(Option<Py<PyAny>>);

impl Given {
    fn or<'py>(self, absent: Bound<'py, PyAny>) -> Bound<'py, PyAny> {
        let py = absent.py();
        self.0.map_or(absent, |value| value.into_bound(py))
    }
}

fn given(value: &Bound<'_, PyAny>) -> PyResult<Given> {
    Ok(Given(Some(value.clone().unbind())))
}

fn is_text(value: &Bound<'_, PyAny>) -> bool {
    value.is_instance_of::<PyString>()
}

fn is_blank(value: &Bound<'_, PyAny>) -> PyResult<bool> {
    Ok(!value.call_method0("strip")?.is_truthy()?)
}

fn check_toolset(toolset: &Bound<'_, PyAny>) -> PyResult<()> {
    if !toolset.is_none() && (!is_text(toolset) || is_blank(toolset)?) {
        return Err(PyValueError::new_err("toolset must be a nonempty name"));
    }
    Ok(())
}

/// The summary without outer spaces. A summary that has text has exactly one line.
fn check_summary<'py>(summary: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    if is_text(summary) {
        let text = summary.call_method0("strip")?;
        if !summary.is_truthy()? || text.call_method0("splitlines")?.len()? == 1 {
            return Ok(text);
        }
    }
    Err(PyValueError::new_err(
        "summary must be a single line of text",
    ))
}

fn check_environment(names: &Bound<'_, PyAny>) -> PyResult<()> {
    let refused = || PyTypeError::new_err("requires_env must be a tuple of environment names");
    for name in names.cast::<PyTuple>().map_err(|_| refused())?.iter() {
        if !is_text(&name) || is_blank(&name)? {
            return Err(refused());
        }
    }
    Ok(())
}

/// `tools.parameters`: the name of a function and its parameters with evaluated annotations.
fn parameters<'py>(
    callback: &Bound<'py, PyAny>,
) -> PyResult<(Bound<'py, PyAny>, Vec<Bound<'py, PyAny>>)> {
    sdk(callback.py(), ".tools", "parameters")?
        .call1((callback,))?
        .extract()
}

/// `field.annotation in (Parameter.empty, expected)`.
fn takes(field: &Bound<'_, PyAny>, expected: &Bound<'_, PyAny>) -> PyResult<bool> {
    let empty = field.getattr("empty")?;
    PyTuple::new(field.py(), [&empty, expected])?.contains(field.getattr("annotation")?)
}

fn is_positional(field: &Bound<'_, PyAny>) -> PyResult<bool> {
    let kinds = [
        field.getattr("POSITIONAL_ONLY")?,
        field.getattr("POSITIONAL_OR_KEYWORD")?,
    ];
    PyTuple::new(field.py(), kinds)?.contains(field.getattr("kind")?)
}

/// Export a module-level `plugin` to declare tools and event handlers.
#[pyclass(frozen)]
pub struct Plugin {
    tools: Py<PyDict>,
    subscriptions: Py<PyList>,
    setup: PyOnceLock<Py<PyAny>>,
}

#[pymethods]
impl Plugin {
    #[new]
    fn new(py: Python<'_>) -> Self {
        Self {
            tools: PyDict::new(py).unbind(),
            subscriptions: PyList::empty(py).unbind(),
            setup: PyOnceLock::new(),
        }
    }

    #[getter]
    pub fn tools<'py>(&self, py: Python<'py>) -> Bound<'py, PyTuple> {
        self.tools.bind(py).values().to_tuple()
    }

    #[getter]
    pub fn subscriptions<'py>(&self, py: Python<'py>) -> Bound<'py, PyTuple> {
        self.subscriptions.bind(py).to_tuple()
    }

    #[getter]
    pub fn initializer<'py>(&self, py: Python<'py>) -> Option<Bound<'py, PyAny>> {
        self.setup.get(py).map(|setup| setup.bind(py).clone())
    }

    fn setup<'py>(&self, r#fn: Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
        let py = r#fn.py();
        let twice = "Only one setup function is allowed per plugin";
        if self.setup.get(py).is_some() {
            return Err(PyValueError::new_err(twice));
        }
        let (name, fields) = parameters(&r#fn)?;
        let context = sdk(py, ".services", "SetupContext")?;
        let [field] = fields.as_slice() else {
            return Err(setup_error(&name, "expects (ctx: SetupContext)"));
        };
        if !takes(field, &context)? {
            return Err(setup_error(&name, "expects (ctx: SetupContext)"));
        }
        if !is_positional(field)? {
            return Err(setup_error(&name, "expects one positional context"));
        }
        self.setup
            .set(py, r#fn.clone().unbind())
            .map_err(|_| PyValueError::new_err(twice))?;
        Ok(r#fn)
    }

    #[pyo3(signature = (r#fn=None, *, available=None, toolset=None, summary=Given(None), emoji=Given(None), requires_env=Given(None)))]
    fn tool<'py>(
        slf: &Bound<'py, Self>,
        r#fn: Option<Bound<'py, PyAny>>,
        available: Option<Bound<'py, PyAny>>,
        toolset: Option<Bound<'py, PyAny>>,
        #[pyo3(from_py_with = given)] summary: Given,
        #[pyo3(from_py_with = given)] emoji: Given,
        #[pyo3(from_py_with = given)] requires_env: Given,
    ) -> PyResult<Bound<'py, PyAny>> {
        let py = slf.py();
        let none = py.None().into_bound(py);
        let empty = PyString::new(py, "").into_any();
        let available = match available {
            Some(check) => sdk(py, ".tools", "availability_check")?.call1((check,))?,
            None => none.clone(),
        };
        let toolset = toolset.unwrap_or(none);
        check_toolset(&toolset)?;
        let summary = check_summary(&summary.or(empty.clone()))?;
        let emoji = emoji.or(empty);
        if !is_text(&emoji) {
            return Err(PyTypeError::new_err("emoji must be a string"));
        }
        let requires_env = requires_env.or(PyTuple::empty(py).into_any());
        check_environment(&requires_env)?;
        let declare = Bound::new(
            py,
            DeclareTool {
                plugin: slf.clone().unbind(),
                options: (available, toolset, emoji, requires_env)
                    .into_pyobject(py)?
                    .unbind(),
                summary: summary.unbind(),
            },
        )?;
        match r#fn {
            Some(callback) => declare.call1((callback,)),
            None => Ok(declare.into_any()),
        }
    }

    #[pyo3(signature = (event, *, hold_stream=Given(None)))]
    fn on<'py>(
        slf: &Bound<'py, Self>,
        event: Bound<'py, PyAny>,
        #[pyo3(from_py_with = given)] hold_stream: Given,
    ) -> PyResult<Bound<'py, PyAny>> {
        let py = slf.py();
        if !event.is_instance(&sdk(py, ".hooks", "Hook")?)? {
            return Err(PyTypeError::new_err(
                "Select a hook from a domain, such as model.output",
            ));
        }
        // `model.output` is not offered, so no event that a plugin can name holds the stream.
        let hold_stream = hold_stream.or(PyBool::new(py, false).to_owned().into_any());
        if hold_stream.is_truthy()? {
            return Err(PyValueError::new_err(
                "Only model.output can hold the stream",
            ));
        }
        let subscribe = Subscribe {
            plugin: slf.clone().unbind(),
            event: event.unbind(),
            hold_stream: hold_stream.unbind(),
        };
        Ok(Bound::new(py, subscribe)?.into_any())
    }

    /// Whether this callback is already part of the declaration.
    pub fn owns(&self, callback: &Bound<'_, PyAny>) -> PyResult<bool> {
        let py = callback.py();
        if self.initializer(py).is_some_and(|setup| setup.is(callback)) {
            return Ok(true);
        }
        for tool in self.tools(py).iter() {
            let check = tool.getattr("available")?;
            let wrapped = check.getattr_opt("__wrapped__")?;
            if tool.getattr("function")?.is(callback)
                || check.is(callback)
                || wrapped.is_some_and(|inner| inner.is(callback))
            {
                return Ok(true);
            }
        }
        for subscription in self.subscriptions(py).iter() {
            if subscription.getattr("callback")?.is(callback) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn __getattr__(&self, name: &str) -> PyResult<()> {
        if NOT_OFFERED.contains(&name) {
            return Err(refusal(&format!("Plugin.{name}")));
        }
        Err(PyAttributeError::new_err(format!(
            "'Plugin' object has no attribute '{name}'"
        )))
    }
}

fn setup_error(name: &Bound<'_, PyAny>, problem: &str) -> PyErr {
    PyTypeError::new_err(format!("{name}: setup {problem}"))
}

/// The decorator that `Plugin.tool(...)` gives.
#[pyclass(frozen)]
struct DeclareTool {
    plugin: Py<Plugin>,
    options: Py<PyTuple>,
    summary: Py<PyAny>,
}

#[pymethods]
impl DeclareTool {
    fn __call__<'py>(&self, callback: Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
        let py = callback.py();
        let (available, toolset, emoji, environment): (
            Bound<'_, PyAny>,
            Bound<'_, PyAny>,
            Bound<'_, PyAny>,
            Bound<'_, PyAny>,
        ) = self.options.bind(py).extract()?;
        let options = PyDict::new(py);
        options.set_item("summary", &self.summary)?;
        let tool = sdk(py, ".tools", "declare_tool")?.call(
            (&callback, available, toolset, emoji, environment),
            Some(&options),
        )?;
        let name = tool.getattr("name")?;
        let tools = self.plugin.get().tools.bind(py);
        if tools.contains(&name)? {
            return Err(PyValueError::new_err(format!("Duplicate tool: {name}")));
        }
        tools.set_item(name, tool)?;
        Ok(callback)
    }
}

/// The decorator that `Plugin.on(...)` gives.
#[pyclass(frozen)]
struct Subscribe {
    plugin: Py<Plugin>,
    event: Py<PyAny>,
    hold_stream: Py<PyAny>,
}

#[pymethods]
impl Subscribe {
    fn __call__<'py>(&self, callback: Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
        let py = callback.py();
        let (name, fields) = parameters(&callback)?;
        let event = self.event.bind(py).getattr("event")?;
        let context = sdk(py, ".invocation", "HookContext")?;
        let mut fits = fields.len() == 2;
        for (field, expected) in fields.iter().zip([&context, &event]) {
            fits = fits && is_positional(field)? && takes(field, expected)?;
        }
        if !fits {
            let event = event.getattr("__name__")?;
            return Err(PyTypeError::new_err(format!(
                "{name}: expected (ctx: HookContext, event: {event})"
            )));
        }
        let subscription = sdk(py, ".plugin", "Subscription")?.call1((
            &self.event,
            &callback,
            &self.hold_stream,
        ))?;
        self.plugin
            .get()
            .subscriptions
            .bind(py)
            .append(subscription)?;
        Ok(callback)
    }
}

/// The hook domain `tool`. `before_call` is the only event that this slice delivers.
fn tool_domain(py: Python<'_>) -> PyResult<Bound<'_, PyAny>> {
    let actions = (
        sdk(py, ".actions", "ToolBlock")?,
        sdk(py, ".actions", "RequestApproval")?,
    );
    let before_call = sdk(py, ".hooks", "Hook")?.call1((
        "pre_tool_call",
        sdk(py, ".snapshots", "ToolProposed")?,
        actions,
        "decide",
    ))?;
    let body = PyDict::new(py);
    body.set_item("__module__", module_string(py, ".hooks"))?;
    body.set_item("before_call", before_call)?;
    new_class(py, "tool", &PyTuple::empty(py), &body)
}

/// The names of the slice that no table holds. `tools.py` must be loaded.
pub fn install(py: Python<'_>) -> PyResult<()> {
    let class = py.get_type::<Plugin>();
    class.setattr("__module__", module_string(py, ".plugin"))?;
    module(py, ".plugin")?.add("Plugin", &class)?;
    let domain = tool_domain(py)?;
    module(py, ".hooks")?.add("tool", &domain)?;
    let package = module(py, ".")?;
    package.add("tool", domain)?;
    package.add("Plugin", class)?;
    package.add("ToolParams", sdk(py, ".tools", "ToolParams")?)?;
    package.add("ToolError", sdk(py, ".tools", "ToolError")?)?;
    package.add("API_VERSION", "0.1.0-beta")
}
