//! An abstract base class with the shape of the pinned `MemoryProvider`: member names, parameters,
//! abstract members and default answers. This host does not deliver memory from an SDK plugin.

use super::construct::{module, new_class};
use pyo3::exceptions::PyNotImplementedError;
use pyo3::prelude::*;
use pyo3::types::{PyDict, PyList, PyTuple};

/// What a member that a provider does not write gives.
#[derive(Clone, Copy)]
enum Answer {
    None,
    Text,
    List,
    Dict,
    ConfigFields,
    NoSuchTool,
    NoConfigStore,
}

#[derive(Clone, Copy)]
enum Parameter {
    Required(&'static str),
    /// Positional, with the default `None`.
    Optional(&'static str),
    /// Keyword-only, with an empty text, `False` or `None` as the default.
    TextOption(&'static str),
    Flag(&'static str),
    Option(&'static str),
    /// `**kwargs`.
    Rest,
}

use Parameter::{Flag, Option as Choice, Optional, Required, Rest, TextOption};

type Member = (&'static str, &'static [Parameter], Answer);

/// The parameter with the profile folder. Upstream code passes it by this name.
const HOME: &str = "hermes_home";

const ABSTRACT: [Member; 4] = [
    ("name", &[], Answer::None),
    ("is_available", &[], Answer::None),
    ("initialize", &[Required("session_id"), Rest], Answer::None),
    ("get_tool_schemas", &[], Answer::None),
];

const CONCRETE: [Member; 23] = [
    ("bind_store", &[Required("store")], Answer::None),
    ("unavailable_reason", &[], Answer::Text),
    ("system_prompt_block", &[], Answer::Text),
    (
        "prefetch",
        &[Required("query"), TextOption("session_id")],
        Answer::Text,
    ),
    (
        "queue_prefetch",
        &[Required("query"), TextOption("session_id")],
        Answer::None,
    ),
    ("recall_status", &[], Answer::None),
    (
        "sync_turn",
        &[
            Required("user_content"),
            Required("assistant_content"),
            TextOption("session_id"),
            Choice("messages"),
            Choice("turn_author"),
        ],
        Answer::None,
    ),
    (
        "handle_tool_call",
        &[Required("tool_name"), Required("args"), Rest],
        Answer::NoSuchTool,
    ),
    ("shutdown", &[], Answer::None),
    (
        "on_turn_start",
        &[Required("turn_number"), Required("message"), Rest],
        Answer::None,
    ),
    ("identity_signature", &[], Answer::Dict),
    ("on_session_end", &[Required("messages")], Answer::None),
    (
        "on_session_switch",
        &[
            Required("new_session_id"),
            TextOption("parent_session_id"),
            Flag("reset"),
            Flag("rewound"),
            Rest,
        ],
        Answer::None,
    ),
    ("on_pre_compress", &[Required("messages")], Answer::Text),
    (
        "on_delegation",
        &[
            Required("task"),
            Required("result"),
            TextOption("child_session_id"),
            Rest,
        ],
        Answer::None,
    ),
    ("get_config_schema", &[], Answer::List),
    (
        "save_config",
        &[Required("values"), Required(HOME)],
        Answer::None,
    ),
    (
        "on_memory_write",
        &[
            Required("action"),
            Required("target"),
            Required("content"),
            Optional("metadata"),
        ],
        Answer::None,
    ),
    ("backup_paths", &[], Answer::List),
    (
        "on_profile_created",
        &[Required("profile_name"), Required(HOME)],
        Answer::None,
    ),
    (
        "on_profile_renamed",
        &[Required("old_name"), Required("new_name"), Required(HOME)],
        Answer::None,
    ),
    (
        "read_config_fields",
        &[Required(HOME)],
        Answer::ConfigFields,
    ),
    (
        "write_config_fields",
        &[Required("values"), Required(HOME)],
        Answer::NoConfigStore,
    ),
];

/// One `inspect.Parameter`.
fn parameter<'py>(py: Python<'py>, item: &Parameter) -> PyResult<Bound<'py, PyAny>> {
    let none = || py.None().into_bound(py);
    let (name, kind, default) = match *item {
        Required(name) => (name, "POSITIONAL_OR_KEYWORD", None),
        Optional(name) => (name, "POSITIONAL_OR_KEYWORD", Some(none())),
        TextOption(name) => (name, "KEYWORD_ONLY", Some("".into_pyobject(py)?.into_any())),
        Flag(name) => (
            name,
            "KEYWORD_ONLY",
            Some(false.into_pyobject(py)?.to_owned().into_any()),
        ),
        Choice(name) => (name, "KEYWORD_ONLY", Some(none())),
        Rest => ("kwargs", "VAR_KEYWORD", None),
    };
    let class = py.import("inspect")?.getattr("Parameter")?;
    let options = PyDict::new(py);
    if let Some(default) = default {
        options.set_item("default", default)?;
    }
    class.call((name, class.getattr(kind)?), Some(&options))
}

fn signature<'py>(py: Python<'py>, parameters: &[Parameter]) -> PyResult<Bound<'py, PyAny>> {
    let items = PyList::new(py, [parameter(py, &Required("self"))?])?;
    for item in parameters {
        items.append(parameter(py, item)?)?;
    }
    py.import("inspect")?.getattr("Signature")?.call1((items,))
}

/// A member as a class body holds a function: it binds to an instance and checks its arguments.
#[pyclass(frozen, dict, name = "function")]
struct ProviderMember {
    answer: Answer,
    signature: Py<PyAny>,
}

#[pymethods]
impl ProviderMember {
    fn __get__<'py>(
        slf: &Bound<'py, Self>,
        instance: &Bound<'py, PyAny>,
        _owner: &Bound<'py, PyAny>,
    ) -> PyResult<Bound<'py, PyAny>> {
        if instance.is_none() {
            return Ok(slf.clone().into_any());
        }
        slf.py()
            .import("types")?
            .getattr("MethodType")?
            .call1((slf, instance))
    }

    #[pyo3(signature = (*args, **kwargs))]
    fn __call__<'py>(
        &self,
        args: &Bound<'py, PyTuple>,
        kwargs: Option<&Bound<'py, PyDict>>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let py = args.py();
        let given = self
            .signature
            .bind(py)
            .call_method("bind", args, kwargs)?
            .getattr("arguments")?;
        Ok(match self.answer {
            Answer::None => py.None().into_bound(py),
            Answer::Text => "".into_pyobject(py)?.into_any(),
            Answer::List => PyList::empty(py).into_any(),
            Answer::Dict => PyDict::new(py).into_any(),
            Answer::ConfigFields => {
                let fields = PyDict::new(py);
                fields.set_item("values", PyDict::new(py))?;
                fields.set_item("placeholders", PyDict::new(py))?;
                fields.into_any()
            }
            Answer::NoSuchTool => {
                let provider = given.get_item("self")?.getattr("name")?;
                let tool = given.get_item("tool_name")?;
                return Err(PyNotImplementedError::new_err(format!(
                    "Provider {provider} does not handle tool {tool}"
                )));
            }
            Answer::NoConfigStore => {
                let provider = given.get_item("self")?.getattr("name")?;
                return Err(PyNotImplementedError::new_err(format!(
                    "memory provider {provider} declares storage=provider but cannot write it"
                )));
            }
        })
    }
}

