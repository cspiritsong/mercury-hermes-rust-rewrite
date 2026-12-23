"""The six record classes that run their own check code, with Hermes and with the built host.

Each case records: accepted (and what was stored) or refused (error type and message).
"""
import dataclasses as dc
import datetime
import functools
import itertools
import json
import os
import pathlib
import re
import zlib
from collections.abc import Mapping

from hermes_sdk.commands import CliArgument, CliResult
from hermes_sdk.middleware import Forward, Unavailable
from hermes_sdk.platform import Button, HttpRoute, Platform

ADDRESS = re.compile(r"0x[0-9a-fA-F]+")


def clean(text):
    return ADDRESS.sub("0x?", str(text))


def show(value, depth=0):
    kind = type(value).__name__
    if depth > 70:
        return [kind, "deep"]
    if type(value) is dict:
        return [kind, [[clean(repr(k)), show(v, depth + 1)] for k, v in value.items()]]
    if type(value) is list:
        return [kind, len(value), [show(item, depth + 1) for item in value[:20]]]
    return [kind, clean(repr(value))[:200]]


def outcome(function):
    try:
        made = function()
    except BaseException as error:  # a check that never returns a normal error must still be seen
        return {"error": type(error).__name__, "message": clean(error)[:600]}
    if dc.is_dataclass(made):
        return {"ok": {field.name: show(getattr(made, field.name)) for field in dc.fields(made)}}
    return {"ok": show(made)}


class Text(str):
    pass


class Number(int):
    pass


class Raises:
    def __bool__(self):
        raise RuntimeError("truth")


class SameAsAll(type):
    """A metaclass that says its classes equal any type."""

    def __eq__(cls, other):
        return True

    __hash__ = type.__hash__


class Odd(metaclass=SameAsAll):
    def __repr__(self):
        return "Odd()"


class Prefixless(str):
    """A name whose methods disagree with its characters."""

    def removeprefix(self, prefix):
        return "fine"


class Dashed(str):
    def startswith(self, prefix, *rest):
        return prefix == "--"


class Formatted(str):
    def __format__(self, spec):
        return "formatted name"


class Key:
    def __init__(self, identifier, private):
        self.identifier, self.private = identifier, private

    def isidentifier(self):
        return self.identifier

    def startswith(self, prefix):
        return self.private

    __hash__ = None


class KeyName:
    def __init__(self, identifier, private):
        self.key = Key(identifier, private)

    def removeprefix(self, prefix):
        return self

    def replace(self, old, new):
        return self.key

    def __format__(self, spec):
        return "key name"


class Values(tuple):
    def __iter__(self):
        return iter((1, "a"))


class Broken:
    def __iter__(self):
        yield "a"
        raise KeyError("iteration")


class Mine(CliArgument):
    def _validate_values(self):
        raise KeyError("subclass values")


class Away(Unavailable):
    pass


class Pretend:
    @property
    def __class__(self):
        return Unavailable

    def __repr__(self):
        return "Pretend()"


class Items(Mapping):
    def __init__(self, entries):
        self.entries = entries

    def __iter__(self):
        return iter(())

    def __len__(self):
        return 0

    def __getitem__(self, key):
        raise KeyError(key)

    def items(self):
        return self.entries


class Split(str):
    def __new__(cls, text, parts):
        made = str.__new__(cls, text)
        made.parts = parts
        return made

    def split(self, separator=None, maxsplit=-1):
        return self.parts


class Anything:
    def __eq__(self, other):
        return True

    def __hash__(self):
        return 1

    def __format__(self, spec):
        return "anything"


def deep(levels):
    value = 1
    for _ in range(levels):
        value = [value]
    return value


def endless():
    count = 0
    while True:
        yield count
        count += 1


