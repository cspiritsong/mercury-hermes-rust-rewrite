"""Criteria 1 to 3: the declarations of the slice, on the Hermes SDK and on Mercury's.

  with Hermes:   PYTHONPATH=$HERMES_SOURCE python3 surface.py > hermes.json
  with Mercury:  SDK_TOOLS_PATH=$HERMES_SOURCE/hermes_sdk/tools.py mercury-python-host run surface.py > mercury.json

It prints one JSON object. `same.py` compares two of them.
"""
from __future__ import annotations

import dataclasses as dc
import inspect
import json
import multiprocessing as mp
import pathlib
import shutil
import sys
import tempfile
import typing
from typing import Annotated, Literal, NewType, Optional, TypedDict

from pydantic import Field

from hermes_sdk import CommandContext, HookContext, Plugin, SetupContext, ToolCall, ToolError, ToolParams
from hermes_sdk.actions import RequestApproval, ToolBlock
from hermes_sdk.hooks import Hook, tool
from hermes_sdk.invocation import _Invocation
from hermes_sdk.plugin import Subscription
from hermes_sdk.projection import Event
from hermes_sdk.providers import MemoryProvider
from hermes_sdk.services import Services
from hermes_sdk.snapshots import Call, ToolProposed, TracedCall

FIXTURE = pathlib.Path(__file__).resolve().parent.parent / "fixtures/b2a-fixture"
UserId = NewType("UserId", str)


def attempt(function):
    try:
        return {"value": function()}
    except Exception as error:
        return {"error": type(error).__name__, "message": str(error)}


# ---- tool signatures (criterion 2)

@dc.dataclass
class Nested:
    name: str
    count: int = 1


class Row(TypedDict):
    name: str
    count: int


class Group(ToolParams):
    value: Annotated[int, Field(alias="v", ge=0)]


def empty(): return None
def integer(value: int): return value
def text(value: str): return value
def real(value: float): return value
def flag(value: bool): return value
def default(value: int = 2): return value
def optional(value: int | None = None): return value
def old_optional(value: Optional[str] = None): return value
def union(value: int | str): return value
def literal(value: Literal["a", "b"]): return value
def annotated(value: Annotated[int, Field(ge=0, description="nonnegative")]): return value
def array(value: list[int]): return value
def mapping(value: dict[str, int]): return value
def nested(value: Nested): return value
def typed(value: Row): return value
def grouped(value: Group): return value
def keyword(*, value: int): return value
def context(ctx: ToolCall, value: int): return [isinstance(ctx, ToolCall), isinstance(ctx.services, Services), value]
def tupled(value: tuple[int, str]): return value
def new_type(value: UserId): return value


def documented(value: int):
    """The first line.

    More text.
    """
    return value


SIGNATURES = [empty, integer, text, real, flag, default, optional, old_optional, union, literal, annotated, array,
              mapping, nested, typed, grouped, keyword, context, tupled, new_type, documented]


def missing(value): return value
def binary(value: bytes): return value
def variadic(*values: int): return values
def misplaced(value: int, ctx: ToolCall): return value
def hidden(_value: int): return _value
def bad_default(value: int = "x"): return value
def unknown(value: NotDefinedAnywhere): return value
def reserved(value: Annotated[int, Field(alias="ctx")]): return value
async def asynchronous(value: int): return value
def generator(value: int): yield value


REFUSED = [missing, binary, variadic, misplaced, hidden, bad_default, unknown, reserved, asynchronous, generator]
ARGUMENTS = {
    "empty": {}, "wrong": {"value": "bad", "extra": 1}, "context_name": {"ctx": 1}, "none": {"value": None},
    "whole_float": {"value": 2.0}, "float": {"value": 2.5}, "text": {"value": "a"}, "number": {"value": -1},
    "list": {"value": [1, "x"]}, "object": {"value": {"name": "n", "count": "x"}}, "key": {1: 2}, "nan": {"value": float("nan")},
}


def closures():
    @dc.dataclass
    class Local:
        number: int

    def closed(value: Local): return value
    def closed_group(value: Annotated[Local, Field(description="local")]): return value
    plugin = Plugin()
    plugin.tool(closed)
    plugin.tool(closed_group)
    return plugin.tools


def show(value):
    if dc.is_dataclass(value) and not isinstance(value, type):
        return {type(value).__name__: {field.name: show(getattr(value, field.name)) for field in dc.fields(value)}}
    if isinstance(value, (list, tuple)):
        return [type(value).__name__, [show(item) for item in value]]
    return value if value is None or isinstance(value, (bool, int, float, str, dict)) else type(value).__name__


