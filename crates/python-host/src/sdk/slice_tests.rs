//! Behaviour tests of the first slice: `Plugin`, one tool, one guard, their contexts and the lab
//! wiring. `TOOLS` stands in for the upstream `tools.py`, which this repository does not hold. The
//! published comparison runs the same code with the real file and with the upstream loader.

use super::tests::{check_in, names};
use super::{context, guard, lab};
use pyo3::prelude::*;
use pyo3::types::{PyDict, PyModule};
use std::ffi::{CStr, CString};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

const TOOLS: &str = r#"
import inspect
from typing import get_type_hints

class ToolParams: pass
class ArgumentError(TypeError): pass

class ToolError:
    def __init__(self, message, details=None):
        self.message, self.details = message, details or {}

class Tool:
    def parse(self, arguments):
        if "bad" in arguments: raise ArgumentError(arguments["bad"])
        if "crash" in arguments: raise ValueError("the parser crashed")
        return arguments
    def run(self, call, values): return self.function(call, **values)

def parameters(fn):
    hints = get_type_hints(fn)
    return fn.__name__, [p.replace(annotation=hints.get(p.name, p.empty)) for p in inspect.signature(fn).parameters.values()]

def availability_check(predicate):
    def check(services): return predicate()
    check.__wrapped__ = predicate
    return check

def declare_tool(fn, available, toolset, emoji, requires_env, *, summary=""):
    tool = Tool()
    tool.name, tool.function, tool.available, tool.toolset = fn.__name__, fn, available, toolset
    tool.emoji, tool.requires_env, tool.summary = emoji, requires_env, summary
    tool.schema = {"description": "from the schema", "parameters": {"type": "object"}}
    return tool
"#;

/// A plugin as an author writes it, with a tool, a guard and a setup function.
const PLUGIN: &str = r#"
import PACKAGE as sdk
from PACKAGE.hooks import tool
from PACKAGE.actions import ToolBlock, RequestApproval

plugin = sdk.Plugin()
log = []

@plugin.setup
def ready(ctx):
    log.append(("setup", ctx.plugin_id))
    return lambda: log.append(("cleanup",))

@plugin.tool
def probe(ctx, what="dict", value=None):
    log.append(("ran", what))
    if what == "error": return sdk.ToolError(value, {"kind": "expected"})
    if what == "context": return [ctx.session_id, ctx.task_id, ctx.interrupted]
    if what == "service": return ctx.services.settings.get("x")
    if what == "session": return ctx.session.cwd
    if what == "text": return value
    return {"value": value}

@plugin.tool(available=lambda: False)
def hidden(ctx): return None

@plugin.on(tool.before_call)
def guard(ctx, event):
    log.append(("guard", ctx.plugin_id, event.tool_name))
    answer = event.args.get("guard")
    if answer == "block": return ToolBlock("not now")
    if answer == "approve": return RequestApproval("please check")
    if answer == "raise": raise RuntimeError("the guard failed")
    if answer == "service": return ctx.services.http.get("x")
"#;

static FOLDER: LazyLock<Result<tempfile::TempDir, std::io::Error>> =
    LazyLock::new(tempfile::tempdir);

fn folder() -> PathBuf {
    FOLDER.as_ref().unwrap().path().to_owned()
}

/// The path of the stand-in `tools.py`. Every test of the SDK installs it.
pub fn tools() -> PathBuf {
    static WRITTEN: LazyLock<PathBuf> = LazyLock::new(|| {
        let path = folder().join("tools.py");
        std::fs::write(&path, TOOLS).unwrap();
        path
    });
    WRITTEN.clone()
}

fn plugin_folder(name: &str, source: &str) -> PathBuf {
    let path = folder().join(name);
    std::fs::create_dir_all(&path).unwrap();
    let source = source.replace("PACKAGE", super::spec::PACKAGE);
    std::fs::write(path.join("__init__.py"), source).unwrap();
    path
}

