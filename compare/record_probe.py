"""45 record observations: metadata, mutation, copies, wrong types, limits. Run it on both sides."""
from __future__ import annotations
import argparse
from collections import UserDict
from collections.abc import Mapping
import dataclasses as dc
import importlib
import inspect
import json
import math
import os
from pathlib import Path
from types import MappingProxyType
import typing

class Text(str): pass
class Sneaky(str):
    def __str__(self): return "forged"
class Integer(int): pass
class Real(float): pass
class Array(list): pass
class Tupled(tuple): pass
class Payload(typing.TypedDict):
    name: str

class Duplicate(Mapping):
    def __iter__(self): return iter(("k", "k"))
    def __len__(self): return 2
    def __getitem__(self, key): return 1
    def items(self): return [("k", 1), (Text("k"), 2)]


def show(value, depth=0):
    kind = type(value).__module__ + "." + type(value).__qualname__
    if depth > 80: return {"type": kind, "representation_truncated": True}
    if value is None or type(value) in (bool, int, str): return {"type": kind, "value": value}
    if isinstance(value, str): return {"type": kind, "value": str.__str__(value)}
    if isinstance(value, (int, float)):
        return {"type": kind, "value": repr(value)}
    if isinstance(value, Mapping): return {"type": kind, "items": [[show(k, depth + 1), show(v, depth + 1)] for k, v in value.items()]}
    if isinstance(value, (list, tuple)): return {"type": kind, "items": [show(v, depth + 1) for v in value]}
    if isinstance(value, (set, frozenset)): return {"type": kind, "items": sorted([show(v, depth + 1) for v in value], key=lambda v: json.dumps(v, sort_keys=True))}
    return {"type": kind}


def annotation(value): return str(value)


def metadata(cls):
    def default(value):
        if value is dc.MISSING: return "MISSING"
        if callable(value): return [getattr(value, "__module__", ""), getattr(value, "__qualname__", type(value).__name__)]
        return show(value)
    fields = [{"name": f.name, "type": annotation(f.type), "default": default(f.default), "factory": default(f.default_factory), "kw_only": f.kw_only, "repr": f.repr, "init": f.init, "compare": f.compare, "hash": f.hash} for f in dc.fields(cls)]
    return {"fields": fields, "module": cls.__module__, "qualname": cls.__qualname__, "bases": [b.__name__ for b in cls.__bases__], "match_args": cls.__match_args__, "slots": cls.__slots__, "frozen": cls.__dataclass_params__.frozen, "signature": str(inspect.signature(cls)), "hints": {k: annotation(v) for k, v in typing.get_type_hints(cls, include_extras=True).items()}}