def signatures():
    plugin = Plugin()
    for function in SIGNATURES:
        plugin.tool(function)
    items = (*plugin.tools, *closures())
    parsed = {}
    for item in items:
        for label, arguments in ARGUMENTS.items():
            parsed[f"{item.name}:{label}"] = attempt(
                lambda: {key: show(value) for key, value in dict(item.parse(dict(arguments))).items()})
        parsed[f"{item.name}:not_an_object"] = attempt(lambda: item.parse([1]))
    services = Services(**{field.name: None for field in dc.fields(Services)})
    called = next(item for item in items if item.name == "context")
    return {
        "count": len(items),
        "definitions": {item.name: item.schema for item in items},
        "parsed": parsed,
        "refused": {function.__name__: attempt(lambda: Plugin().tool(function)) for function in REFUSED},
        "call_with_context": called.run(ToolCall("chat", _services=services), called.parse({"value": 7})),
    }


# ---- records, patterns and base classes (criterion 3)

RECORDS = [_Invocation, ToolCall, HookContext, CommandContext, ToolBlock, RequestApproval, ToolError, Event, Call,
           TracedCall, ToolProposed, Hook, Subscription, SetupContext, Services]


def reflection(cls):
    def plain(value):
        return "MISSING" if value is dc.MISSING else getattr(value, "__name__", repr(value))
    return {
        "fields": [[f.name, str(f.type), plain(f.default), plain(f.default_factory), f.kw_only, f.repr, f.compare]
                   for f in dc.fields(cls)],
        "match_args": list(cls.__match_args__), "module": cls.__module__, "qualname": cls.__qualname__,
        "mro": [base.__qualname__ for base in cls.__mro__], "signature": str(inspect.signature(cls)),
        "slots": list(cls.__slots__), "frozen": cls.__dataclass_params__.frozen,
    }


def matched(value):
    match value:
        case ToolBlock(message) if message == "positional":
            return ["ToolBlock positional", message]
        case ToolBlock(message=message):
            return ["ToolBlock keyword", message]
        case RequestApproval(message, rule):
            return ["RequestApproval", message, rule]
        case ToolCall(session, task):
            return ["ToolCall", session, task]
        case ToolProposed(tool_name=name, args={"path": path}):
            return ["ToolProposed", name, path]
        case Event():
            return ["Event", type(value).__name__]
    return ["no match"]


def records():
    source = {"inner": [1]}
    event = ToolProposed(tool_name="t", args=source)
    source["inner"].append(2)
    block = ToolBlock("stop")
    return {
        "reflection": {cls.__name__: reflection(cls) for cls in RECORDS},
        "patterns": [matched(value) for value in (
            ToolBlock("positional"), block, dc.replace(block, message="changed"), RequestApproval("m", "k"),
            ToolCall("s", "t"), HookContext("p"), ToolProposed(tool_name="n", args={"path": "/x"}), event, 5)],
        "isinstance": [isinstance(event, cls) for cls in (Event, Call, TracedCall, ToolProposed, ToolCall)]
        + [isinstance(ToolCall("s"), _Invocation), issubclass(ToolProposed, Event), isinstance(tool.before_call, Hook)],
        "detached": event.args,
        "frozen": [attempt(lambda: setattr(block, "message", "x")), attempt(lambda: setattr(event, "args", {})),
                   attempt(lambda: setattr(block, "other", 1))],
        "equality": [block == ToolBlock("stop"), hash(block) == hash(ToolBlock("stop")), repr(block), repr(ToolCall("s"))],
        "wrong_values": [attempt(lambda: ToolProposed(tool_name=1, args={})), attempt(lambda: ToolProposed(args={})),
                         attempt(lambda: ToolProposed(tool_name="t", args={"a": object()})), attempt(lambda: ToolBlock())],
        "unbound_context": [attempt(lambda: ToolCall("s").services), attempt(lambda: HookContext("p").session),
                            ToolCall("s").interrupted, ToolCall("s", _interrupted=lambda: True).interrupted],
        "properties": [isinstance(inspect.getattr_static(cls, name), property) for cls, name in (
            (ToolCall, "interrupted"), (ToolCall, "services"), (HookContext, "session"), (Services, "data_dir"))],
        "before_call": [tool.before_call.name, tool.before_call.event.__name__,
                        [action.__name__ for action in tool.before_call.actions], tool.before_call.phase],
    }


class Partial(MemoryProvider):
    def is_available(self): return True


class Provider(Partial):
    name = "mine"

    def __init__(self):
        super().__init__()
        self.started = []

    def initialize(self, session_id, **kwargs):
        self.started.append([session_id, sorted(kwargs), super().initialize(session_id, **kwargs)])

    def get_tool_schemas(self): return []


def bare(function):
    """The parameters without annotations. The Rust class has no annotations."""
    found = inspect.signature(function).parameters.values()
    return [[item.name, item.kind.name, "none" if item.default is item.empty else repr(item.default)] for item in found]