/// The real dispatcher with the lab wiring, after it activated one plugin.
fn host<'py>(py: Python<'py>, name: &str, source: &str) -> PyResult<Bound<'py, PyAny>> {
    let dispatcher = crate::helper(py)?;
    lab::wire_with(py, &dispatcher, &tools())?;
    let none = || py.None();
    let folder = plugin_folder(name, source);
    dispatcher.getattr("start")?.call1((
        folder.to_str().unwrap(),
        name,
        none(),
        none(),
        none(),
        none(),
        "test",
    ))
}

/// Run the cases with `host` as the host of `source`, and `log` as the list that the plugin wrote.
fn check_host(name: &str, source: &str, cases: &[(&CStr, &str)]) -> PyResult<()> {
    Python::initialize();
    Python::attach(|py| {
        let names = names(py)?;
        let host = host(py, name, source)?;
        names.set_item("host", &host)?;
        let module = py
            .import("sys")?
            .getattr("modules")?
            .call_method1("get", (host.getattr("_module")?,))?;
        if !module.is_none() {
            names.set_item("log", module.getattr_opt("log")?)?;
        }
        let call = c"lambda args, running=None, **more: json.loads(host._call_tool({'name': 'probe', 'arguments': args, **more}, running)['content'][0]['text'])";
        names.set_item("call", py.eval(call, Some(&names), None)?)?;
        let hook = c"lambda **kwargs: host._run_hook({'name': 'pre_tool_call', 'kwargs': kwargs})['results']";
        names.set_item("hook", py.eval(hook, Some(&names), None)?)?;
        check_in(&names, cases)
    })
}

/// Run a script, then cases that use its names.
fn check_script(script: &str, cases: &[(&CStr, &str)]) -> PyResult<()> {
    Python::initialize();
    Python::attach(|py| {
        let names = names(py)?;
        let script = CString::new(script.replace("PACKAGE", super::spec::PACKAGE))?;
        py.run(&script, Some(&names), None)?;
        check_in(&names, cases)
    })
}

#[test]
fn a_plugin_declares_tools_with_checked_options() -> PyResult<()> {
    check_script(
        r#"
from PACKAGE import Plugin
def declare(**options):
    plugin = Plugin()
    def probe(ctx): pass
    plugin.tool(**options)(probe)
    tool, = plugin.tools
    return [tool.toolset, tool.summary, tool.emoji, tool.requires_env, tool.available]
def twice():
    plugin = Plugin()
    def probe(ctx): pass
    assert plugin.tool(probe) is probe
    plugin.tool(probe)
"#,
        &[
            (c"declare()", "ok [None, '', '', (), None]"),
            (
                c"declare(toolset='t', summary=' one line ', emoji='e', requires_env=('A', 'B'))",
                "ok ['t', 'one line', 'e', ('A', 'B'), None]",
            ),
            (c"declare(available=lambda: 7)[4](None)", "ok 7"),
            (c"declare(toolset=None)[0]", "ok None"),
            (c"declare(summary='')[1]", "ok ''"),
            (
                c"declare(toolset=' ')",
                "ValueError: toolset must be a nonempty name",
            ),
            (
                c"declare(toolset=5)",
                "ValueError: toolset must be a nonempty name",
            ),
            (
                c"declare(summary='a\\nb')",
                "ValueError: summary must be a single line of text",
            ),
            (
                c"declare(summary=' ')",
                "ValueError: summary must be a single line of text",
            ),
            (
                c"declare(summary=None)",
                "ValueError: summary must be a single line of text",
            ),
            (c"declare(emoji=None)", "TypeError: emoji must be a string"),
            (
                c"declare(requires_env=['A'])",
                "TypeError: requires_env must be a tuple of environment names",
            ),
            (
                c"declare(requires_env=('A', ' '))",
                "TypeError: requires_env must be a tuple of environment names",
            ),
            (
                c"declare(requires_env=(1,))",
                "TypeError: requires_env must be a tuple of environment names",
            ),
            (c"declare(unknown=1)", "TypeError: "),
            (c"twice()", "ValueError: Duplicate tool: probe"),
        ],
    )
}

