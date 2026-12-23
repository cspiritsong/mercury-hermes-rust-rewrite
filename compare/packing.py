"""An extra check, not a criterion: the third-party plugin `packing-list` (MIT) through one host.

  packing.py <hermes|testhost|mercury> <output folder>

Four processes: a first run, a reload, a second profile, and the first profile again.
"""
import json
import pathlib
import subprocess
import sys

from hosts import BACKENDS, attempt

PLUGIN = pathlib.Path(__file__).resolve().parent.parent / "fixtures/packing-list"
STAGES = {
    "first": ("one", [("show", {}), ("add", {"item": "passport"}), ("show", {}), ("add", {"item": 17}),
                      ("add", {"item": ""}), ("add", {}), ("add", {"item": "passport"}), ("show", {})]),
    "reload": ("one", [("show", {})]),
    "second_profile": ("two", [("show", {}), ("add", {"item": "water"}), ("show", {})]),
    "first_profile_again": ("one", [("show", {})]),
}


def stage(name, label, out):
    profile, calls = STAGES[label]
    host = BACKENDS[name](PLUGIN, out / "work" / f"packing-{name}" / profile)
    result = {"tools": host.tools(), "calls": []}
    for tool, arguments in calls:
        tool = f"packing_list_{tool}"
        decision = attempt(lambda: host.guard(tool, dict(arguments)))
        answer = "not called" if decision else attempt(lambda: host.call(tool, dict(arguments)))
        direct = attempt(lambda: host.call(tool, dict(arguments))) if decision else answer
        result["calls"].append({"tool": tool, "arguments": arguments, "guard_step": decision, "result": answer,
                                "direct_call": direct})
    result["unload"] = attempt(host.close)
    print(json.dumps(result))


def main():
    name, out = sys.argv[1], pathlib.Path(sys.argv[2]).resolve()
    if len(sys.argv) > 3:
        stage(name, sys.argv[3], out)
        return
    results = {}
    for label in STAGES:
        done = subprocess.run([sys.executable, "-B", __file__, name, str(out), label], capture_output=True, text=True,
                              timeout=120)
        if done.returncode:
            sys.exit(f"{name} {label}: exit {done.returncode}\n{done.stderr[-2000:]}")
        results[label] = json.loads(done.stdout.splitlines()[-1])
    (out / f"packing-{name}.json").write_text(json.dumps(results, indent=2, sort_keys=True) + "\n")


main()
