"""Edge cases for the tool path and the guard path. The same source runs on every host."""
import json
from typing import Literal

from hermes_sdk import HookContext, Plugin, ToolCall, ToolError
from hermes_sdk.actions import RequestApproval, ToolBlock
from hermes_sdk.hooks import tool
from hermes_sdk.snapshots import ToolProposed

plugin = Plugin()

Kind = Literal["dict", "text", "list", "none", "number", "nan", "object", "raise", "long_error", "identity", "session"]


@plugin.tool(summary="Edge cases", emoji="*", toolset="edge")
def edge_probe(ctx: ToolCall, kind: Kind, text: str = "", count: int = 1, guard: str = ""):
    """Return one kind of value."""
    if kind == "dict":
        return {"text": text, "count": count}
    if kind == "text":
        return text
    if kind == "list":
        return [text, count]
    if kind == "none":
        return None
    if kind == "number":
        return count
    if kind == "nan":
        return {"value": float("nan")}
    if kind == "object":
        return {"value": object}
    if kind == "raise":
        raise RuntimeError("the tool failed")
    if kind == "long_error":
        return ToolError("x" * 3000, {"kind": "long"})
    if kind == "session":
        return {"cwd_type": type(ctx.session.cwd).__name__}
    return {"session_id": ctx.session_id, "task_id": ctx.task_id, "interrupted": ctx.interrupted}


@plugin.tool(available=lambda: False)
def edge_hidden(ctx: ToolCall):
    """Never listed."""
    return None


@plugin.on(tool.before_call)
def edge_guard(ctx: HookContext, event: ToolProposed):
    action = event.args.get("guard")
    if action == "facts":
        facts = {
            "plugin_id": ctx.plugin_id,
            "tool_name": event.tool_name,
            "args": event.args,
            "task_id": event.task_id,
            "session_id": event.session_id,
            "tool_call_id": event.tool_call_id,
            "turn_id": event.turn_id,
            "present": sorted(event.present),
            "empty_ids": sorted(event.empty_ids),
            "type": type(event).__name__,
        }
        return ToolBlock(json.dumps(facts, sort_keys=True))
    if action == "approve":
        return RequestApproval("please check", "edge-rule")
    if action == "approve_plain":
        return RequestApproval()
    if action == "raise":
        raise RuntimeError("the guard failed")
    if action == "empty":
        return ToolBlock("")
    if action == "wrong":
        return {"action": "block", "message": "a plain mapping"}
    return None