#[test]
fn a_plugin_checks_the_signature_of_its_guard() -> PyResult<()> {
    check_script(
        r#"
from PACKAGE import Plugin, HookContext
from PACKAGE.hooks import tool
from PACKAGE.snapshots import ToolProposed
def subscribe(fn, event=tool.before_call, **options):
    plugin = Plugin()
    assert plugin.on(event, **options)(fn) is fn
    item, = plugin.subscriptions
    return item.hook is event and item.callback is fn and item.hold_stream is False
def plain(ctx, event): pass
def typed(ctx: HookContext, event: ToolProposed): pass
def positional(ctx, event, /): pass
def wrong_context(ctx: int, event): pass
def wrong_event(ctx, event: int): pass
def keyword(ctx, *, event): pass
def one(ctx): pass
def three(ctx, event, more): pass
"#,
        &[
            (c"subscribe(plain)", "ok True"),
            (c"subscribe(typed)", "ok True"),
            (c"subscribe(positional)", "ok True"),
            (c"subscribe(plain, hold_stream=False)", "ok True"),
            (
                c"subscribe(plain, hold_stream=True)",
                "ValueError: Only model.output can hold the stream",
            ),
            (
                c"subscribe(plain, 'pre_tool_call')",
                "TypeError: Select a hook from a domain, such as model.output",
            ),
            (
                c"subscribe(wrong_context)",
                "TypeError: wrong_context: expected (ctx: HookContext, event: ToolProposed)",
            ),
            (
                c"subscribe(wrong_event)",
                "TypeError: wrong_event: expected",
            ),
            (c"subscribe(keyword)", "TypeError: keyword: expected"),
            (c"subscribe(one)", "TypeError: one: expected"),
            (c"subscribe(three)", "TypeError: three: expected"),
        ],
    )
}

#[test]
fn a_plugin_has_one_setup_function() -> PyResult<()> {
    check_script(
        r#"
from PACKAGE import Plugin, SetupContext
def setup(*functions):
    plugin = Plugin()
    assert plugin.initializer is None
    for fn in functions:
        assert plugin.setup(fn) is fn
    return plugin.initializer is functions[0]
def plain(ctx): pass
def typed(ctx: SetupContext): pass
def wrong(ctx: int): pass
def none(): pass
def keyword(*, ctx): pass
"#,
        &[
            (c"setup(plain)", "ok True"),
            (c"setup(typed)", "ok True"),
            (
                c"setup(plain, typed)",
                "ValueError: Only one setup function is allowed per plugin",
            ),
            (
                c"setup(wrong)",
                "TypeError: wrong: setup expects (ctx: SetupContext)",
            ),
            (
                c"setup(none)",
                "TypeError: none: setup expects (ctx: SetupContext)",
            ),
            (
                c"setup(keyword)",
                "TypeError: keyword: setup expects one positional context",
            ),
        ],
    )
}

#[test]
fn a_declaration_that_is_not_offered_refuses_by_name() -> PyResult<()> {
    check_script(
        "from PACKAGE import Plugin\nplugin = Plugin()",
        &[
            (c"plugin.command('x')", "RuntimeError: SDK part Plugin.command is not offered by Mercury"),
            (c"plugin.memory", "RuntimeError: SDK part Plugin.memory is not offered by Mercury"),
            (c"plugin.unknown", "AttributeError: 'Plugin' object has no attribute 'unknown'"),
            (c"Plugin.__module__ == plugin.__class__.__module__ and Plugin.__module__.endswith('.plugin')", "ok True"),
        ],
    )
}

