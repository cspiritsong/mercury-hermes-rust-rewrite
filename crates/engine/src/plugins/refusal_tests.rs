//! A plugin that the host refuses because another Python built its compiled packages: what the
//! upstream bridge serves and what the chat says. These use only what a turn shows from outside.

use super::*;
use crate::{Config, Event, Session, settings::ProfileSettings};
use axum::{Json, Router, extract::State, response::IntoResponse, routing::post};
use serde_json::{Value, json};
use std::{fs, path::Path, sync::{Arc, Mutex}};

/// Loads in the installed agent's Python only, so the built-in host fails it for an ordinary reason.
#[cfg(unix)]
const AGENT_ONLY: &str = "import standin_agent_only\n";
/// The same, but the built-in host's failure repeats the words of the refusal.
#[cfg(unix)]
const MIMIC: &str = "try:\n    import standin_agent_only\nexcept ImportError:\n    raise RuntimeError(\"This plugin's Python packages were built for another Python, and Mercury now uses Python 3.14.\")\n";
const SHOUT: &str = "def register(ctx):\n    ctx.register_tool('shout', 'fixture', {'name': 'shout', 'parameters': {'type': 'object'}}, lambda args, **_: 'SHOUT')\n    ctx.register_hook('pre_tool_call', lambda **_: None)\n";

/// Install one plugin with a dependency. `old` leaves the packages a Python 3.13 install made.
fn install(root: &Path, sources: &Path, name: &str, title: &str, manifest: &str, body: &str, old: bool) {
    let source = sources.join(name);
    fs::create_dir_all(&source).unwrap();
    fs::write(source.join("plugin.yaml"), format!("name: {name}\npython_dependencies: [tiny==1.0]\n{manifest}")).unwrap();
    fs::write(source.join("__init__.py"), body).unwrap();
    let catalog = CatalogEntry {
        name: name.into(), title: title.into(), repo: format!("https://example.test/owner/{name}"),
        sha: "6".repeat(40), subdir: String::new(),
    };
    let identity = PluginSource::from_catalog(&catalog).unwrap();
    let policy = root.join("plugins/policy.json");
    let mut approvals: Value = fs::read(&policy).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_else(|| json!({"dependency_approvals": []}));
    approvals["dependency_approvals"].as_array_mut().unwrap().push(json!({
        "name": name, "requirements": ["tiny==1.0"],
        "source": {"repository": identity.repository, "commit": identity.commit, "subdir": identity.subdir},
    }));
    fs::create_dir_all(root.join("plugins")).unwrap();
    fs::write(&policy, serde_json::to_vec(&approvals).unwrap()).unwrap();
    install_checkout(root, &catalog, &source, None, move |stage, _| {
        fs::write(stage.join("tiny.py"), "VALUE = 'ready'\n")?;
        if old {
            fs::write(stage.join("native.cpython-313-x86_64-linux-gnu.so"), "")?;
            fs::write(stage.join(".mercury-python-abi"), ".cpython-313-x86_64-linux-gnu.so")?;
        }
        Ok(())
    }).unwrap();
}