def memory_provider():
    provider = Provider()
    provider.initialize("s", platform="p")
    members = {name: value for name, value in vars(MemoryProvider).items()
               if not name.startswith("_") and (callable(value) or isinstance(value, property))}
    calls = {
        "prefetch": ("q",), "queue_prefetch": ("q",), "sync_turn": ("u", "a"), "handle_tool_call": ("t", {}),
        "on_turn_start": (1, "m"), "on_session_end": ([],), "on_session_switch": ("n",), "on_pre_compress": ([],),
        "on_delegation": ("t", "r"), "save_config": ({}, "h"), "on_memory_write": ("add", "user", "c"),
        "on_profile_created": ("p", "h"), "on_profile_renamed": ("a", "b", "h"), "read_config_fields": ("h",),
        "write_config_fields": ({}, "h"), "bind_store": (None,),
    }
    return {
        "module": MemoryProvider.__module__, "qualname": MemoryProvider.__qualname__,
        "mro": [base.__qualname__ for base in MemoryProvider.__mro__],
        "abstract": sorted(MemoryProvider.__abstractmethods__),
        "members": {name: "property" if isinstance(value, property) else bare(value) for name, value in sorted(members.items())},
        "started": provider.started, "isinstance": isinstance(provider, MemoryProvider),
        "refused": [attempt(MemoryProvider), attempt(Partial)],
        "defaults": {name: attempt(lambda: getattr(provider, name)(*calls.get(name, ())))
                     for name in sorted(members) if name != "name"},
    }


# ---- the declaration errors of `Plugin`

def declared(**options):
    plugin = Plugin()

    def probe(ctx: ToolCall): return None
    plugin.tool(**options)(probe)
    item, = plugin.tools
    return [item.name, item.toolset, item.summary, item.emoji, list(item.requires_env), item.available is not None]


def twice():
    plugin = Plugin()
    plugin.tool(empty)
    plugin.tool(empty)


def subscribed(function, event=tool.before_call, **options):
    plugin = Plugin()
    returned = plugin.on(event, **options)(function)
    item, = plugin.subscriptions
    return [returned is function, item.hook is event, item.callback is function, item.hold_stream]


def set_up(*functions):
    plugin = Plugin()
    for function in functions:
        plugin.setup(function)
    return plugin.initializer is functions[0]


def plain(ctx, event): pass
def typed_guard(ctx: HookContext, event: ToolProposed) -> ToolBlock | None: pass
def positional(ctx, event, /): pass
def wrong_context(ctx: int, event): pass
def wrong_event(ctx, event: Event): pass
def keyword_event(ctx, *, event): pass
def one(ctx): pass
def three(ctx, event, more): pass
def typed_setup(ctx: SetupContext): pass
def wrong_setup(ctx: int): pass
def keyword_setup(*, ctx): pass
def two_arguments(a, b): return True
async def asynchronous_guard(ctx, event): pass


def plugin_errors():
    options = [
        {}, {"toolset": "t", "summary": " one line ", "emoji": "e", "requires_env": ("A",)}, {"toolset": None},
        {"toolset": ""}, {"toolset": " "}, {"toolset": 5}, {"summary": ""}, {"summary": " "}, {"summary": "a\nb"},
        {"summary": None}, {"emoji": None}, {"emoji": 1}, {"requires_env": ["A"]}, {"requires_env": ("A", " ")},
        {"requires_env": (1,)}, {"requires_env": ()}, {"available": empty}, {"available": asynchronous},
        {"available": two_arguments}, {"available": None},
    ]
    return {
        "options": [[repr({key: getattr(value, "__name__", value) for key, value in item.items()}),
                     attempt(lambda: declared(**item))] for item in options],
        "twice": attempt(twice),
        "guards": {function.__name__: attempt(lambda: subscribed(function)) for function in (
            plain, typed_guard, positional, wrong_context, wrong_event, keyword_event, one, three, asynchronous_guard)},
        "held": [attempt(lambda: subscribed(plain, hold_stream=value)) for value in (False, True, 1, 0, None)],
        "not_a_hook": attempt(lambda: subscribed(plain, "pre_tool_call")),
        "setup": [attempt(lambda: set_up(*functions)) for functions in (
            (one,), (typed_setup,), (one, typed_setup), (wrong_setup,), (keyword_setup,), (empty,), (plain,))],
        "not_a_function": [attempt(lambda: Plugin().tool(5)), attempt(lambda: Plugin().setup(len)),
                           attempt(lambda: subscribed(len))],
        "class": [Plugin.__module__, Plugin.__qualname__],
    }


def spawned():
    """Import the unchanged fixture here and in a `spawn` worker."""
    folder = pathlib.Path(tempfile.mkdtemp())
    shutil.copytree(FIXTURE, folder / "fixture_package")
    sys.path.insert(0, str(folder))
    import fixture_package
    with mp.get_context("spawn").Pool(1) as pool:
        answer = pool.apply(fixture_package.worker_probe)
    shutil.rmtree(folder)
    return answer


def main():
    print(json.dumps({
        "signatures": signatures(), "records": records(), "memory_provider": memory_provider(),
        "plugin": plugin_errors(), "spawn_import": spawned(), "typing": typing.get_type_hints(ToolCall).keys().__len__(),
    }, sort_keys=True, indent=1))


if __name__ == "__main__":
    main()