#[test]
fn a_plugin_owns_its_own_callbacks_only() -> PyResult<()> {
    check_script(
        r#"
from PACKAGE import Plugin
from PACKAGE.hooks import tool
plugin = Plugin()
@plugin.setup
def ready(ctx): pass
def ready_to_run(): pass
@plugin.tool(available=ready_to_run)
def probe(ctx): pass
@plugin.on(tool.before_call)
def guard(ctx, event): pass
def register(ctx): pass
"#,
        &[
            (
                c"[plugin.owns(f) for f in (ready, ready_to_run, probe, guard)]",
                "ok [True, True, True, True]",
            ),
            (c"plugin.owns(plugin.tools[0].available)", "ok True"),
            (c"plugin.owns(register)", "ok False"),
            (c"Plugin().owns(register)", "ok False"),
        ],
    )
}

#[test]
fn a_tool_runs_with_the_identity_of_its_call() -> PyResult<()> {
    check_host(
        "tool_runs",
        PLUGIN,
        &[
            (c"call({'value': 'é'})", "ok {'value': 'é'}"),
            (
                c"host._call_tool({'name': 'probe', 'arguments': {'value': 'é'}})['content'][0]['text']",
                "ok '{\"value\": \"é\"}'",
            ),
            (
                c"host._call_tool({'name': 'probe', 'arguments': {'what': 'text', 'value': 'as is'}})['content'][0]['text']",
                "ok 'as is'",
            ),
            (c"call({'what': 'context'})", "ok ['', None, False]"),
            (
                c"call({'what': 'context'}, task_id='t', context={'session_id': 's'})",
                "ok ['s', 't', False]",
            ),
            (c"call({'what': 'context'}, context={})", "ok ['', None, False]"),
            (c"call({'what': 'context'}, types.SimpleNamespace(_cancelled=True))", "ok ['', None, True]"),
            (c"call({'what': 'context'}, types.SimpleNamespace(_cancelled=False))", "ok ['', None, False]"),
            // The next call does not see the identity of the one before.
            (c"call({'what': 'context'})", "ok ['', None, False]"),
            (c"call({'value': float('nan')})", "ok {'error': 'Out of range float values are not JSON compliant"),
            (c"[tool['name'] for tool in host._list_tools()['tools']]", "ok ['probe']"),
            (c"host._list_tools()['tools'][0]['description']", "ok 'from the schema'"),
        ],
    )
}

#[test]
fn a_tool_reports_refusals_and_expected_errors() -> PyResult<()> {
    check_host(
        "tool_refuses",
        PLUGIN,
        &[
            (
                c"call({'bad': 'value: wrong.'})",
                "ok {'error': 'value: wrong. The tool was NOT invoked.', 'error_type': 'invalid_arguments'}",
            ),
            (c"[entry for entry in log if entry[0] == 'ran']", "ok []"),
            (c"call({'crash': 1})", "ok {'error': 'the parser crashed'}"),
            (c"call({'what': 'error', 'value': 'no'})", "ok {'error': 'no', 'kind': 'expected'}"),
            (c"call({'what': 'error', 'value': 'x' * 2048})['error'] == 'x' * 2048", "ok True"),
            (
                c"call({'what': 'error', 'value': 'x' * 2049})['error'] == 'x' * 2048 + '\\u2026 [truncated]'",
                "ok True",
            ),
            (
                c"call({'what': 'service'})",
                "ok {'error': 'SDK part Services.settings.get is not offered by Mercury'}",
            ),
            (
                c"call({'what': 'session'})",
                "ok {'error': 'SDK part SessionService.cwd is not offered by Mercury'}",
            ),
        ],
    )
}

