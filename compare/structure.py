"""A structural comparison of annotations, protocol members and hand-written methods.

It is run with Hermes and with the built host, over the classes that an import of the SDK modules found.

  PROBE_DIR=<folder with list.json from compare.py>  PROBE_OUT=<file name>
"""
import dataclasses as dc
import enum
import importlib
import inspect
import json
import os
import pathlib
import re
import typing

DIRECTORY = pathlib.Path(os.environ["PROBE_DIR"])
ADDRESS = re.compile(r" at 0x[0-9a-fA-F]+")
# The methods that run at construction and are ported by hand.
PORTED = [
    ("hermes_sdk.projection", "Event", "__post_init__"),
    ("hermes_sdk.commands", "CliArgument", "__post_init__"),
    ("hermes_sdk.commands", "CliArgument", "_validate_values"),
    ("hermes_sdk.commands", "CliResult", "__post_init__"),
    ("hermes_sdk.middleware", "Forward", "__post_init__"),
    ("hermes_sdk.platform", "Button", "__post_init__"),
    ("hermes_sdk.platform", "HttpRoute", "__post_init__"),
    ("hermes_sdk.platform", "Platform", "__post_init__"),
]


def clean(text):
    return ADDRESS.sub(" at <address>", str(text))


def identity(value):
    return f"{value.__module__}.{getattr(value, '__qualname__', value.__name__)}"


def locate(module, qualname):
    found = importlib.import_module(module)
    for part in qualname.split("."):
        found = getattr(found, part)
    return found


def member(cls, name):
    """The kind of one protocol member, and for an annotation its structure."""
    for base in cls.__mro__:
        if name in base.__dict__:
            value = base.__dict__[name]
            if isinstance(value, property):
                return ["property", identity(base)]
            return ["method" if callable(value) else "value", identity(base)]
        if name in base.__dict__.get("__annotations__", {}) or name in inspect.get_annotations(base):
            return ["annotation", identity(base), contract(inspect.get_annotations(base)[name], 4)]
    return ["absent"]


def protocol(cls):
    return {
        "members": {name: member(cls, name) for name in sorted(typing.get_protocol_members(cls))},
        "bases": [identity(base) for base in cls.__bases__],
        "runtime": bool(cls.__dict__.get("_is_runtime_protocol", False)),
        "doc": cls.__doc__,
        "parameters": [clean(item) for item in getattr(cls, "__parameters__", ())],
    }


def contract(value, depth=0):
    """The structure of an annotation object, so that equal printed text cannot hide a change."""
    if depth > 64:
        raise ValueError("annotation graph exceeds depth 64")
    if value is None or type(value) in (str, int, bool, float):
        return {"value": value, "type": type(value).__name__}
    if value is Ellipsis:
        return {"ellipsis": True}
    if isinstance(value, (list, tuple)):
        return {"sequence": type(value).__name__, "items": [contract(item, depth + 1) for item in value]}
    if isinstance(value, typing.ForwardRef):
        return {"forward": value.__forward_arg__, "module": value.__forward_module__}
    if isinstance(value, typing.NewType):
        return {"newtype": identity(value), "super": contract(value.__supertype__, depth + 1)}
    if isinstance(value, typing.TypeVar):
        return {"typevar": value.__name__, "module": value.__module__, "covariant": value.__covariant__,
                "contravariant": value.__contravariant__, "bound": contract(value.__bound__, depth + 1),
                "constraints": [contract(item, depth + 1) for item in value.__constraints__]}
    origin, args = typing.get_origin(value), typing.get_args(value)
    if origin is not None and origin is not value:
        return {"origin": contract(origin, depth + 1), "args": [contract(item, depth + 1) for item in args]}
    if typing.is_typeddict(value):
        return {"typed_dict": identity(value), "total": value.__total__,
                "required": sorted(value.__required_keys__), "optional": sorted(value.__optional_keys__),
                "fields": [[name, contract(item, depth + 1)] for name, item in value.__annotations__.items()]}
    if inspect.isclass(value):
        result = {"class": identity(value), "record": dc.is_dataclass(value),
                  "protocol": bool(getattr(value, "_is_protocol", False))}
        if result["protocol"] and value.__module__.startswith("hermes_sdk") and depth < 4:
            result["placeholder"] = protocol(value)
        if issubclass(value, enum.Enum):
            result["enum_bases"] = [identity(base) for base in value.__bases__]
            result["enum_members"] = [[name, clean(item.value)] for name, item in value.__members__.items()]
        return result
    return {"other": clean(value), "type": identity(type(value))}


def attempt(function):
    try:
        return function()
    except Exception as error:
        return {"error": type(error).__name__, "message": clean(error)}


def facts(cls):
    result = {
        "doc": cls.__doc__,
        "annotations": attempt(lambda: [[name, clean(value), contract(value)]
                                        for name, value in inspect.get_annotations(cls).items()]),
        "hints": attempt(lambda: [[name, contract(value)] for name, value in
                                  typing.get_type_hints(cls, include_extras=True).items()]),
        "bases": [identity(base) for base in cls.__bases__],
        "orig_bases": [clean(base) for base in cls.__dict__.get("__orig_bases__", ())],
    }
    if dc.is_dataclass(cls):
        result["fields"] = [[field.name, clean(field.type), contract(field.type)] for field in dc.fields(cls)]
        result["signature"] = attempt(lambda: clean(inspect.signature(cls)))
    return result


def method(module, qualname, name):
    cls = locate(module, qualname)
    function = getattr(cls, name)
    return {
        "name": function.__name__,
        "qualname": function.__qualname__,
        "module": function.__module__,
        "doc": function.__doc__,
        "signature": clean(inspect.signature(function)),
        "annotations": {key: clean(value) for key, value in function.__annotations__.items()},
        "owner": next(identity(base) for base in cls.__mro__ if name in base.__dict__),
        "missing_argument": attempt(function),
        "extra_argument": attempt(lambda: function(1, 2)),
    }


def main():
    listing = json.loads((DIRECTORY / "list.json").read_text())
    targets = DIRECTORY / "protocols.json"
    if not targets.exists():
        # The first run is the Nous run: it names the protocol classes that the import found.
        found = []
        for name in listing["other_classes"]:
            module, qualname = name.split(":")
            cls = locate(module, qualname)
            if getattr(cls, "_is_protocol", False) and module != "hermes_sdk.testing":
                found.append(name)
        targets.write_text(json.dumps(found))
    output = {}
    for name in listing["record_like"]:
        module, qualname = name.split(":")
        output[name] = attempt(lambda: facts(locate(module, qualname)))
    for name in json.loads(targets.read_text()):
        module, qualname = name.split(":")
        output[f"protocol {name}"] = attempt(lambda: protocol(locate(module, qualname)))
    for module, qualname, name in PORTED:
        output[f"method {module}:{qualname}.{name}"] = attempt(lambda: method(module, qualname, name))
    (DIRECTORY / os.environ["PROBE_OUT"]).write_text(json.dumps(output, sort_keys=True, indent=1) + "\n")


main()
