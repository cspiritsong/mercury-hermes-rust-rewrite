"""Compare the generated record classes with the live upstream classes.

One script, run twice: with Nous (`PYTHONPATH=$HERMES_SOURCE python3 compare.py`) and with the built host
(`mercury-python-host run compare.py`). PROBE_MODE selects the step, PROBE_DIR holds the files.

  list       Nous only: every record-like class of every hermes_sdk module, found by import.
  plan       Nous only: construction cases with generated sample values, from the live annotations.
  meta       both: the declaration facts of each listed class.
  construct  both: the outcome of every planned case.
"""
import annotationlib
import dataclasses as dc
import enum
import importlib
import inspect
import json
import os
import pathlib
import pkgutil
import re
import types
import typing
from collections import UserDict
from collections.abc import Callable, Mapping

DIRECTORY = pathlib.Path(os.environ["PROBE_DIR"])
ADDRESS = re.compile(r"0x[0-9a-fA-F]+")


class SubText(str):
    pass


class SubNumber(int):
    pass


def sample_function(*args, **kwargs):
    return False


class Opaque:
    pass


def clean(text):
    return ADDRESS.sub("0x?", text)


def locate(module, qualname):
    found = importlib.import_module(module)
    for part in qualname.split("."):
        found = getattr(found, part)
    return found


def key(cls):
    return f"{cls.__module__}:{cls.__qualname__}"


# ---------------------------------------------------------------- list

def category(cls):
    if dc.is_dataclass(cls):
        return "dataclass"
    if typing.is_typeddict(cls):
        return "typeddict"
    if any(base.__name__ == "BaseModel" for base in cls.__mro__[1:]):
        return "pydantic-model"
    if issubclass(cls, enum.Enum):
        return "enum"
    return None


def discover():
    package = importlib.import_module("hermes_sdk")
    modules = [package]
    for entry in pkgutil.walk_packages(package.__path__, "hermes_sdk."):
        modules.append(importlib.import_module(entry.name))
    seen = {}

    def walk(namespace, depth):
        for value in list(vars(namespace).values()):
            if isinstance(value, type) and value.__module__.startswith("hermes_sdk"):
                if key(value) in seen:
                    continue
                kind = category(value)
                seen[key(value)] = {
                    "module": value.__module__,
                    "qualname": value.__qualname__,
                    "category": kind,
                    "own_post_init": "__post_init__" in value.__dict__,
                }
                if depth < 4:
                    walk(value, depth + 1)

    for module in modules:
        walk(module, 0)
    return {
        "modules": sorted(module.__name__ for module in modules),
        "record_like": {name: entry for name, entry in sorted(seen.items()) if entry["category"]},
        "other_classes": sorted(name for name, entry in seen.items() if not entry["category"]),
    }


# ---------------------------------------------------------------- meta

def show(value, depth=0):
    """A value as data: its exact type and content, without addresses."""
    kind = type(value)
    name = f"{kind.__module__}.{kind.__qualname__}"
    if depth > 70:
        return [name, "truncated"]
    if value is None or kind in (bool, int, str):
        return [name, value]
    if isinstance(value, enum.Enum):
        return [name, value.name]
    if isinstance(value, str):
        return [name, str.__str__(value)]
    if isinstance(value, (int, float)):
        return [name, repr(value)]
    if isinstance(value, (bytes, pathlib.PurePath)):
        return [name, str(value)]
    if isinstance(value, type):
        return ["class", value.__module__, value.__qualname__]
    if isinstance(value, Mapping):
        return [name, [[show(k, depth + 1), show(v, depth + 1)] for k, v in value.items()]]
    if isinstance(value, (list, tuple)):
        return [name, [show(item, depth + 1) for item in value]]
    if isinstance(value, (set, frozenset)):
        return [name, sorted((show(item, depth + 1) for item in value), key=json.dumps)]
    if callable(value) and hasattr(value, "__qualname__"):
        return ["callable", getattr(value, "__module__", None), value.__qualname__]
    if dc.is_dataclass(value):
        return [name, {field.name: show(getattr(value, field.name), depth + 1) for field in dc.fields(value)}]
    return [name]