#[test]
fn a_guard_decides_and_a_failed_guard_is_an_error() -> PyResult<()> {
    check_host(
        "guard_decides",
        PLUGIN,
        &[
            (c"hook(tool_name='other', args={})", "ok []"),
            (c"log[-1]", "ok ('guard', 'guard_decides', 'other')"),
            (
                c"hook(tool_name='probe', args={'guard': 'block'}, session_id='', platform='x')",
                "ok [{'action': 'block', 'message': 'not now'}]",
            ),
            (
                c"hook(tool_name='probe', args={'guard': 'approve'})",
                "ok [{'action': 'approve', 'message': 'please check'}]",
            ),
            (
                c"hook(tool_name='probe', args={'guard': 'raise'})",
                "RuntimeError: the guard failed",
            ),
            (
                c"hook(tool_name='probe', args={'guard': 'service'})",
                "RuntimeError: SDK part Services.http.get is not offered by Mercury",
            ),
            (
                c"hook(args={})",
                "TypeError: ToolProposed: missing tool_name",
            ),
            (c"hook()", "TypeError: ToolProposed: missing tool_name"),
        ],
    )
}

#[test]
fn setup_runs_first_and_cleanup_runs_once() -> PyResult<()> {
    check_host(
        "setup_cleanup",
        PLUGIN,
        &[
            (c"log", "ok [('setup', 'setup_cleanup')]"),
            (c"host.close()", "ok None"),
            (c"host.close()", "ok None"),
            (c"log", "ok [('setup', 'setup_cleanup'), ('cleanup',)]"),
            (c"call({})", "RuntimeError: Plugin activation has ended"),
        ],
    )
}

#[test]
fn a_failed_setup_withdraws_the_plugin() -> PyResult<()> {
    let source = "import PACKAGE as sdk\nplugin = sdk.Plugin()\n@plugin.tool\ndef probe(ctx): pass\n@plugin.setup\ndef ready(ctx): ctx.spawn(None)\n";
    check_host(
        "failed_setup",
        source,
        &[
            (
                c"host._failure",
                "ok 'Plugin activation failed: RuntimeError'",
            ),
            (c"host._tools", "ok {}"),
        ],
    )
}

/// Registration values that the dispatcher keeps for itself, from a host that records them.
#[test]
fn a_tool_is_registered_with_its_own_toolset_and_check() -> PyResult<()> {
    let source = r#"
import PACKAGE as sdk
answer = [True]
plugin = sdk.Plugin()
@plugin.tool(summary="short", emoji="e", requires_env=("NOT_SET_ANYWHERE",))
def plain(ctx): pass
@plugin.tool(toolset="shared", available=lambda: answer[0])
def checked(ctx): pass
class Host:
    plugin_id = "own"
    _compat = _call_tool = None
    def __init__(self): self.calls = {}
    def on_unload(self, callback): raise AssertionError("no cleanup was declared")
    def register_tool(self, name, toolset, schema, handler, **options): self.calls[name] = (toolset, schema, options)
log = (Host, answer)
"#;
    check_host(
        "registers",
        source,
        &[
            (
                c"(lambda h: (host._register(h), h)[1])(log[0]()).calls['plain'][::2]",
                "ok ('own', {'description': 'short', 'emoji': 'e'})",
            ),
            (
                c"(lambda h: (host._register(h), h)[1])(log[0]()).calls['checked'][0]",
                "ok 'shared'",
            ),
            (
                c"sorted(tool['name'] for tool in host._list_tools()['tools'])",
                "ok ['checked', 'plain']",
            ),
            // Only the answer `True` lists a tool.
            (c"log[1].__setitem__(0, 1)", "ok None"),
            (
                c"sorted(tool['name'] for tool in host._list_tools()['tools'])",
                "ok ['plain']",
            ),
        ],
    )
}