fn provider_member<'py>(py: Python<'py>, member: &Member) -> PyResult<Bound<'py, PyAny>> {
    let (name, parameters, answer) = *member;
    let signature = signature(py, parameters)?;
    let object = Bound::new(
        py,
        ProviderMember {
            answer,
            signature: signature.clone().unbind(),
        },
    )?
    .into_any();
    object.setattr("__name__", name)?;
    object.setattr("__qualname__", format!("MemoryProvider.{name}"))?;
    object.setattr("__module__", MODULE)?;
    object.setattr("__signature__", signature)?;
    Ok(object)
}

/// The module that the pinned class names. It is not made here.
const MODULE: &str = "agent.memory_provider";

pub fn install(py: Python<'_>) -> PyResult<()> {
    let abc = py.import("abc")?;
    let body = PyDict::new(py);
    body.set_item("__module__", MODULE)?;
    body.set_item("pre_compress_checkpoint_api_version", 1)?;
    for member in &ABSTRACT {
        let object = abc.call_method1("abstractmethod", (provider_member(py, member)?,))?;
        let object = if member.0 == "name" {
            py.import("builtins")?.call_method1("property", (object,))?
        } else {
            object
        };
        body.set_item(member.0, object)?;
    }
    for member in &CONCRETE {
        body.set_item(member.0, provider_member(py, member)?)?;
    }
    let bases = PyTuple::new(py, [abc.getattr("ABC")?])?;
    let class = new_class(py, "MemoryProvider", &bases, &body)?;
    for owner in [".providers", ".memory"] {
        module(py, owner)?.add("MemoryProvider", &class)?;
    }
    Ok(())
}
