#!/usr/bin/env python3
"""Scripted mock model (loopback, standard library only).

It speaks the OpenAI chat protocol, follows
one fixed script and records every request, so the tool results that the HOST sent back to the
model are the evidence.

Script (a JSON file): {"steps": [{"tool": "add", "args": {...}}, ...], "final": "text"}
  a request with no `tools` array (a helper call, for example a title)  -> a short text, kind "aux"
  direct mode (each step tool is in the tools array, by exact name or by the end "__<tool>"):
      k tool messages so far, k < len(steps)                           -> call steps[k]
      k >= len(steps)                                                  -> the final text
  deferred mode (the host offers tool_search, tool_describe and tool_call, as stock Hermes does):
      k = 0  tool_search(queries = the step tool names)
      k = 1  tool_describe(names), but only when each step name is an exact entry of a
             "matches" list in the search RESULT (nothing is guessed)
      k = 2.. tool_call for each step; then the final text
If a tool is not offered, the answer is the text `MOCK-MISSING ...`, recorded as kind "missing".
Usage: mock_model.py --script FILE --port-file PATH --record-dir DIR
Files: <record-dir>/requests.jsonl (one summary line per request), <record-dir>/req-NNN.json.
"""
import argparse
import json
import os
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

LOCK = threading.Lock()
STATE = {"n": 0}
CONF = {}


def tool_names(body):
    out = []
    for item in body.get("tools") or []:
        if isinstance(item, dict):
            fn = item.get("function") if isinstance(item.get("function"), dict) else item
            out.append(fn.get("name", ""))
    return out


def tool_texts(msgs):
    texts = []
    for msg in msgs:
        if msg.get("role") in ("tool", "function"):
            content = msg.get("content")
            if isinstance(content, list):
                content = "".join(p.get("text", "") for p in content if isinstance(p, dict))
            texts.append(content if isinstance(content, str) else json.dumps(content))
    return texts


def search_matches(texts):
    """Every name in a "matches" list of a tool_search result."""
    found = set()
    for text in texts:
        try:
            value = json.loads(text)
        except ValueError:
            continue
        for result in value.get("results", []) if isinstance(value, dict) else []:
            for name in result.get("matches", []) if isinstance(result, dict) else []:
                if isinstance(name, str):
                    found.add(name)
    return found


def direct_name(tools, short):
    return next((t for t in tools if t == short or t.endswith("__" + short)), None)