/// The loader keeps each module that is not an SDK plugin.
#[test]
fn a_register_function_of_the_author_wins() -> PyResult<()> {
    let sdk = "import PACKAGE as sdk\nplugin = sdk.Plugin()\n";
    let legacy = "def register(ctx): ctx.register_command('legacy', len)\n";
    let commands: &CStr = c"list(host._commands)";
    let found = |name: &str, source: String, expected: &str| {
        check_host(name, &source, &[(commands, expected)])
    };
    found("legacy_only", legacy.to_owned(), "ok ['legacy']")?;
    found("legacy_wins", format!("{sdk}{legacy}"), "ok ['legacy']")?;
    found(
        "other_plugin",
        format!("plugin = 5\n{legacy}"),
        "ok ['legacy']",
    )?;
    found("not_callable", format!("{sdk}register = 5\n"), "ok []")?;
    let owned = format!("{sdk}@plugin.setup\ndef register(ctx): ctx.services\nlog = []\n");
    check_host("owned", &owned, &[(c"host._failure", "ok None")])
}

fn projected(cases: &[(&CStr, &str)]) -> PyResult<()> {
    Python::initialize();
    Python::attach(|py| {
        let names = names(py)?;
        for (payload, expected) in cases {
            let payload = py
                .eval(payload, Some(&names), None)?
                .cast_into::<PyDict>()?;
            let class = py.eval(c"snapshots.ToolProposed", Some(&names), None)?;
            let found = match guard::project(&class, &payload) {
                Ok(event) => {
                    names.set_item("event", event)?;
                    let facts = c"(event.tool_name, event.session_id, event.turn_id, sorted(event.present), sorted(event.empty_ids))";
                    py.eval(facts, Some(&names), None)?.repr()?.to_string()
                }
                Err(error) => error.to_string(),
            };
            assert_eq!(&found, expected, "{payload}");
        }
        Ok(())
    })
}

#[test]
fn a_payload_becomes_an_event_with_its_present_fields() -> PyResult<()> {
    projected(&[
        (
            c"{'tool_name': 't', 'args': {}, 'session_id': 's', 'platform': object()}",
            "('t', 's', None, ['args', 'session_id', 'tool_name'], [])",
        ),
        (
            c"{'tool_name': 't', 'args': {}, 'session_id': '', 'turn_id': None}",
            "('t', None, None, ['args', 'session_id', 'tool_name', 'turn_id'], ['session_id'])",
        ),
        (
            c"{'tool_name': '', 'args': {}, 'middleware_trace': None}",
            "('', None, None, ['args', 'middleware_trace', 'tool_name'], [])",
        ),
        (
            c"{'tool_name': 't'}",
            "TypeError: ToolProposed: missing args",
        ),
        (
            c"{'tool_name': 't', 'args': {}, 'session_id': 5}",
            "TypeError: ToolProposed: invalid session_id",
        ),
        (
            c"{'tool_name': 't', 'args': {}, 'middleware_trace': []}",
            "RuntimeError: SDK part ToolProposed.middleware_trace is not offered by Mercury",
        ),
        (
            c"{'tool_name': 't', 'args': {}, 'present': [1], 'empty_ids': 5}",
            "('t', None, None, ['args', 'tool_name'], [])",
        ),
    ])
}

#[test]
fn an_answer_becomes_a_decision_or_an_error() -> PyResult<()> {
    Python::initialize();
    Python::attach(|py| {
        let names = names(py)?;
        let hook = py.eval(c"hooks.tool.before_call", Some(&names), None)?;
        for (answer, expected) in [
            (c"None", "None"),
            (
                c"actions.ToolBlock('m')",
                "{'action': 'block', 'message': 'm'}",
            ),
            (c"actions.RequestApproval()", "{'action': 'approve'}"),
            (
                c"actions.RequestApproval('m', 'k')",
                "{'action': 'approve', 'message': 'm', 'rule_key': 'k'}",
            ),
            (
                c"actions.RequestApproval('')",
                "{'action': 'approve', 'message': ''}",
            ),
            (
                c"actions.ToolBlock('')",
                "InvalidResult: block requires a nonempty message",
            ),
            (
                c"actions.ToolBlock(None)",
                "InvalidResult: pre_tool_call: invalid field type",
            ),
            (
                c"actions.RequestApproval(5)",
                "InvalidResult: pre_tool_call: invalid field type",
            ),
            (
                c"{'action': 'block'}",
                "InvalidResult: pre_tool_call: wrong action",
            ),
            (c"True", "InvalidResult: pre_tool_call: wrong action"),
            (
                c"actions.ModifyArgs({})",
                "InvalidResult: pre_tool_call: wrong action",
            ),
        ] {
            let value = py.eval(answer, Some(&names), None)?;
            let found = match guard::lower(&hook, &value) {
                Ok(None) => "None".to_owned(),
                Ok(Some(decision)) => decision.repr()?.to_string(),
                Err(error) => format!("{}: {}", error.get_type(py).name()?, error.value(py).str()?),
            };
            assert_eq!(found, expected, "{answer:?}");
        }
        Ok(())
    })
}

