"""`copy`, `deepcopy` and `pickle` of instances, with Hermes and with the built host.

  COPY_MODE=dump  build the instances, copy them, pickle them, and keep the pickle bytes.
  COPY_MODE=load  load the bytes that the OTHER side wrote (COPY_OTHER), so that pickles must cross.

The sample arguments come from `plan.json` of `compare.py`. A field that takes a record gets a real
record, so that nested object graphs are copied too.
"""
import base64
import copy
import dataclasses as dc
import enum
import importlib
import json
import os
import pathlib
import pickle
import re
import sys
from collections import UserDict

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import samples  # noqa: E402

DIRECTORY = pathlib.Path(os.environ["PROBE_DIR"])
ADDRESS = re.compile(r"0x[0-9a-fA-F]+")


def clean(text):
    return ADDRESS.sub("0x?", str(text))


def locate(module, qualname):
    found = importlib.import_module(module)
    for part in qualname.split("."):
        found = getattr(found, part)
    return found


def identity(value):
    return f"{value.__module__}.{value.__qualname__}"


def make(description):
    tag, *rest = description
    if tag in ("str", "int", "float", "bool"):
        return rest[0]
    simple = {"none": lambda: None, "nan": lambda: float("nan"), "bytes": lambda: rest[0].encode(),
              "opaque": samples.Opaque, "function": lambda: samples.sample_function,
              "class": lambda: samples.Opaque, "strclass": lambda: str,
              "path": lambda: pathlib.Path(rest[0])}
    if tag in simple:
        return simple[tag]()
    if tag in ("list", "tuple", "set", "frozenset"):
        kind = {"list": list, "tuple": tuple, "set": set, "frozenset": frozenset}[tag]
        return kind(make(item) for item in rest[0])
    if tag == "dict":
        return {name: make(item) for name, item in rest[0]}
    if tag == "member":
        return locate(rest[0], rest[1])[rest[2]]
    raise ValueError(tag)


def arguments(planned, name, keywords, depth):
    """Keyword values for one record. A record-typed field gets a real record, not a stand-in."""
    cls = locate(*name.split(":"))
    types = {field.name: field.type for field in dc.fields(cls)} if dc.is_dataclass(cls) else {}
    result = {}
    for field, description in keywords.items():
        annotation = types.get(field)
        if depth < 3 and isinstance(annotation, type) and dc.is_dataclass(annotation):
            inner = f"{annotation.__module__}:{annotation.__qualname__}"
            if inner in planned:
                result[field] = build(planned, inner, planned[inner]["cases"][0][2], depth + 1)
                continue
        result[field] = make(description)
    return result


def build(planned, name, keywords, depth=0):
    return locate(*name.split(":"))(**arguments(planned, name, keywords, depth))


def attempt(function):
    try:
        return function()
    except Exception as error:
        return {"error": type(error).__name__, "message": clean(error)}


def describe(result, original):
    facts = {"type": identity(type(result)), "same": result is original,
             "equal": attempt(lambda: bool(result == original)), "repr": clean(repr(result))[:2000]}
    if dc.is_dataclass(original):
        facts["fields"] = {
            field.name: attempt(lambda name=field.name: [
                getattr(result, name) is getattr(original, name),
                identity(type(getattr(result, name))),
                clean(repr(getattr(result, name)))[:200],
            ])
            for field in dc.fields(original)
        }
        facts["has_dict"] = hasattr(result, "__dict__")
    return facts


def observe(instance):
    found = {
        "copy": attempt(lambda: describe(copy.copy(instance), instance)),
        "deepcopy": attempt(lambda: describe(copy.deepcopy(instance), instance)),
    }
    blobs = {}
    for protocol in range(pickle.HIGHEST_PROTOCOL + 1):
        def round_trip(protocol=protocol):
            data = pickle.dumps(instance, protocol)
            blobs[str(protocol)] = base64.b64encode(data).decode()
            return describe(pickle.loads(data), instance)

        found[f"pickle{protocol}"] = attempt(round_trip)
    return found, blobs


def instances(planned):
    """(label, builder) for every generated class, and for the objects behind the defaults."""
    for name, entry in planned.items():
        if entry["category"] == "dataclass":
            for case, _, keywords in entry["cases"][:2]:
                yield f"{name}|{case}", lambda name=name, keywords=keywords: build(planned, name, keywords)
        elif entry["category"] == "enum":
            yield f"{name}|members", lambda name=name: list(locate(*name.split(":")))
        else:
            yield f"{name}|full", lambda name=name, entry=entry: build(planned, name, entry["cases"][0][2])
    services = "hermes_sdk.services:Services"
    yield "default state service", lambda: build(planned, services, planned[services]["cases"][1][2]).state
    for module, function in (("commands", "_print_line"), ("commands", "_never_interrupted"),
                             ("services", "_unavailable_state")):
        yield f"helper {module}.{function}", lambda m=module, f=function: locate(f"hermes_sdk.{m}", f)
    yield "exception UnrepresentableValue", lambda: locate("hermes_sdk.projection", "UnrepresentableValue")("a", 2)


def dump():
    planned = json.loads((DIRECTORY / "plan.json").read_text())
    output, stored = {}, {}
    for label, builder in instances(planned):
        try:
            instance = builder()
        except Exception as error:
            output[label] = {"not built": type(error).__name__, "message": clean(error)}
            continue
        output[label], stored[label] = observe(instance)
    return output, stored


def load():
    """Load the other side's pickles here, and compare with an instance that this side builds.

    `pickle.loads` is safe here only because the bytes come from `dump` in this same offline test
    run. Never point COPY_OTHER at a file from another source.
    """
    planned = json.loads((DIRECTORY / "plan.json").read_text())
    other = json.loads(pathlib.Path(os.environ["COPY_OTHER"]).read_text())
    output = {}
    for label, builder in instances(planned):
        for protocol, blob in other.get(label, {}).items():
            def crossed(blob=blob, builder=builder):
                return describe(pickle.loads(base64.b64decode(blob)), builder())

            result = attempt(crossed)
            result.pop("same", None)
            output[f"{label}|{protocol}"] = result
    return output


def main():
    if os.environ["COPY_MODE"] == "dump":
        output, stored = dump()
        pathlib.Path(os.environ["COPY_BLOBS"]).write_text(json.dumps(stored, sort_keys=True, indent=1) + "\n")
    else:
        output = load()
    (DIRECTORY / os.environ["PROBE_OUT"]).write_text(json.dumps(output, sort_keys=True, indent=1) + "\n")


main()
