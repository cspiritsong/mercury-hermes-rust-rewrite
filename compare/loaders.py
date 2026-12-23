"""Criterion 9: one unchanged SDK plugin through one host. Run it once for each host.

  loaders.py <hermes|testhost|mercury> <main|edge> <output folder>

`main` is the plugin with one tool and one guard: tool definitions, validation and error text, the
guard's decisions, a cancelled call, and cleanup. `edge` is a second plugin with edge cases. Each part
needs its own process, because the Hermes plugin manager reads its profile once.
"""
import hashlib
import json
import os
import pathlib
import sys

from hosts import BACKENDS, attempt

HERE = pathlib.Path(__file__).resolve().parent
FIXTURES = HERE.parent / "fixtures"


def counts(folder):
    return {path.name: len(path.read_text().splitlines()) for path in sorted(folder.glob("*"))}


def digest(folder):
    return {path.name: hashlib.sha256(path.read_bytes()).hexdigest() for path in sorted(folder.glob("*")) if path.is_file()}


CALLS = {
    "allowed": {"value": 3},
    "whole_float": {"value": 3.0},
    "blocked": {"value": -1},
    "wrong_type": {"value": "bad"},
    "missing": {},
    "unknown_name": {"value": 2, "extra": True},
    "wrong_choice": {"value": 2, "mode": "other"},
    "two_problems": {"value": None, "mode": 5},
    "reserved_name": {"value": 2, "ctx": 1},
    "tool_error": {"value": 1, "mode": "error"},
}


def main_plugin(backend, out):
    """The fixture with one tool and one guard, as an agent uses it: the guard first, then the tool."""
    markers = out / "markers"
    os.environ["B2A_MARKERS"] = str(markers)
    folder = FIXTURES / "b2a-fixture"
    host = backend(folder, out / "home-main")
    result = {"source_sha256": digest(folder), "tools": host.tools(), "after_load": counts(markers), "guard": {},
              "direct_call": {}, "guarded_call": {}, "callback_runs": {}}
    for label, arguments in CALLS.items():
        decision = attempt(lambda: host.guard("b2a_probe", dict(arguments)))
        result["guard"][label] = decision
        before = counts(markers).get("invoked", 0)
        stopped = bool(decision)
        result["guarded_call"][label] = "not called" if stopped else attempt(lambda: host.call("b2a_probe", dict(arguments)))
        result["callback_runs"][label] = counts(markers).get("invoked", 0) - before
        # The tool boundary alone, also where the host's guard step already refused the call.
        if label != "blocked":
            result["direct_call"][label] = attempt(lambda: host.call("b2a_probe", dict(arguments)))
    result["cancelled_call"] = attempt(
        lambda: host.cancel("b2a_probe", {"value": 1, "mode": "wait"}, markers / "started"))
    before = counts(markers)
    result["cleanup_before_unload"] = before.get("cleanup", 0)
    result["unload"] = attempt(host.close)
    after = counts(markers)
    result["cleanup_after_unload"] = after.get("cleanup", 0)
    result["setup_runs"] = after.get("setup", 0)
    result["call_after_unload"] = attempt(lambda: host.call("b2a_probe", {"value": 3}))
    return result


IDENTITY = {"session_id": "s1", "task_id": "t1"}
RESULTS = ["dict", "text", "list", "none", "number", "nan", "object", "raise", "long_error", "session"]
GUARDS = ["", "approve", "approve_plain", "raise", "empty", "wrong"]


def edge_plugin(backend, out):
    host = backend(FIXTURES / "edge-cases", out / "home-edge")
    result = {"tools": host.tools(), "results": {}, "identity": {}, "guards": {}, "events": {}}
    for kind in RESULTS:
        result["results"][kind] = attempt(lambda: host.call("edge_probe", {"kind": kind, "text": "é \u2028"}))
    result["identity"]["given"] = attempt(lambda: host.call("edge_probe", {"kind": "identity"}, **IDENTITY))
    result["identity"]["absent"] = attempt(lambda: host.call("edge_probe", {"kind": "identity"}))
    for action in GUARDS:
        result["guards"][action or "allow"] = attempt(
            lambda: host.guard("edge_probe", {"kind": "none", "guard": action}))
    result["guards"]["other_tool"] = attempt(lambda: host.guard("another_tool", {"guard": "approve"}))
    for label, identity in {
        "ids": IDENTITY | {"tool_call_id": "c1", "turn_id": "u1"},
        "empty_ids": {"session_id": "", "task_id": "", "tool_call_id": "c1", "turn_id": ""},
        "no_ids": {},
    }.items():
        arguments = {"kind": "none", "guard": "facts"}
        decision = attempt(lambda: host.guard("edge_probe", arguments, **identity))
        try:
            decision = json.loads(decision[0]["message"])
        except (KeyError, IndexError, TypeError, ValueError):
            pass
        result["events"][label] = decision
    result["unload"] = attempt(host.close)
    return result


def main():
    name, part, out = sys.argv[1], sys.argv[2], pathlib.Path(sys.argv[3]).resolve()
    work = out / "work" / f"{part}-{name}"
    work.mkdir(parents=True)
    result = {"main": main_plugin, "edge": edge_plugin}[part](BACKENDS[name], work)
    (out / f"{part}-{name}.json").write_text(json.dumps(result, indent=2, sort_keys=True) + "\n")


main()