#[test]
fn services_offer_the_data_folder_and_refuse_the_rest() -> PyResult<()> {
    Python::initialize();
    Python::attach(|py| {
        let names = names(py)?;
        for (name, storage) in [
            ("services_of", c"types.SimpleNamespace(plugin_id='p', _compat=types.SimpleNamespace(plugin_data_dir=lambda name: 'folder of ' + name))"),
            ("without_profile", c"types.SimpleNamespace(plugin_id='p', _compat=None)"),
        ] {
            let host = py.eval(storage, Some(&names), None)?;
            names.set_item(name, context::host_services(&host)?)?;
        }
        check_in(
            &names,
            &[
                (c"isinstance(services_of, services.Services)", "ok True"),
                (c"services_of.data_dir", "ok 'folder of p'"),
                (
                    c"without_profile.data_dir",
                    "RuntimeError: SDK part Services.data_dir without a profile is not offered by Mercury",
                ),
                (
                    c"services_of.llm.complete([])",
                    "RuntimeError: SDK part Services.llm.complete is not offered by Mercury",
                ),
                (
                    c"services_of.profile_home",
                    "RuntimeError: SDK part Services.profile_home is not offered by Mercury",
                ),
                (
                    c"services_of._home()",
                    "RuntimeError: SDK part Services.home is not offered by Mercury",
                ),
                (
                    c"services_of.state.get('k')",
                    "RuntimeError: state service is unavailable",
                ),
            ],
        )
    })
}

#[test]
fn a_context_without_its_parts_says_so() -> PyResult<()> {
    check_script(
        "from PACKAGE import ToolCall, HookContext, CommandContext",
        &[
            (
                c"ToolCall('s').services",
                "RuntimeError: No profile services bound to this invocation",
            ),
            (
                c"HookContext('p').session",
                "RuntimeError: No session bound to this invocation",
            ),
            (c"ToolCall('s', _services=5).services", "ok 5"),
            (c"ToolCall('s', _session=6).session", "ok 6"),
            (c"ToolCall('s').interrupted", "ok False"),
            (
                c"ToolCall('s', _interrupted=lambda: 'yes').interrupted",
                "ok 'yes'",
            ),
            (c"isinstance(ToolCall.interrupted, property)", "ok True"),
            (
                c"ToolCall.interrupted.fget.__qualname__",
                "ok 'ToolCall.interrupted'",
            ),
            (
                c"ToolCall('s', 't')",
                "ok ToolCall(session_id='s', task_id='t')",
            ),
        ],
    )
}