def cli_argument():
    names = ["x", "--x", "--x-y", "-x", "_x", "--_x", "", "1a", "func", "--command", "help", "--help",
             5, None, b"x", Text("--x"), Prefixless("!!"), Dashed("x"), Formatted("!"), KeyName(True, False),
             KeyName(False, False), KeyName(True, True)]
    for index, name in enumerate(names):
        yield f"name:{index}", lambda name=name: CliArgument(name)
        yield f"flag name:{index}", lambda name=name: CliArgument(name, flag=True)
    grid = itertools.product(
        ["--x", "x"], [False, True], [str, int, float], [(), ("a",), (1, 2), (2.5,)],
        [None, "a", 1, ("a",), (1, 2), 2.5], [False, True], [False, True], [False, True])
    for index, (name, flag, kind, choices, default, optional, repeat, negatable) in enumerate(grid):
        yield f"grid:{index}", lambda a=(name, flag, kind, choices, default, optional, repeat, negatable): \
            CliArgument(a[0], flag=a[1], kind=a[2], choices=a[3], default=a[4], optional=a[5],
                        repeat=a[6], negatable=a[7])
    for index, kind in enumerate([bool, bytes, None, "str", object, Odd, Text, Number]):
        yield f"kind:{index}", lambda kind=kind: CliArgument("--x", kind=kind)
        yield f"kind with default:{index}", lambda kind=kind: CliArgument("--x", kind=kind, default="a")
        yield f"kind of a flag:{index}", lambda kind=kind: CliArgument("--x", flag=True, kind=kind)
    odd_values = ["abc", "", 5, None, ["a"], {"a"}, {"a": 1}, Broken(), Values(("x",)), [1], [Odd()]]
    for index, value in enumerate(odd_values):
        yield f"choices:{index}", lambda value=value: CliArgument("--x", choices=value)
        yield f"choices and default:{index}", lambda value=value: CliArgument("--x", choices=value, default="a")
        yield f"choices of int:{index}", lambda value=value: CliArgument("--x", kind=int, choices=value, default=1)
        yield f"default:{index}", lambda value=value: CliArgument("--x", default=value)
        yield f"repeat default:{index}", lambda value=value: CliArgument("--x", repeat=True, default=value)
        yield f"repeat choices:{index}", lambda value=value: CliArgument(
            "--x", repeat=True, choices=value, default=("a",))
    for label in ("flag", "optional", "repeat", "negatable"):
        for index, value in enumerate([1, 0, "yes", "", None, Raises()]):
            yield f"{label} truth:{index}", lambda label=label, value=value: CliArgument("--x", **{label: value})
    yield "subclass", lambda: Mine("--x")
    yield "subclass refused earlier", lambda: Mine("")
    yield "call again", lambda: CliArgument("--x").__post_init__()
    yield "values again", lambda: CliArgument("--x")._validate_values()


def cli_result():
    for index, status in enumerate([0, 1, 255, 256, -1, 1.0, True, False, "0", None, 2**70, -(2**70), Number(3)]):
        yield f"status:{index}", lambda status=status: CliResult(status=status)
    for index, text in enumerate(["", "t", 5, None]):
        yield f"text:{index}", lambda text=text: CliResult(text)