def decide(body):
    steps, final = CONF["steps"], CONF["final"]
    msgs = body.get("messages") or []
    tools = tool_names(body)
    texts = tool_texts(msgs)
    k = len(texts)
    if not tools:
        return {"kind": "aux", "text": "mock title"}
    direct = [direct_name(tools, s["tool"]) for s in steps]
    if all(direct):
        if k >= len(steps):
            return {"kind": "final", "text": final}
        return {"kind": "call", "name": direct[k], "args": steps[k]["args"], "step": k, "mode": "direct"}
    if {"tool_search", "tool_describe", "tool_call"} <= set(tools):
        names = [s["tool"] for s in steps]
        if k == 0:
            return {"kind": "call", "name": "tool_search", "args": {"queries": names}, "step": "search", "mode": "deferred"}
        missing = [n for n in names if n not in search_matches(texts[:1])]
        if missing:
            return {"kind": "missing", "text": "MOCK-MISSING %s in the search result" % missing, "mode": "deferred"}
        if k == 1:
            return {"kind": "call", "name": "tool_describe", "args": {"names": names}, "step": "describe", "mode": "deferred"}
        if k >= 2 + len(steps):
            return {"kind": "final", "text": final}
        step = steps[k - 2]
        return {"kind": "call", "name": "tool_call", "args": {"calls": [{"name": step["tool"], "arguments": step["args"]}]},
                "step": k - 2, "mode": "deferred", "inner": step["tool"]}
    absent = [s["tool"] for s, d in zip(steps, direct) if d is None]
    return {"kind": "missing", "text": "MOCK-MISSING %s" % absent}


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, format, *args):  # noqa: A002  keep stderr quiet
        return None

    def _send(self, code, payload):
        data = json.dumps(payload).encode()
        self.send_response(code)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self):
        if self.path.rstrip("/").endswith("/models"):
            self._send(200, {"object": "list", "data": [{"id": "mock-model", "object": "model", "created": 0,
                                                         "owned_by": "mock", "context_length": 200000}]})
        else:
            self._send(404, {"error": "not found"})

    def do_POST(self):
        length = int(self.headers.get("Content-Length") or 0)
        raw = self.rfile.read(length) if length else b""
        try:
            body = json.loads(raw or b"{}")
        except ValueError:
            self._send(400, {"error": "bad json"})
            return
        if not self.path.rstrip("/").endswith("/chat/completions"):
            self._send(404, {"error": "unsupported path " + self.path})
            return
        decision = decide(body)
        with LOCK:
            STATE["n"] += 1
            index = STATE["n"]
        msgs = body.get("messages") or []
        texts = tool_texts(msgs)
        with open(os.path.join(CONF["record"], "req-%03d.json" % index), "w", encoding="utf-8") as handle:
            json.dump(body, handle, indent=1, ensure_ascii=False)
        summary = {"i": index, "kind": decision["kind"], "stream": bool(body.get("stream")), "n_messages": len(msgs),
                   "n_tool_msgs": len(texts), "n_tools_offered": len(body.get("tools") or []),
                   "decision": {k: v for k, v in decision.items() if k != "text"},
                   "last_tool_result": texts[-1] if texts else None}
        with LOCK, open(os.path.join(CONF["record"], "requests.jsonl"), "a", encoding="utf-8") as handle:
            handle.write(json.dumps(summary, ensure_ascii=False) + "\n")
        self.respond(body, decision, index)

    def respond(self, body, decision, index):
        cid, model = "chatcmpl-mock-%d" % index, body.get("model") or "mock-model"
        usage = {"prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15}
        call = None
        if decision["kind"] == "call":
            call = {"id": "call_%d" % index, "type": "function",
                    "function": {"name": decision["name"], "arguments": json.dumps(decision["args"])}}
            msg, finish = {"role": "assistant", "content": None, "tool_calls": [call]}, "tool_calls"
        else:
            msg, finish = {"role": "assistant", "content": decision["text"]}, "stop"
        if not body.get("stream"):
            self._send(200, {"id": cid, "object": "chat.completion", "created": 0, "model": model,
                             "choices": [{"index": 0, "message": msg, "finish_reason": finish}], "usage": usage})
            return
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Cache-Control", "no-cache")
        self.send_header("Transfer-Encoding", "chunked")
        self.end_headers()

        def chunk(delta, fin=None, extra=None):
            payload = {"id": cid, "object": "chat.completion.chunk", "created": 0, "model": model,
                       "choices": [{"index": 0, "delta": delta, "finish_reason": fin}]}
            payload.update(extra or {})
            data = ("data: " + json.dumps(payload) + "\n\n").encode()
            self.wfile.write(("%x\r\n" % len(data)).encode() + data + b"\r\n")
            self.wfile.flush()

        if call:
            chunk({"role": "assistant", "content": None, "tool_calls": [
                {"index": 0, "id": call["id"], "type": "function", "function": {"name": decision["name"], "arguments": ""}}]})
            chunk({"tool_calls": [{"index": 0, "function": {"arguments": call["function"]["arguments"]}}]})
        else:
            chunk({"role": "assistant", "content": ""})
            chunk({"content": decision["text"]})
        chunk({}, finish, {"usage": usage})
        data = b"data: [DONE]\n\n"
        self.wfile.write(("%x\r\n" % len(data)).encode() + data + b"\r\n0\r\n\r\n")
        self.wfile.flush()


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--script", required=True)
    parser.add_argument("--port-file", required=True)
    parser.add_argument("--record-dir", required=True)
    args = parser.parse_args()
    with open(args.script, encoding="utf-8") as handle:
        CONF.update(json.load(handle))
    CONF["record"] = args.record_dir
    os.makedirs(args.record_dir, exist_ok=True)
    server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    with open(args.port_file, "w", encoding="utf-8") as handle:
        handle.write(str(server.server_address[1]))
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        pass


if __name__ == "__main__":
    sys.exit(main())