def walk_type(annotation, depth=0):
    """The structure of an annotation object, so that two equal-looking texts cannot hide a change."""
    if depth > 8:
        return "deep"
    if isinstance(annotation, str):
        return ["forward", annotation]
    if isinstance(annotation, typing.ForwardRef):
        return ["forwardref", annotation.__forward_arg__]
    if isinstance(annotation, typing.NewType):
        return ["newtype", annotation.__module__, annotation.__name__, walk_type(annotation.__supertype__, depth + 1)]
    if isinstance(annotation, typing.TypeVar):
        return ["typevar", annotation.__module__, annotation.__name__, annotation.__covariant__,
                walk_type(annotation.__bound__, depth + 1) if annotation.__bound__ else None]
    if isinstance(annotation, list):
        return ["list", [walk_type(item, depth + 1) for item in annotation]]
    origin = typing.get_origin(annotation)
    if origin is typing.Literal:
        return ["literal", list(typing.get_args(annotation))]
    if origin is not None:
        return ["generic", walk_type(origin, depth + 1),
                [walk_type(item, depth + 1) for item in typing.get_args(annotation)]]
    if annotation is None or annotation is type(None):
        return "None"
    if annotation is Ellipsis:
        return "..."
    if isinstance(annotation, type):
        if typing.is_typeddict(annotation):
            return ["typeddict", annotation.__module__, annotation.__qualname__]
        return ["class", annotation.__module__, annotation.__qualname__,
                bool(annotation.__dict__.get("_is_protocol", False)), issubclass(annotation, enum.Enum)]
    return ["other", clean(repr(annotation))]


def attempt(function):
    try:
        return function()
    except Exception as error:
        return f"error: {type(error).__name__}: {clean(str(error))}"


def default(value):
    return "MISSING" if value is dc.MISSING else show(value)


def qualified(cls):
    return f"{cls.__module__}.{cls.__qualname__}"


def field_facts(field):
    return {
        "name": field.name,
        "type_text": clean(str(field.type)),
        "type_shape": walk_type(field.type),
        "default": default(field.default),
        "default_factory": default(field.default_factory),
        "init": field.init,
        "repr": field.repr,
        "compare": field.compare,
        "hash": field.hash,
        "kw_only": field.kw_only,
        "metadata": dict(field.metadata),
    }


def common_facts(cls):
    annotations = annotationlib.get_annotations(cls, format=annotationlib.Format.FORWARDREF)
    return {
        "module": cls.__module__,
        "qualname": cls.__qualname__,
        "name": cls.__name__,
        "bases": [qualified(base) for base in cls.__bases__],
        "mro": [qualified(base) for base in cls.__mro__],
        "doc": cls.__doc__,
        "own_annotations": [[name, clean(str(value))] for name, value in annotations.items()],
    }


def dataclass_facts(cls):
    params = cls.__dataclass_params__
    facts = common_facts(cls)
    facts |= {
        "params": {name: getattr(params, name) for name in
                   ("init", "repr", "eq", "order", "unsafe_hash", "frozen", "match_args", "kw_only",
                    "slots", "weakref_slot")},
        "slots": list(cls.__dict__["__slots__"]) if "__slots__" in cls.__dict__ else None,
        "fields": [field_facts(field) for field in dc.fields(cls)],
        "match_args": list(cls.__dict__.get("__match_args__", getattr(cls, "__match_args__", ()))),
        "signature": attempt(lambda: clean(str(inspect.signature(cls)))),
        "hints": attempt(lambda: [[name, walk_type(value)] for name, value in
                                  typing.get_type_hints(cls, include_extras=True).items()]),
        "parameters": [clean(repr(item)) for item in getattr(cls, "__parameters__", ())],
        "orig_bases": [clean(repr(item)) for item in cls.__dict__.get("__orig_bases__", ())],
        "hashable": cls.__hash__ is not None,
        "pydantic_config": show(cls.__dict__.get("__pydantic_config__")),
    }
    return facts