def chain(n):
    value = 0
    for _ in range(n): value = [value]
    return value


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--case", default=os.environ.get("A2_RECORD_CASE"))
    args = parser.parse_args()
    from hermes_sdk.snapshots import Call, TracedCall, ToolProposed
    from hermes_sdk.projection import Event
    from hermes_sdk.invocation import _Invocation, ToolCall, HookContext
    from hermes_sdk.actions import ToolBlock, RequestApproval
    from hermes_sdk.hooks import Hook
    from hermes_sdk.plugin import Subscription
    from hermes_sdk.tools import Tool, ToolError
    classes = [_Invocation, ToolCall, HookContext, ToolBlock, RequestApproval, Event, Call, TracedCall, ToolProposed, Hook, Subscription, Tool, ToolError]
    def proposed(**overrides): return ToolProposed(**{"tool_name": "x", "args": {}, **overrides})
    def aliasing():
        source = {"inner": [{"k": [1]}]}
        event = proposed(args=source)
        source["inner"][0]["k"].append(2)
        return event
    def replaced():
        source = {"k": [1]}
        event = dc.replace(proposed(), args=source)
        source["k"].append(2)
        return event
    def cycle():
        source = {}; source["cycle"] = source
        return proposed(args=source)
    @dc.dataclass(frozen=True, slots=True, kw_only=True)
    class Extended(Event):
        payload: Payload
        choice: typing.Literal["a", "b"]
        values: list[int]
        option: int | str | None = None
    def extended(**kwargs):
        return Extended(**{"payload": {"name": "x"}, "choice": "a", "values": [1], **kwargs})
    overhead = len(dc.fields(ToolProposed)) - 2 + 1
    cases = {
        "subclass_normal": extended,
        "typed_dict_missing": lambda: extended(payload={}),
        "typed_dict_extra": lambda: extended(payload={"name": "x", "extra": 1}),
        "typed_dict_value_not_validated_upstream": lambda: extended(payload={"name": 1}),
        "literal_wrong": lambda: extended(choice="c"),
        "list_element_wrong": lambda: extended(values=[True]),
        "union_wrong": lambda: extended(option=1.5),
        "metadata": lambda: {c.__name__: metadata(c) for c in classes},
        "normal": lambda: proposed(args={"yes": True, "none": None, "int": 10**80, "float": 1.5, "zero": -0.0, "text": "a\ud800"}),
        "aliasing": aliasing, "replace_detaches": replaced,
        "wrong_name": lambda: proposed(tool_name=1), "wrong_name_none": lambda: proposed(tool_name=None),
        "wrong_args_list": lambda: proposed(args=[1]), "wrong_args_none": lambda: proposed(args=None),
        "wrong_task_id": lambda: proposed(task_id=1), "id_text": lambda: proposed(task_id=Text("t")),
        "wrong_trace": lambda: proposed(middleware_trace={}), "wrong_trace_item": lambda: proposed(middleware_trace=[1]),
        "trace_copy": lambda: proposed(middleware_trace=[{"k": (1, 2)}]),
        "object": lambda: proposed(args={"k": object()}), "bytes": lambda: proposed(args={"k": b"x"}),
        "set": lambda: proposed(args={"k": {1}}), "integer_subclass": lambda: proposed(args={"k": Integer(2)}),
        "float_subclass": lambda: proposed(args={"k": Real(2.0)}),
        "nan": lambda: proposed(args={"k": float("nan")}), "infinity": lambda: proposed(args={"k": float("inf")}),
        "negative_infinity": lambda: proposed(args={"k": -float("inf")}),
        "tuple": lambda: proposed(args={"k": (1, (2,))}),
        "list_subclass": lambda: proposed(args={"k": Array([1])}), "tuple_subclass": lambda: proposed(args={"k": Tupled((1,))}),
        "string_subclass": lambda: proposed(tool_name=Sneaky("x"), args={Text("k"): Sneaky("value")}),
        "mapping": lambda: proposed(args=UserDict({"k": MappingProxyType({"nested": [1]})})),
        "key_type": lambda: proposed(args={1: "x"}), "duplicate_keys": lambda: proposed(args=Duplicate()),
        "presence": lambda: proposed(present=["args", "args"], empty_ids=["task_id"]),
        "presence_type": lambda: proposed(present=[1]), "presence_subclass": lambda: proposed(empty_ids=[Text("task_id")]),
        "depth_below": lambda: proposed(args={"k": chain(62)}), "depth_at": lambda: proposed(args={"k": chain(63)}),
        "depth_over": lambda: proposed(args={"k": chain(64)}), "depth_70": lambda: proposed(args={"k": chain(70)}),
        "cycle": cycle,
        "size_at": lambda: proposed(args={"k": [None] * (32768 - overhead)}),
        "size_over": lambda: proposed(args={"k": [None] * (32769 - overhead)}),
    }
    def outcome(name, function):
        try:
            value = function()
            if name == "metadata": return {"accepted": True, "metadata": value}
            if dc.is_dataclass(value):
                fields = {f.name: show(getattr(value, f.name)) for f in dc.fields(value)}
                if name.startswith("size_"): fields["args"] = {"element_count": len(value.args["k"]), "all_none": all(v is None for v in value.args["k"])}
                return {"accepted": True, "fields": fields}
            return {"accepted": True, "value": show(value)}
        except Exception as error:
            return {"accepted": False, "error": type(error).__name__, "message": str(error)}
    selected = {args.case: cases[args.case]} if args.case else cases
    result = {name: outcome(name, function) for name, function in selected.items()}
    print(json.dumps(result, sort_keys=True, ensure_ascii=True))


if __name__ == "__main__": main()
