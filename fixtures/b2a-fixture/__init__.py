"""Frozen B2a fixture: the same source on every host and implementation."""
from __future__ import annotations

import os
import time
from pathlib import Path
from typing import Annotated, Literal
from pydantic import Field
from hermes_sdk import Plugin, ToolCall, ToolError, ToolParams
from hermes_sdk.actions import ToolBlock
from hermes_sdk.hooks import tool
from hermes_sdk.invocation import HookContext
from hermes_sdk.snapshots import ToolProposed

plugin = Plugin()


class Inputs(ToolParams):
    value: Annotated[int, Field(description="An integer to double")]
    mode: Literal["double", "wait", "error"] = "double"


def mark(name):
    folder = Path(os.environ["B2A_MARKERS"])
    folder.mkdir(parents=True, exist_ok=True)
    with (folder / name).open("a") as stream:
        stream.write("1\n")


@plugin.setup
def ready(ctx):
    mark("setup")
    def cleanup():
        mark("cleanup")
    return cleanup


@plugin.tool
def b2a_probe(ctx: ToolCall, inputs: Inputs):
    if inputs.mode == "error":
        return ToolError("fixture error", {"kind": "expected"})
    if inputs.mode == "wait":
        mark("started")
        deadline = time.monotonic() + 5
        while not ctx.interrupted and time.monotonic() < deadline:
            time.sleep(0.01)
        return {"interrupted": ctx.interrupted}
    mark("invoked")
    return {"answer": inputs.value * 2}


@plugin.on(tool.before_call)
def guard(ctx: HookContext, event: ToolProposed):
    value = event.args.get("value", 0)
    if event.tool_name == "b2a_probe" and isinstance(value, int) and value < 0:
        return ToolBlock("negative values blocked")
    return None


def worker_probe():
    from hermes_sdk.services import Services
    return [isinstance(plugin, Plugin), len(plugin.tools), len(plugin.subscriptions), Services.__module__]