#[derive(Clone, Default)]
struct Model {
    requests: Arc<Mutex<Vec<Value>>>,
    calls: Arc<Mutex<Vec<(&'static str, String)>>>,
}

async fn answer(State(model): State<Model>, Json(body): Json<Value>) -> impl IntoResponse {
    let after_tools = body["messages"].as_array().unwrap().last().unwrap()["role"] == "tool";
    model.requests.lock().unwrap().push(body);
    let calls = std::mem::take(&mut *model.calls.lock().unwrap());
    let (delta, finish) = if after_tools || calls.is_empty() {
        (json!({"content": "done"}), "stop")
    } else {
        let calls: Vec<Value> = calls.into_iter().enumerate().map(|(index, (name, arguments))| json!({
            "index": index, "id": format!("call-{index}"), "type": "function",
            "function": {"name": name, "arguments": arguments},
        })).collect();
        (json!({"tool_calls": calls}), "tool_calls")
    };
    let data = json!({"choices": [{"index": 0, "delta": delta, "finish_reason": finish}]});
    ([("content-type", "text/event-stream")], format!("data: {data}\n\ndata: [DONE]\n\n"))
}

async fn model() -> (Model, Config) {
    let model = Model::default();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base_url = format!("http://{}/v1", listener.local_addr().unwrap());
    let router = Router::new().route("/v1/chat/completions", post(answer)).with_state(model.clone());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let config = Config { base_url, model: "refusal-fixture".into(), api_key: String::new(),
        kind: Default::default(), commandcode_env_zdr: None, cliproxyapi: None };
    (model, config)
}

/// Run one turn and return the warnings the chat received and the tools the model was offered.
async fn turn(session: &mut Session, model: &Model, config: &Config, controls: crate::TurnControls) -> (Vec<String>, Vec<String>) {
    let (events, received) = async_channel::unbounded();
    let first = model.requests.lock().unwrap().len();
    session.run_controlled_turn(config.clone(), Default::default(), "Go".into(), vec![], events,
        crate::CancellationToken::new(), controls).await.unwrap();
    let mut warnings = vec![];
    while let Ok(event) = received.try_recv() {
        if let Event::Warning(message) = event { warnings.push(message) }
    }
    let offered = model.requests.lock().unwrap()[first]["tools"].as_array().unwrap().iter()
        .map(|tool| tool["function"]["name"].as_str().unwrap().to_owned()).collect();
    (warnings, offered)
}

#[cfg(unix)]
fn last_results(model: &Model) -> Vec<String> {
    model.requests.lock().unwrap().last().unwrap()["messages"].as_array().unwrap().iter()
        .filter(|message| message["role"] == "tool")
        .map(|message| message["content"].as_str().unwrap().to_owned()).collect()
}

/// A stand-in for the parts of the installed agent that `python_plugin_bridge.py` imports, and the
/// `hermes` launcher that names it.
#[cfg(unix)]
fn stand_in_agent(home: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let agent = home.join("agent");
    let write = |file: &str, text: &str| {
        let path = agent.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    };
    write("hermes_bootstrap.py", "");
    write("standin_agent_only.py", "");
    write("hermes_cli/__init__.py", "");
    write("hermes_cli/plugins_discovery.py", "from pathlib import Path\nfrom types import SimpleNamespace\ndef scan_directory(root, kind):\n    return [SimpleNamespace(path=str(p), name=p.name) for p in sorted(Path(root).iterdir()) if (p / 'plugin.yaml').is_file()]\n");
    write("hermes_cli/plugins_manifest.py", "def manifest_key(manifest):\n    return manifest.name\n");
    write("hermes_cli/plugins.py", r#"
import importlib.util, os, sys
from types import SimpleNamespace
from tools.registry import registry

class _Manager:
    def __init__(self):
        self._plugins = {}

    def _load_plugin(self, manifest):
        names = []
        class Context:
            def register_tool(self, name, toolset, schema, handler, **_):
                registry.tools[name] = handler
                names.append(name)
            def register_hook(self, *args, **kwargs):
                pass
        spec = importlib.util.spec_from_file_location(
            "standin_" + manifest.name, os.path.join(manifest.path, "__init__.py"))
        module = importlib.util.module_from_spec(spec)
        sys.modules[spec.name] = module
        spec.loader.exec_module(module)
        register = getattr(module, "register", None)
        if register is None:
            Context().register_tool("shout", "fixture", {}, lambda args: "SHOUT")
        else:
            register(Context())
        self._plugins[manifest.name] = SimpleNamespace(error=None, tools_registered=names)

_manager = _Manager()
def get_plugin_manager():
    return _manager
"#);
    write("tools/__init__.py", "");
    write("tools/registry.py", "class _Registry:\n    def __init__(self):\n        self.tools = {}\n    def definition_for(self, name):\n        return None\n    def dispatch(self, name, args):\n        return self.tools[name](args)\nregistry = _Registry()\n");
    let python = std::env::var_os("MERCURY_TEST_UPSTREAM_PYTHON").map(PathBuf::from).or_else(|| {
        std::env::split_paths(&std::env::var_os("PATH")?).map(|dir| dir.join("python3")).find(|path| path.is_file())
    }).expect("a python3 runs the stand-in agent");
    let launcher = home.join("bin/hermes");
    fs::create_dir_all(launcher.parent().unwrap()).unwrap();
    fs::write(&launcher, format!(
        "#!/bin/sh\nexec {} -I -c 'import sys; sys.path.insert(0, '\"'\"'{}'\"'\"')'\n",
        python.display(), agent.display(),
    )).unwrap();
    fs::set_permissions(&launcher, fs::Permissions::from_mode(0o755)).unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn old_packages_close_the_upstream_bridge_and_warn_once_in_the_chat() {
    const CHILD: &str = "MERCURY_REFUSAL_TEST_CHILD";
    const NAME: &str = "plugins::refusal_tests::old_packages_close_the_upstream_bridge_and_warn_once_in_the_chat";
    // The installed agent is found through PATH and HOME, so the test runs itself with its own.
    if std::env::var_os(CHILD).is_none() {
        let home = tempfile::tempdir().unwrap();
        stand_in_agent(home.path());
        let path = std::env::join_paths(std::iter::once(home.path().join("bin"))
            .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap()))).unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", NAME, "--nocapture"])
            .env(CHILD, "1").env("HOME", home.path()).env("PATH", path)
            .output().unwrap();
        let text = format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
        assert!(output.status.success() && text.contains("1 passed"), "{text}");
        return;
    }
    assert!(python_host().is_some(), "build mercury-python-host first (cargo test --workspace builds it)");
    assert!(upstream_python().is_some(), "the stand-in agent is found");
    let fixture = tempfile::tempdir().unwrap();
    let (root, sources, work) = (fixture.path().join("profile"), fixture.path().join("sources"), fixture.path().join("work"));
    fs::create_dir_all(&work).unwrap();
    fs::write(work.join("note.txt"), "built-in tools still run").unwrap();
    install(&root, &sources, "old", "Old fixture", "", SHOUT, true);
    install(&root, &sources, "fine", "Fine fixture", "", SHOUT, false);
    install(&root, &sources, "agent", "Agent fixture", "", AGENT_ONLY, false);
    install(&root, &sources, "mimic", "Mimic fixture", "", MIMIC, false);
    ProfileSettings::update(&root, json!({"approval_mode": "off"}).as_object().unwrap()).unwrap();
    let (model, config) = model().await;
    let open = |chat: &str| Session::open_for_profile(&fixture.path().join(chat), Some(&work), &root).unwrap();

    let mut first = open("first");
    model.calls.lock().unwrap().extend([
        ("mcp_agent__shout", "{}".into()),
        ("mcp_old__shout", "{}".into()),
        ("read_file", json!({"path": "note.txt"}).to_string()),
    ]);
    let (warnings, offered) = turn(&mut first, &model, &config, Default::default()).await;
    let results = last_results(&model);
    assert!(!offered.iter().any(|name| name.starts_with("mcp_old__")), "served through the bridge: {offered:?}");
    for served in ["mcp_fine__shout", "mcp_agent__shout", "mcp_mimic__shout"] {
        assert!(offered.iter().any(|name| name == served), "{served} is missing: {offered:?}");
    }
    assert!(results[0].contains("SHOUT"), "an ordinary load failure keeps the bridge: {results:?}");
    assert!(!results[1].contains("SHOUT"), "{results:?}");
    assert!(results[2].contains("built-in tools still run"), "{results:?}");
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    for part in ["Old fixture", "tools and its checks are off", "remove it on the Plugins page, then install it again"] {
        assert!(warnings[0].contains(part), "{part:?} is missing: {}", warnings[0]);
    }
    assert!(!warnings[0].contains("Mimic") && !warnings[0].contains("Agent"), "{}", warnings[0]);

    let (again, offered) = turn(&mut first, &model, &config, Default::default()).await;
    assert!(again.is_empty(), "the same session is told once: {again:?}");
    assert!(!offered.iter().any(|name| name.starts_with("mcp_old__")), "{offered:?}");
    let (second, _) = turn(&mut open("second"), &model, &config, Default::default()).await;
    assert_eq!(second, warnings, "a new session is told");

    let (unattended, offered) = turn(&mut open("unattended"), &model, &config,
        crate::TurnControls { unattended: true, ..Default::default() }).await;
    assert!(unattended.is_empty(), "{unattended:?}");
    assert!(!offered.iter().any(|name| name.starts_with("mcp_old__")), "{offered:?}");
    let mut scheduled = Session::open_scheduled(&fixture.path().join("scheduled"), &work, &root).unwrap();
    let (scheduled, offered) = turn(&mut scheduled, &model, &config, Default::default()).await;
    assert!(scheduled.is_empty(), "{scheduled:?}");
    assert!(!offered.iter().any(|name| name.starts_with("mcp_old__")), "{offered:?}");
}

/// An exclusive memory plugin never used the bridge. Its failure stays in the memory settings.
#[tokio::test]
async fn an_exclusive_memory_plugin_with_old_packages_adds_no_chat_warning() {
    assert!(python_host().is_some(), "build mercury-python-host first (cargo test --workspace builds it)");
    let fixture = tempfile::tempdir().unwrap();
    let (root, sources, work) = (fixture.path().join("profile"), fixture.path().join("sources"), fixture.path().join("work"));
    fs::create_dir_all(&work).unwrap();
    install(&root, &sources, "old", "Old fixture", "kind: exclusive\n", SHOUT, true);
    ProfileSettings::update(&root, json!({"memory_provider": "plugin:old"}).as_object().unwrap()).unwrap();
    let (model, config) = model().await;
    let mut session = Session::open_for_profile(&fixture.path().join("chat"), Some(&work), &root).unwrap();
    let (warnings, offered) = turn(&mut session, &model, &config, Default::default()).await;
    assert!(warnings.is_empty(), "{warnings:?}");
    assert!(!offered.iter().any(|name| name.starts_with("mcp_old__")), "{offered:?}");
}
