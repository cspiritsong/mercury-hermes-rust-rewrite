"""One interface over the three hosts: Mercury's plugin host, the Hermes loader and `TestHost`.

Each backend gives raw observations. Nothing is normalised here.

Environment:
  HERMES_SOURCE  a checkout of the pinned Hermes agent (read only)
  HOST_BIN       mercury-python-host, built with `--features sdk-lab`
"""
import concurrent.futures
import importlib.util
import json
import os
import pathlib
import queue
import shutil
import subprocess
import sys
import threading
import time

SOURCE = pathlib.Path(os.environ["HERMES_SOURCE"])


def attempt(function):
    """The value, or the error as data."""
    try:
        return function()
    except Exception as error:
        return {"raised": type(error).__name__, "message": str(error)}


def wait_for(path, seconds=10):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        if path.exists():
            return
        time.sleep(0.01)
    raise TimeoutError(f"{path.name} did not appear")


class Mercury:
    """`mercury-python-host serve <plugin>`: the real process and its JSON-RPC protocol."""

    name = "mercury"

    def __init__(self, plugin_dir, home):
        env = os.environ | {"HERMES_HOME": str(home), "HOME": str(home),
                            "SDK_TOOLS_PATH": str(SOURCE / "hermes_sdk/tools.py")}
        home.mkdir(parents=True, exist_ok=True)
        self.errors = (home / "host.stderr").open("w")
        self.process = subprocess.Popen([os.environ["HOST_BIN"], "serve", str(plugin_dir)], stdin=subprocess.PIPE,
                                        stdout=subprocess.PIPE, stderr=self.errors, text=True, env=env)
        self.replies = queue.Queue()
        threading.Thread(target=self._read, daemon=True).start()
        self.count = 0
        self.initialized = self.request("initialize", {})
        self.description = self.request("hermes/describe", {})

    def _read(self):
        for line in self.process.stdout:
            self.replies.put(json.loads(line))
        self.replies.put({"ended": True})

    def send(self, message):
        if self.process.poll() is not None:
            raise RuntimeError("the host process has ended")
        self.process.stdin.write(json.dumps({"jsonrpc": "2.0"} | message) + "\n")
        self.process.stdin.flush()

    def reply(self):
        message = self.replies.get(timeout=30)
        if message.get("id") != self.count:
            raise RuntimeError(f"unexpected reply: {message}")
        if "error" in message:
            raise RuntimeError(message["error"]["message"])
        return message["result"]

    def request(self, method, params):
        self.count += 1
        self.send({"id": self.count, "method": method, "params": params})
        return self.reply()

    def tools(self):
        return {tool["name"]: {"description": tool["description"], "parameters": tool["inputSchema"]}
                for tool in self.request("tools/list", {})["tools"]}

    def _call(self, name, arguments, identity):
        params = {"name": name, "arguments": arguments}
        if "task_id" in identity:
            params["task_id"] = identity["task_id"]
        if "session_id" in identity:
            params["context"] = {"session_id": identity["session_id"]}
        return params

    def call(self, name, arguments, **identity):
        """The text of the result. The MCP envelope around it is Mercury's for every plugin tool."""
        return self.request("tools/call", self._call(name, arguments, identity))["content"][0]["text"]

    def guard(self, name, arguments, **identity):
        kwargs = {"tool_name": name, "args": arguments} | identity
        return self.request("hermes/hook", {"name": "pre_tool_call", "kwargs": kwargs})["results"]

    def cancel(self, name, arguments, started):
        self.count += 1
        self.send({"id": self.count, "method": "tools/call", "params": self._call(name, arguments, {})})
        wait_for(started)
        self.send({"method": "notifications/cancelled", "params": {"requestId": self.count}})
        return self.reply()["content"][0]["text"]

    def close(self):
        self.request("hermes/unload", {})
        self.process.stdin.close()
        code = self.process.wait(timeout=10)
        self.errors.close()
        return {"clean": code == 0}


