//! Item C2: declarations of an SDK plugin (`include`, and the type of the argument of `setup`).
use super::{GUARD_OFF, HOOK, request, talk, worker};
use serde_json::json;

/// A tool in the root, and a group with a tool of each other kind.
const GROUPED: &str = "
from SDK import Plugin
from SDK.hooks import tool
plugin, group = Plugin(), Plugin()
@plugin.tool
def first(value: int):
    'First.'
@group.tool
def second(value: int):
    'Second.'
@group.tool
def third(value: int):
    'Third.'
@group.cli_command('kit')
def info(ctx, args): pass
def make(): pass
group.memory(make)
def declared(plugin):
    return [[tool.name for tool in plugin.tools], len(plugin.subscriptions),
            [function.__name__ for function in plugin._commands + plugin._memory]]
def error_of(group):
    try:
        plugin.include(group)
    except ValueError as error:
        return str(error)
";

#[test]
fn include_copies_the_parts_of_a_group_in_order() {
    let code = "
@group.on(tool.before_call)
def guard(ctx, event): pass
plugin.include(group)
answer([declared(plugin), [a is b for a, b in zip(plugin.tools[1:], group.tools)],
        plugin.subscriptions == group.subscriptions, declared(group)])
";
    let seen = worker(&format!("{GROUPED}{code}"), &[]);
    let copied = json!([["first", "second", "third"], 1, ["info", "make"]]);
    let kept = json!([["second", "third"], 1, ["info", "make"]]);
    assert_eq!(seen, json!([copied, [true, true], true, kept]));
}

/// A function of a group is a part of the plugin, so the host does not call it as the entry of the module.
#[test]
fn an_included_function_with_the_name_register_is_no_entry() {
    let plugin = "
from SDK import Plugin
plugin, group = Plugin(), Plugin()
@group.cli_command('kit')
def register(ctx, args): pass
plugin.include(group)
";
    let describe = request(1, &HOOK.replace("hook", "describe"), json!({}));
    let described = talk(plugin, &[], true, &[describe]).remove(0);
    assert_eq!(
        described["result"]["unsupported"],
        json!(["sdk:cli_command"]),
        "{described}"
    );
}

#[test]
fn include_refuses_itself_and_a_group_with_setup() {
    let code = "
itself = error_of(plugin)
group.setup(lambda ctx: None)
answer([itself, error_of(group), declared(plugin)])
";
    let seen = worker(&format!("{GROUPED}{code}"), &[]);
    let refused = "Include a separate feature group without setup";
    assert_eq!(seen, json!([refused, refused, [["first"], 0, []]]));
}

/// Nothing of the group is copied, also not a part with another name.
#[test]
fn include_refuses_a_tool_name_that_exists() {
    let code = "
for name in ('third', 'second'):
    def function(value: int):
        'Again.'
    function.__name__ = name
    plugin.tool(function)
answer([error_of(group), declared(plugin)])
";
    let seen = worker(&format!("{GROUPED}{code}"), &[]);
    assert_eq!(
        seen,
        json!([
            "Duplicate tools: ['second', 'third']",
            [["first", "third", "second"], 0, []]
        ])
    );
}

/// Stays: the guard counts from its declaration, in each `Plugin` of the module.
#[test]
fn a_guard_in_an_included_group_keeps_the_plugin_off() {
    let marks = tempfile::tempdir().unwrap();
    let mark = marks.path().join("ran");
    let plugin = "
from SDK import Plugin
from SDK.hooks import tool
plugin, group = Plugin(), Plugin()
def ran(*_): open(MARK, 'w').close()
@group.on(tool.before_call)
def guard(ctx, event): ran()
@plugin.setup
def ready(ctx): ran()
@plugin.tool
def act(value: int):
    'Act.'
    ran()
plugin.include(group)
";
    let requests = [
        request(1, "tools/list", json!({})),
        request(
            2,
            "tools/call",
            json!({"name": "act", "arguments": {"value": 1}}),
        ),
    ];
    let plugin = plugin.replace("MARK", &format!("{:?}", mark.to_str().unwrap()));
    for reply in talk(&plugin, &[], true, &requests) {
        assert_eq!(reply["error"]["code"], GUARD_OFF, "{reply}");
    }
    assert!(!mark.exists());
}

#[test]
fn a_plugin_can_name_setup_context_as_the_type_of_setup() {
    for head in ["", "from __future__ import annotations\n"] {
        let plugin = format!(
            "{head}
from SDK import Plugin, SetupContext
plugin = Plugin()
@plugin.setup
def ready(ctx: SetupContext): pass
@plugin.tool
def act(value: int):
    'Act.'
"
        );
        let list = request(1, "tools/list", json!({}));
        let reply = talk(&plugin, &[], true, &[list]).remove(0);
        assert!(reply["result"]["tools"].is_array(), "{head}: {reply}");
    }
    let seen = worker(
        "
import SDK, SDK.plugin, SDK.services
from SDK import Plugin, SetupContext
plugin = Plugin()
def ready(ctx: SetupContext): pass
plugin.setup(ready)
answer([plugin.initializer is ready, SetupContext is SDK.services.SetupContext, SetupContext is SDK.plugin.SetupContext])
",
        &[],
    );
    assert_eq!(seen, json!([true, true, true]));
}