def facts(cls):
    if dc.is_dataclass(cls):
        return dataclass_facts(cls)
    if typing.is_typeddict(cls):
        return common_facts(cls) | {
            "required": sorted(cls.__required_keys__),
            "optional": sorted(cls.__optional_keys__),
            "total": cls.__total__,
            "annotations": [[name, walk_type(value)] for name, value in cls.__annotations__.items()],
        }
    if issubclass(cls, enum.Enum):
        return common_facts(cls) | {"members": [[m.name, show(m.value)] for m in cls]}
    return {"error": "not a record-like class"}


# ---------------------------------------------------------------- sample values

def sample(annotation):
    """A description of one valid value for an annotation."""
    if isinstance(annotation, (str, typing.ForwardRef)):
        return ["opaque"]
    if isinstance(annotation, typing.NewType):
        return ["str", "id-1"]
    if annotation is importlib.import_module("hermes_sdk.projection").Json:
        return ["dict", [["k", ["list", [["int", 1]]]]]]
    plain = {str: ["str", "x"], int: ["int", 1], float: ["float", 1.5], bool: ["bool", True],
             bytes: ["bytes", "x"], type: ["class"], object: ["opaque"], pathlib.Path: ["path", "/tmp/x"]}
    if annotation in plain:
        return plain[annotation]
    origin, args = typing.get_origin(annotation), typing.get_args(annotation)
    if origin in (typing.Union, types.UnionType):
        return sample(next(item for item in args if item is not type(None)))
    if origin is typing.Literal:
        return ["str", args[0]]
    if origin is list:
        return ["list", [sample(args[0])]]
    if origin is tuple:
        return ["tuple", [sample(args[0])]]
    if origin is frozenset:
        return ["frozenset", [["str", "x"]]]
    if origin in (dict, Mapping):
        return ["dict", [["k", sample(args[1])]]]
    if origin is Callable:
        return ["function"]
    if origin is type:
        return ["class"]
    if typing.is_typeddict(annotation):
        hints = typing.get_type_hints(annotation)
        return ["dict", [[name, sample(hints[name])] for name in sorted(annotation.__required_keys__)]]
    if isinstance(annotation, type) and issubclass(annotation, enum.Enum):
        return ["member", annotation.__module__, annotation.__qualname__, list(annotation)[-1].name]
    return ["opaque"]


WRONG = [
    ["int", 7], ["str", "zz"], ["str", ""], ["none"], ["bool", True], ["float", 2.5], ["nan"],
    ["list", [["int", 1]]], ["list", [["str", "a"]]], ["dict", [["k", ["int", 1]]]], ["tuple", [["int", 1]]],
    ["opaque"], ["subtext", "sub"], ["subnumber", 3], ["bytes", "b"], ["set", [["int", 1]]],
    ["userdict", [["k", ["list", [["int", 1]]]]]], ["badkey"],
]

# Values that the validators of these classes accept, so that the accepting path is measured too.
VALID = {
    "hermes_sdk.commands:CliArgument": {"name": ["str", "--x"], "flag": ["bool", False], "kind": ["strclass"],
                                        "default": ["none"], "choices": ["tuple", []], "optional": ["bool", False],
                                        "repeat": ["bool", False], "negatable": ["bool", False]},
    "hermes_sdk.commands:CliResult": {"status": ["int", 0]},
    "hermes_sdk.platform:Platform": {"name": ["str", "tg"], "label": ["str", "T"]},
    "hermes_sdk.platform:Button": {"prefix": ["str", "abcd"]},
    "hermes_sdk.platform:HttpRoute": {"method": ["str", "GET"], "path": ["str", "/x"]},
}


