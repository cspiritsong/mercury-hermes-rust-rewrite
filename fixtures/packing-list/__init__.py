"""Packing list: Keep a packing list for each trip."""

import json
from typing import Annotated

from pydantic import Field

from hermes_sdk import Plugin, ToolCall, ToolError

plugin = Plugin()


def _items(ctx: ToolCall) -> list[str]:
    path = ctx.services.data_dir / "items.json"
    return json.loads(path.read_text(encoding="utf-8")) if path.exists() else []


@plugin.tool
def packing_list_add(
    ctx: ToolCall, item: Annotated[str, Field(description="What to add", min_length=1, max_length=200)]
) -> dict[str, object] | ToolError:
    """Add one item to the saved list. Use it when the user asks to remember an item."""
    items = _items(ctx)
    if item in items:
        return ToolError("That item is already on the list", {"item": item})
    items.append(item)
    folder = ctx.services.data_dir
    folder.mkdir(parents=True, exist_ok=True)  # Hermes does not create it
    (folder / "items.json").write_text(json.dumps(items), encoding="utf-8")
    return {"added": item, "count": len(items)}


@plugin.tool
def packing_list_show(ctx: ToolCall) -> dict[str, object]:
    """Show every saved item."""
    return {"items": _items(ctx)}
