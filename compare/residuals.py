"""Where the generated classes still differ from upstream: class dictionaries, annotations as text, protocol
member signatures and method docstrings. Run it on both sides with PROBE_DIR (it reads `list.json` and
`protocols.json`), then compare with `same.py`.
"""
import annotationlib
import importlib
import inspect
import json
import os
import pathlib
import typing

folder = pathlib.Path(os.environ["PROBE_DIR"])


def locate(name):
    module, _, qualname = name.partition(":")
    found = importlib.import_module(module)
    for part in qualname.split("."):
        found = getattr(found, part)
    return found


def attempt(function):
    try:
        return function()
    except Exception as error:
        return f"{type(error).__name__}"


def signature(function):
    return attempt(lambda: str(inspect.signature(function)))


def methods(cls):
    return {name: inspect.getdoc(value) for name, value in vars(cls).items()
            if not name.startswith("__") and (callable(value) or isinstance(value, property) or hasattr(type(value), "__get__"))
            and type(value).__name__ != "member_descriptor"}


records = [name for name in json.loads((folder / "list.json").read_text())["record_like"] if ".tools:" not in name]
protocols = [name for name in json.loads((folder / "protocols.json").read_text()) if not name.endswith(":Next")]
print(json.dumps({
    "class_dictionary_names": {name: sorted(vars(locate(name))) for name in records + protocols},
    "annotations_as_text": {name: attempt(lambda: annotationlib.get_annotations(locate(name), format=annotationlib.Format.STRING))
                            for name in records},
    "protocol_member_signatures": {name: {member: signature(getattr(locate(name), member))
                                          for member in sorted(typing.get_protocol_members(locate(name)))} for name in protocols},
    "method_docstrings": {name: attempt(lambda: methods(locate(name))) for name in records},
}, sort_keys=True))