class Hermes:
    """The plugin manager, the tool registry and the pre-call directive of the pinned Hermes agent."""

    name = "hermes"

    def __init__(self, plugin_dir, home):
        (home / "plugins").mkdir(parents=True, exist_ok=True)
        self.plugin = plugin_dir.name
        shutil.copytree(plugin_dir, home / "plugins" / self.plugin, dirs_exist_ok=True)
        (home / "config.yaml").write_text(f"plugins:\n  enabled: [{self.plugin}]\n  disabled: []\n")
        os.environ |= {"HERMES_HOME": str(home), "HOME": str(home)}
        sys.path.insert(0, str(SOURCE))
        from hermes_cli import plugins
        from tools.context import set_interrupt
        from tools.registry import registry
        plugins.discover_plugins()
        self.manager = plugins.get_plugin_manager()
        self.directive = plugins.get_pre_tool_call_directive
        self.registry, self.set_interrupt = registry, set_interrupt
        self.description = [entry for entry in self.manager.list_plugins() if entry["name"] == self.plugin]
        if not self.description or self.description[0].get("error"):
            raise RuntimeError(f"Hermes did not load the plugin: {self.description}")
        module = next(m for n, m in sys.modules.items()
                      if getattr(m, "__file__", None) == str(home / "plugins" / self.plugin / "__init__.py"))
        self.names = {tool.name for tool in module.plugin.tools}

    def tools(self):
        found = [entry["function"] for entry in self.registry.get_definitions(self.names, quiet=True)]
        return {entry["name"]: {key: entry[key] for key in ("description", "parameters")}
                for entry in found if entry["name"] in self.names}

    def call(self, name, arguments, **identity):
        return self.registry.dispatch(name, arguments, **identity)

    def guard(self, name, arguments, **identity):
        action, message = self.directive(name, arguments, **identity)
        return [] if action is None else [{"action": action, "message": message}]

    def cancel(self, name, arguments, started):
        """Interrupt the tool's thread, which is what a user's Stop does."""
        with concurrent.futures.ThreadPoolExecutor(max_workers=1) as pool:
            thread = queue.Queue()

            def run():
                thread.put(threading.get_ident())
                return self.call(name, arguments)

            running = pool.submit(run)
            ident = thread.get(timeout=5)
            wait_for(started)
            self.set_interrupt(True, ident)
            try:
                return running.result(timeout=10)
            finally:
                self.set_interrupt(False, ident)

    def close(self):
        unloaded = self.manager.unload(self.plugin)
        return {"clean": bool(unloaded) and not self.tools()}


class TestHost:
    """`hermes_sdk.testing.TestHost`. It has no loader, does not enforce a guard and cannot cancel."""

    name = "testhost"

    def __init__(self, plugin_dir, home):
        home.mkdir(parents=True, exist_ok=True)
        sys.path.insert(0, str(SOURCE))
        from hermes_sdk import testing
        spec = importlib.util.spec_from_file_location("plugin_under_test", plugin_dir / "__init__.py",
                                                      submodule_search_locations=[str(plugin_dir)])
        module = importlib.util.module_from_spec(spec)
        sys.modules[spec.name] = module
        spec.loader.exec_module(module)
        self.plugin = module.plugin
        self.host = testing.TestHost(self.plugin, plugin_id=plugin_dir.name)
        self.host.__enter__()
        self.description = None

    def tools(self):
        return {tool.name: tool.schema for tool in self.plugin.tools if self.host.is_tool_available(tool.name)}

    def call(self, name, arguments, **identity):
        from hermes_sdk import ToolError
        value = self.host.call_tool(name, arguments, task_id=identity.get("task_id"))
        if isinstance(value, ToolError):
            value = {"error": value.message, **value.details}
        return value if isinstance(value, str) else json.dumps(value, ensure_ascii=False)

    def guard(self, name, arguments, **identity):
        answers = self.host.fire_hook("pre_tool_call", {"tool_name": name, "args": arguments} | identity)
        return [answer for answer in answers if answer is not None]

    def cancel(self, name, arguments, started):
        return self.call(name, arguments)

    def close(self):
        self.host.dispose()
        return {"clean": self.host.disposed}


BACKENDS = {backend.name: backend for backend in (Hermes, TestHost, Mercury)}
