"""Criterion 1: activate the unchanged fixture in a `spawn` worker of Mercury's plugin host.

  B2A_MARKERS=<folder> SDK_TOOLS_PATH=<upstream>/hermes_sdk/tools.py mercury-python-host run spawn_activation.py
"""
import json
import multiprocessing as mp
import pathlib

FIXTURE = pathlib.Path(__file__).resolve().parent.parent / "fixtures/b2a-fixture"


def activate_in_worker():
    import mercury_python_host
    host = mercury_python_host.start(str(FIXTURE), "b2a-fixture", None, None, None, None, "test")
    if host._failure:
        return {"failure": host._failure}
    try:
        call = host._call_tool({"name": "b2a_probe", "arguments": {"value": 3}})
        return {
            "tools": [tool["name"] for tool in host._list_tools()["tools"]],
            "blocked": host._run_hook({"name": "pre_tool_call", "kwargs": {"tool_name": "b2a_probe", "args": {"value": -1}}}),
            "allowed": call["content"][0]["text"],
        }
    finally:
        host.close()


EXPECTED = {
    "tools": ["b2a_probe"],
    "blocked": {"results": [{"action": "block", "message": "negative values blocked"}]},
    "allowed": '{"answer": 6}',
}

if __name__ == "__main__":
    with mp.get_context("spawn").Pool(1) as pool:
        found = pool.apply_async(activate_in_worker).get(timeout=30)
    print(json.dumps(found, sort_keys=True))
    raise SystemExit(0 if found == EXPECTED else 1)
