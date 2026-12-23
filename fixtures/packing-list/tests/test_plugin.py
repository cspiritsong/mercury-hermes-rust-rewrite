"""Offline tests: hermes_sdk.testing needs no profile, no network and no running Hermes."""

import importlib.util
import sys
from pathlib import Path

import pytest

pytest.importorskip("hermes_sdk")
from hermes_sdk.testing import TestHost

ROOT = Path(__file__).resolve().parents[1]


@pytest.fixture
def host():
    spec = importlib.util.spec_from_file_location("packing_list", ROOT / "__init__.py", submodule_search_locations=[str(ROOT)])
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module  # so relative imports of your other files work
    spec.loader.exec_module(module)
    with TestHost(module.plugin) as running:
        yield running


def test_added_items_are_saved(host):
    assert host.call_tool("packing_list_show", {}) == {"items": []}
    assert host.call_tool("packing_list_add", {"item": "passport"}) == {"added": "passport", "count": 1}
    assert host.call_tool("packing_list_show", {}) == {"items": ["passport"]}


def test_a_duplicate_is_reported_to_the_model(host):
    host.call_tool("packing_list_add", {"item": "passport"})
    refused = host.call_tool("packing_list_add", {"item": "passport"})
    assert refused.message == "That item is already on the list"