def forward():
    values = [
        None, True, 1, 1.5, "a", Text("a"), Number(1), float("nan"), float("inf"), b"a", {1}, object,
        [1, [2, (3,)]], (1, 2), {"a": [1]}, {1: 2}, {Text("k"): Text("v")}, Items([("a", 1)]),
        Items([("a", 1), ("a", 2)]), Items([("a",)]), Items([("a", 1, 2)]), Items([5]), Items([endless()]),
        Items([[1, 1]]), deep(64), deep(65), [0] * 32_767, [0] * 32_768, {"a": deep(63)}, Odd(), [Odd()],
        # The unpack message names the type as CPython's `tp_name` does.
        Items([datetime.date(2000, 1, 1)]), Items([object()]), Items([Odd()]), Items([Raises()]),
        Items([functools.partial(len)]), Items([Key(1, 2)]), Items([type("N", (), {"__iter__": None})()]),
        Items([type("N", (), {"__getitem__": None})()]), Items([type("N", (), {"__iter__": lambda self: {}["gone"]})()]),
        Items([type("N", (), {"__iter__": lambda self: len(1)})()]), Items([range(3)]), Items([{1: 1, 2: 2, 3: 3}]),
        # C types: a mapping slot without a sequence slot, a static type and a type made at run time.
        Items([re.match("a", "a")]), Items([zlib.compressobj()]), Items([dict.get]), Items([re.compile("a")]),
    ]
    for index, value in enumerate(values):
        yield f"value:{index}", lambda value=value: Forward(value)
    yield "unavailable", lambda: Forward(Unavailable())
    yield "unavailable subclass", lambda: Forward(Away())
    yield "unavailable pretended", lambda: Forward(Pretend())
    yield "unavailable class", lambda: Forward(Unavailable)
    yield "lossy", lambda: Forward(1, lossy="anything")

    def detached():
        source = {"a": [1]}
        made = Forward(source)
        source["a"].append(2)
        return [made.value, made.value is source]

    yield "detached", detached

    def kept():
        source = Unavailable()
        return Forward(source).value is source

    yield "same unavailable", kept


def button():
    prefixes = ["abcd", "abc", "a" * 16, "a" * 17, "Abcd", "abcd-1", "abcd_", "abcd\n", "1abc", "", 5, None,
                b"abcd", bytearray(b"abcd"), Text("abcd"), Text("x"), ["abcd"]]
    for index, prefix in enumerate(prefixes):
        yield f"prefix:{index}", lambda prefix=prefix: Button(prefix, len)


def http_route():
    methods = ["GET", "POST", "PUT", "PATCH", "DELETE", "get", "HEAD", "", 5, None, Text("GET"), Text("NO"),
               Anything()]
    paths = ["/x", "/{id}", "/x/{a_b}", "/{A}", "x", "", "/", "/.", "/..", "/a/./b", "/a/..", "/...", "/a//b",
             "/a/", "/x\n", "/a.b~c-d_e", "/{a}/{b}", 5, None, b"/x", Text("/x"), Split("/x", [".."]),
             Split("/x", "a.b"), Split("/x", [["list"]]), Split("/x", 5), Split("/..", [])]
    for (m, method), (p, path) in itertools.product(enumerate(methods), enumerate(paths)):
        yield f"route:{m}:{p}", lambda method=method, path=path: HttpRoute(method, path, len)


def platform():
    names = ["tg", "TG", "Tg", " tg", "tg ", "", " ", "a b", "é", "É", "İ", 5, None, b"tg", Text("tg"), Text("TG")]
    labels = ["T", " T ", "", "  ", "\t", 5, None, Text("T")]
    for (n, name), (l, label) in itertools.product(enumerate(names), enumerate(labels)):
        yield f"platform:{n}:{l}", lambda name=name, label=label: Platform(
            name=name, label=label, available=bool_of, create=bool_of)
    yield "positional", lambda: Platform("tg", "T", bool_of, bool_of)
    yield "extra", lambda: Platform(name="tg", label="T", available=bool_of, create=bool_of, other=1)
    yield "not strict bool", lambda: Platform(name="tg", label="T", available=bool_of, create=bool_of, cards=1)
    yield "not callable", lambda: Platform(name="tg", label="T", available=1, create=bool_of)
    yield "replace refused", lambda: dc.replace(
        Platform(name="tg", label="T", available=bool_of, create=bool_of), name="TG")


def bool_of():
    return True


def main():
    output = {}
    for title, cases in (("CliArgument", cli_argument), ("CliResult", cli_result), ("Forward", forward),
                         ("Button", button), ("HttpRoute", http_route), ("Platform", platform)):
        output[title] = {name: outcome(function) for name, function in cases()}
    path = pathlib.Path(os.environ["PROBE_DIR"]) / os.environ["PROBE_OUT"]
    path.write_text(json.dumps(output, sort_keys=True, indent=1) + "\n")


main()