#[test]
fn a_memory_provider_has_the_upstream_shape() -> PyResult<()> {
    check_script(
        r#"
from PACKAGE.providers import MemoryProvider
from PACKAGE.memory import MemoryProvider as same
class Partial(MemoryProvider):
    name = "mine"
    def is_available(self): return True
class Full(Partial):
    def __init__(self): super().__init__(); self.started = None
    def initialize(self, session_id, **kwargs): self.started = super().initialize(session_id, **kwargs)
    def get_tool_schemas(self): return []
full = Full()
def shown(name): return str(inspect.signature(getattr(MemoryProvider, name)))
"#,
        &[
            (
                c"same is MemoryProvider and isinstance(full, MemoryProvider)",
                "ok True",
            ),
            (
                c"MemoryProvider()",
                "TypeError: Can't instantiate abstract class MemoryProvider without an implementation for abstract methods 'get_tool_schemas', 'initialize', 'is_available', 'name'",
            ),
            (
                c"Partial()",
                "TypeError: Can't instantiate abstract class Partial",
            ),
            (c"isinstance(MemoryProvider.name, property)", "ok True"),
            (c"MemoryProvider.__module__", "ok 'agent.memory_provider'"),
            (
                c"MemoryProvider.pre_compress_checkpoint_api_version",
                "ok 1",
            ),
            (c"full.initialize('s', platform='x')", "ok None"),
            (
                c"[full.prefetch('q'), full.unavailable_reason(), full.on_pre_compress([])]",
                "ok ['', '', '']",
            ),
            (
                c"[full.backup_paths(), full.identity_signature(), full.recall_status()]",
                "ok [[], {}, None]",
            ),
            (
                c"full.read_config_fields(hermes_home='h')",
                "ok {'values': {}, 'placeholders': {}}",
            ),
            (
                c"full.handle_tool_call('t', {})",
                "NotImplementedError: Provider mine does not handle tool t",
            ),
            (
                c"full.write_config_fields({}, 'h')",
                "NotImplementedError: memory provider mine declares storage=provider but cannot write it",
            ),
            (
                c"full.prefetch()",
                "TypeError: missing a required argument: 'query'",
            ),
            (
                c"shown('prefetch')",
                "ok \"(self, query, *, session_id='')\"",
            ),
            (c"shown('initialize')", "ok '(self, session_id, **kwargs)'"),
            (
                c"shown('on_memory_write')",
                "ok '(self, action, target, content, metadata=None)'",
            ),
            (
                c"shown('on_session_switch')",
                "ok \"(self, new_session_id, *, parent_session_id='', reset=False, rewound=False, **kwargs)\"",
            ),
            (
                c"shown('sync_turn')",
                "ok \"(self, user_content, assistant_content, *, session_id='', messages=None, turn_author=None)\"",
            ),
            (
                c"MemoryProvider.shutdown.__qualname__",
                "ok 'MemoryProvider.shutdown'",
            ),
        ],
    )
}

const WIRED: &str = "SDK_LAB_TEST_CHILD";

/// Without the variable the wiring does nothing. The second run is a child process with the
/// variable, because a test cannot set a variable of its own process.
#[test]
fn the_wiring_is_off_without_the_lab_variable() -> PyResult<()> {
    Python::initialize();
    let expect_wired = std::env::var_os(WIRED).is_some();
    Python::attach(|py| {
        let modules = py.import("sys")?.getattr("modules")?;
        let dispatcher = PyModule::new(py, "dispatcher")?;
        dispatcher.add("load", 5)?;
        lab::wire(py, &dispatcher)?;
        let wired = !dispatcher.getattr("load")?.is(5i32.into_pyobject(py)?);
        assert_eq!(wired, expect_wired);
        if expect_wired {
            assert!(modules.contains(super::spec::PACKAGE)?);
            // A script gets the SDK from its own entry point.
            modules.del_item(super::spec::PACKAGE)?;
            lab::install(py)?;
            assert!(modules.contains(super::spec::PACKAGE)?);
        }
        PyResult::Ok(())
    })?;
    if !expect_wired {
        let status = child("sdk::slice_tests::the_wiring_is_off_without_the_lab_variable");
        assert!(status.success());
    }
    Ok(())
}

fn child(test: &str) -> std::process::ExitStatus {
    let program: &Path = &std::env::current_exe().unwrap();
    std::process::Command::new(program)
        .args(["--exact", test])
        .env(WIRED, "1")
        .env("SDK_TOOLS_PATH", tools())
        .status()
        .unwrap()
}