def make(description):
    tag, *rest = description
    if tag in ("str", "int", "float", "bool"):
        return rest[0]
    if tag == "none":
        return None
    if tag == "nan":
        return float("nan")
    if tag == "bytes":
        return rest[0].encode()
    if tag == "list":
        return [make(item) for item in rest[0]]
    if tag == "tuple":
        return tuple(make(item) for item in rest[0])
    if tag == "set":
        return {make(item) for item in rest[0]}
    if tag == "frozenset":
        return frozenset(make(item) for item in rest[0])
    if tag == "dict":
        return {name: make(item) for name, item in rest[0]}
    if tag == "userdict":
        return UserDict({name: make(item) for name, item in rest[0]})
    if tag == "badkey":
        return {1: 1}
    if tag == "subtext":
        return SubText(rest[0])
    if tag == "subnumber":
        return SubNumber(rest[0])
    if tag == "path":
        return pathlib.Path(rest[0])
    if tag == "opaque":
        return Opaque()
    if tag == "function":
        return sample_function
    if tag == "class":
        return Opaque
    if tag == "strclass":
        return str
    if tag == "member":
        return locate(rest[0], rest[1])[rest[2]]
    raise ValueError(tag)


def cases(name, cls):
    """[case name, positional descriptions, keyword descriptions]."""
    hints = {field.name: field.type for field in dc.fields(cls) if field.init}
    fields = [field for field in dc.fields(cls) if field.init]
    valid = {field.name: VALID.get(name, {}).get(field.name, sample(hints[field.name])) for field in fields}
    for special in ("present", "empty_ids"):
        if special in valid:
            valid[special] = ["frozenset", [["str", "x"]]]
    required = [field.name for field in fields
                if field.default is dc.MISSING and field.default_factory is dc.MISSING]
    minimal = {item: valid[item] for item in required}
    found = [["full", [], valid], ["minimal", [], minimal], ["empty", [], {}],
             ["unknown_keyword", [], valid | {"not_a_field": ["int", 1]}],
             ["positional", [valid[f.name] for f in fields if not f.kw_only], {f.name: valid[f.name] for f in fields if f.kw_only}],
             ["one_positional", [["str", "x"]], {}],
             ["too_many_positional", [["int", 1]] * (len(fields) + 1), {}]]
    for field in fields:
        if field.name in required:
            found.append([f"missing:{field.name}", [], {k: v for k, v in valid.items() if k != field.name}])
        for index, wrong in enumerate(WRONG):
            found.append([f"wrong:{field.name}:{index}", [], valid | {field.name: wrong}])
    return found


def plan(listing):
    result = {}
    for name, entry in listing["record_like"].items():
        cls = locate(entry["module"], entry["qualname"])
        if entry["category"] == "dataclass":
            result[name] = {"category": "dataclass", "own_post_init": entry["own_post_init"], "cases": cases(name, cls)}
        elif entry["category"] == "enum":
            values = [["str", member.value] for member in cls]
            refused = [["str", "not-a-member"], ["str", ""], ["int", 1], ["none"], ["subtext", values[0][1]]]
            result[name] = {"category": "enum", "own_post_init": False,
                            "cases": [[f"value:{n}", [value], {}] for n, value in enumerate(values + refused)]}
        elif entry["category"] == "typeddict":
            hints = typing.get_type_hints(cls)
            full = {item: sample(hints[item]) for item in hints}
            result[name] = {"category": "typeddict", "own_post_init": False,
                            "cases": [["full", [], full], ["empty", [], {}], ["extra", [], full | {"zz": ["int", 1]}]]}
    return result


# ---------------------------------------------------------------- construct

