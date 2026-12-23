"""What the stand-in model received and what the plugin did, for each turn. Args: the output folder.

It prints both hosts beside each other and checks the facts that each scenario must show on Mercury.
"""
import json
import pathlib
import sys

out = pathlib.Path(sys.argv[1])
failures = []


def lines(path):
    return [json.loads(line) for line in path.read_text().splitlines()] if path.exists() else []


def tool_texts(folder):
    """The tool results as the model got them, from the last request of the main conversation."""
    texts = []
    for path in sorted((folder / "model").glob("req-*.json")):
        messages = json.loads(path.read_text()).get("messages", [])
        found = [message["content"] for message in messages if message.get("role") == "tool"]
        texts = found if len(found) >= len(texts) else texts
    return texts


def markers(folder):
    return {path.name: len(path.read_text().splitlines()) for path in sorted((folder / "markers").glob("*"))}


def check(name, value):
    print(f"  {'ok  ' if value else 'FAIL'} {name}")
    if not value:
        failures.append(name)


def value(text):
    """The tool's own text inside Mercury's MCP envelope."""
    envelope = json.loads(text)
    return envelope["content"][0]["text"] if "content" in envelope else text


for scenario in ("guard", "cancel", "guard-fails"):
    texts = {}
    for host in ("hermes", "mercury"):
        folder = out / f"{scenario}-{host}"
        if not folder.exists():
            continue
        texts[host] = tool_texts(folder)
        print(f"== {scenario} on {host}")
        for index, text in enumerate(texts[host]):
            print(f"  model got [{index}] {text[:500]}")
        print(f"  plugin callbacks: {markers(folder)}")
        for line in (folder / "turn.txt").read_text().splitlines():
            if line.startswith("TURN"):
                print(f"  {line}")
    if "mercury" not in texts:
        continue
    folder, got = out / f"{scenario}-mercury", texts["mercury"]
    seen = markers(folder)
    if scenario == "guard":
        check("the allowed call gives the tool's value", len(got) > 1 and value(got[0]) == '{"answer": 6}')
        check("the guard's text is the result of the blocked call", len(got) > 1 and "negative values blocked" in got[1])
        check("the callback ran once: the engine enforces the guard", seen.get("invoked") == 1)
        check("setup ran once and cleanup ran once", seen.get("setup") == 1 and seen.get("cleanup") == 1)
    elif scenario == "cancel":
        sent = [message for message in lines(folder / "to-host.jsonl") if message.get("method") == "notifications/cancelled"]
        answers = [message["result"]["content"][0]["text"] for message in lines(folder / "from-host.jsonl")
                   if "content" in (message.get("result") or {})]
        check("the engine sent one cancellation to the plugin host", len(sent) == 1)
        check("the running tool saw it and stopped", answers == ['{"interrupted": true}'])
        check("cleanup ran once", seen.get("cleanup") == 1)
    else:
        check("a guard that raises blocks the call", len(got) > 1 and "the guard failed" in got[1])
        check("a guard with an invalid answer blocks the call", len(got) > 2 and "nonempty message" in got[2])
        calls = [message for message in lines(folder / "to-host.jsonl") if message.get("method") == "tools/call"]
        check("only the two calls without a block reached the tool", len(calls) == 2)
print(f"failures: {len(failures)}")
sys.exit(1 if failures else 0)
