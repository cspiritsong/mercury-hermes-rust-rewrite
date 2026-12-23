"""One real Hermes agent turn with an SDK plugin that the Hermes loader loaded, and a stand-in model.

  hermes_turn.py    with the same SLICE_* variables as `sdk_slice_turn.rs`, and HERMES_SOURCE
"""
import os
import pathlib
import shutil
import sys
import threading
import time

home = pathlib.Path(os.environ["SLICE_PROFILE"])
plugin = pathlib.Path(os.environ["SLICE_PLUGIN"])
(home / "plugins").mkdir(parents=True, exist_ok=True)
shutil.copytree(plugin, home / "plugins" / plugin.name, dirs_exist_ok=True)
(home / "config.yaml").write_text(
    f"model:\n  provider: custom\n  base_url: {os.environ['SLICE_MODEL_URL']}\n  default: mock-model\n"
    f"  api_key: not-a-credential\nplugins:\n  enabled: [{plugin.name}]\n  disabled: []\n")
os.environ |= {"HERMES_HOME": str(home), "HOME": str(home)}
sys.path.insert(0, os.environ["HERMES_SOURCE"])

from hermes_cli.plugins import discover_plugins, get_plugin_manager  # noqa: E402
from run_agent import AIAgent  # noqa: E402

discover_plugins()
agent = AIAgent(base_url=os.environ["SLICE_MODEL_URL"], api_key="not-a-credential", provider="custom",
                model="mock-model", max_iterations=8, quiet_mode=True, skip_context_files=True, skip_memory=True,
                skip_background_review=True)
marker = os.environ.get("SLICE_CANCEL_ON")
if marker:
    def stop():
        while not pathlib.Path(marker).exists():
            time.sleep(0.01)
        agent.interrupt()
    threading.Thread(target=stop, daemon=True).start()
answer = agent.run_conversation("Use the plugin's tool.")
print("TURN text", answer.get("final_response"))
print("TURN interrupted", answer.get("interrupted"))
print("TURN unloaded", get_plugin_manager().unload(plugin.name))
sys.stdout.flush()
os._exit(0)