def mutate(value, depth=0):
    """Change every mutable container of an argument after the call, to show what was copied."""
    if depth > 5:
        return
    if isinstance(value, list):
        for item in value:
            mutate(item, depth + 1)
        value.append("changed")
    elif isinstance(value, (dict, UserDict)):
        for item in list(value.values()):
            mutate(item, depth + 1)
        value["changed"] = 1
    elif isinstance(value, set):
        value.add("changed")
    elif isinstance(value, tuple):
        for item in value:
            mutate(item, depth + 1)


def failure(error):
    return {"error": type(error).__name__, "message": clean(str(error))[:400]}


def outcome(cls, positional, keywords):
    arguments = [make(item) for item in positional]
    named = {name: make(item) for name, item in keywords.items()}
    try:
        instance = cls(*arguments, **named)
    except Exception as error:
        return failure(error)
    for value in [*arguments, *named.values()]:
        mutate(value)
    if not dc.is_dataclass(instance):
        return {"ok": show(instance)}
    stored = {}
    same = []
    for field in dc.fields(instance):
        value = getattr(instance, field.name)
        stored[field.name] = show(value)
        if field.name in named and value is named[field.name] and isinstance(value, (list, dict, set, tuple, UserDict)):
            same.append(field.name)
    return {"ok": stored, "same_object": same}


def behaviour(cls, keywords):
    """Frozen, equality, hash, repr, replace and pattern matching on one accepted instance."""
    build = lambda: cls(**{name: make(item) for name, item in keywords.items()})
    try:
        first, second = build(), build()
    except Exception as error:
        return failure(error)
    fields = [field.name for field in dc.fields(cls)]
    result = {}
    result["equal_to_twin"] = attempt(lambda: first == second)
    result["hash"] = attempt(lambda: hash(first) == hash(first))
    result["repr"] = attempt(lambda: clean(repr(first)).replace("__main__.", ""))[:600]
    for name in fields:
        result[f"set:{name}"] = attempt(lambda: setattr(first, name, 1) or "written")
        result[f"delete:{name}"] = attempt(lambda: delattr(second, name) or "deleted")
    result["set_new"] = attempt(lambda: setattr(first, "brand_new", 1) or "written")
    result["has_dict"] = hasattr(build(), "__dict__")
    result["replace"] = attempt(lambda: type(dc.replace(build())).__qualname__)
    if cls.__match_args__:
        match build():
            case object(__class__=found):
                result["match_class"] = found.__qualname__
        result["match_args_readable"] = attempt(
            lambda: [show(getattr(first, name))[0] for name in cls.__match_args__ if name in fields])
    return result


def construct(planned, neutral):
    result = {}
    for name, entry in planned.items():
        module, qualname = name.split(":")
        try:
            cls = locate(module, qualname)
        except Exception as error:
            result[name] = {"missing": failure(error)}
            continue
        if neutral:
            if not entry["own_post_init"] or name == "hermes_sdk.projection:Event":
                continue
            cls.__post_init__ = lambda self: None
        rows = {case: outcome(cls, positional, keywords) for case, positional, keywords in entry["cases"]}
        if entry["category"] == "dataclass":
            full = entry["cases"][0][2]
            rows["behaviour"] = behaviour(cls, full)
        result[name] = rows
    return result


def main():
    mode = os.environ["PROBE_MODE"]
    if mode == "list":
        output = discover()
    else:
        listing = json.loads((DIRECTORY / "list.json").read_text())
        if mode == "plan":
            output = plan(listing)
        elif mode == "meta":
            output = {}
            for name, entry in listing["record_like"].items():
                try:
                    output[name] = facts(locate(entry["module"], entry["qualname"]))
                except Exception as error:
                    output[name] = {"missing": failure(error)}
        else:
            planned = json.loads((DIRECTORY / "plan.json").read_text())
            output = construct(planned, neutral=mode == "neutral")
    (DIRECTORY / os.environ["PROBE_OUT"]).write_text(json.dumps(output, sort_keys=True, indent=1) + "\n")


main()
