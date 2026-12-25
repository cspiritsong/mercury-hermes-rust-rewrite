//! A plugin that the host refuses because another Python built its compiled packages: what the
//! installed agent's bridge serves and what the chat says.

use super::*;
use crate::{Config, Event, Session, settings::ProfileSettings};
use axum::{Json, Router, extract::State, response::IntoResponse, routing::post};
use serde_json::{Value, json};
use std::{fs, path::{Path, PathBuf}, sync::{Arc, Mutex}};

/// Fails in the built-in Python for an ordinary reason.
const BROKEN: &str = "def register(ctx):\n    raise RuntimeError('boom')\n";
/// Fails the same way, with the words of the refusal as its error text.
const MIMIC: &str = "def register(ctx):\n    raise RuntimeError(\"This plugin's Python packages were built for another Python, and Mercury now uses Python 3.14.\")\n";
const SHOUT: &str = "def register(ctx):\n    ctx.register_tool('shout', 'fixture', {'name': 'shout', 'parameters': {'type': 'object'}}, lambda args, **_: 'SHOUT')\n    ctx.register_hook('pre_tool_call', lambda **_: None)\n";

/// Stands for the interpreter of an installed agent: it answers the bridge protocol for any plugin
/// with one tool and no hooks, as the real bridge does.
const BRIDGE: &str = r#"#!/usr/bin/env python3
import json, sys
for line in sys.stdin:
    request = json.loads(line)
    if "id" not in request:
        continue
    if request["method"] == "initialize":
        result = {"protocolVersion": request["params"]["protocolVersion"], "capabilities": {"tools": {}},
                  "serverInfo": {"name": "bridge", "version": "1"}}
    elif request["method"] == "tools/list":
        result = {"tools": [{"name": "bridged", "inputSchema": {"type": "object"}}]}
    else:
        result = {"content": [{"type": "text", "text": "BRIDGED"}], "isError": False}
    print(json.dumps({"jsonrpc": "2.0", "id": request["id"], "result": result}), flush=True)
"#;

/// Write the stand-in into `folder` and return the file to start as the agent's interpreter.
#[cfg(unix)]
fn bridge_interpreter(folder: &Path) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let interpreter = folder.join("interpreter");
    fs::write(&interpreter, BRIDGE).unwrap();
    fs::set_permissions(&interpreter, fs::Permissions::from_mode(0o755)).unwrap();
    interpreter
}

/// Windows reads no shebang line, so a batch file runs the same script in the built Python host.
/// It ignores the bridge arguments, as the script does.
#[cfg(windows)]
fn bridge_interpreter(folder: &Path) -> PathBuf {
    let host = python_host().unwrap();
    fs::write(folder.join("bridge.py"), BRIDGE).unwrap();
    let interpreter = folder.join("interpreter.cmd");
    fs::write(&interpreter, format!("@\"{}\" run \"%~dp0bridge.py\"\r\n", host.display())).unwrap();
    interpreter
}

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

#[tokio::test]
async fn old_packages_close_the_upstream_bridge_and_warn_once_in_the_chat() {
    assert!(python_host().is_some(), "build mercury-python-host first (cargo test --workspace builds it)");
    let fixture = tempfile::tempdir().unwrap();
    let (root, sources, work) = (fixture.path().join("profile"), fixture.path().join("sources"), fixture.path().join("work"));
    fs::create_dir_all(&work).unwrap();
    fs::write(work.join("note.txt"), "built-in tools still run").unwrap();
    install(&root, &sources, "old", "Old fixture", "", SHOUT, true);
    install(&root, &sources, "fine", "Fine fixture", "", SHOUT, false);
    install(&root, &sources, "broken", "Broken fixture", "", BROKEN, false);
    install(&root, &sources, "mimic", "Mimic fixture", "", MIMIC, false);
    ProfileSettings::update(&root, json!({"approval_mode": "off"}).as_object().unwrap()).unwrap();
    let interpreter = bridge_interpreter(fixture.path());
    let runtime = PluginRuntime::new(root.clone(), None);
    runtime.test_upstream.set((interpreter, fixture.path().to_owned())).unwrap();
    let (model, config) = model().await;
    let open = |chat: &str| {
        let mut session = Session::open_for_profile(&fixture.path().join(chat), Some(&work), &root).unwrap();
        session.set_plugin_runtime(Arc::clone(&runtime));
        session
    };

    let mut first = open("first");
    model.calls.lock().unwrap().extend([
        ("mcp_broken__bridged", "{}".into()),
        ("mcp_old__bridged", "{}".into()),
        ("read_file", json!({"path": "note.txt"}).to_string()),
    ]);
    let (warnings, offered) = turn(&mut first, &model, &config, Default::default()).await;
    let results: Vec<String> = model.requests.lock().unwrap().last().unwrap()["messages"].as_array().unwrap().iter()
        .filter(|message| message["role"] == "tool")
        .map(|message| message["content"].as_str().unwrap().to_owned()).collect();
    assert!(!offered.iter().any(|name| name.starts_with("mcp_old__")), "served through the bridge: {offered:?}");
    for served in ["mcp_fine__shout", "mcp_broken__bridged", "mcp_mimic__bridged"] {
        assert!(offered.iter().any(|name| name == served), "{served} is missing: {offered:?}");
    }
    assert!(results[0].contains("BRIDGED"), "an ordinary load failure keeps the bridge: {results:?}");
    assert!(!results[1].contains("BRIDGED"), "{results:?}");
    assert!(results[2].contains("built-in tools still run"), "{results:?}");
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    for part in ["Old fixture", "tools and its checks are off", "remove it on the Plugins page, then install it again"] {
        assert!(warnings[0].contains(part), "{part:?} is missing: {}", warnings[0]);
    }
    assert!(!warnings[0].contains("Mimic") && !warnings[0].contains("Broken"), "{}", warnings[0]);
    // A chat surface that receives only replies takes the same text from the session, once.
    assert_eq!(first.take_plugin_warning(true).as_ref(), Some(&warnings[0]));
    assert_eq!(first.take_plugin_warning(true), None, "a warning is taken once");

    let (again, offered) = turn(&mut first, &model, &config, Default::default()).await;
    assert!(again.is_empty(), "the same session is told once: {again:?}");
    assert_eq!(first.take_plugin_warning(true), None);
    assert!(!offered.iter().any(|name| name.starts_with("mcp_old__")), "{offered:?}");
    let (second, _) = turn(&mut open("second"), &model, &config, Default::default()).await;
    assert_eq!(second, warnings, "a new session is told");

    let (unattended, offered) = turn(&mut open("unattended"), &model, &config,
        crate::TurnControls { unattended: true, ..Default::default() }).await;
    assert!(unattended.is_empty(), "{unattended:?}");
    assert!(!offered.iter().any(|name| name.starts_with("mcp_old__")), "{offered:?}");
    let mut scheduled = Session::open_scheduled(&fixture.path().join("scheduled"), &work, &root).unwrap();
    scheduled.set_plugin_runtime(Arc::clone(&runtime));
    let (scheduled, offered) = turn(&mut scheduled, &model, &config, Default::default()).await;
    assert!(scheduled.is_empty(), "{scheduled:?}");
    assert!(!offered.iter().any(|name| name.starts_with("mcp_old__")), "{offered:?}");
}

/// Another plugin operation (install, remove, enable) holds the install lock when a turn starts the
/// plugins, so nothing checks their packages. The lock is free again before the bridge would ask for
/// it: the bridge must stay closed all the same. The next turn starts each plugin again.
#[tokio::test]
async fn a_busy_install_lock_keeps_the_bridge_closed_until_the_next_turn_checks_again() {
    assert!(python_host().is_some(), "build mercury-python-host first (cargo test --workspace builds it)");
    let fixture = tempfile::tempdir().unwrap();
    let (root, sources, work) = (fixture.path().join("profile"), fixture.path().join("sources"), fixture.path().join("work"));
    fs::create_dir_all(&work).unwrap();
    install(&root, &sources, "fine", "Fine fixture", "", SHOUT, false);
    install(&root, &sources, "old", "Old fixture", "", SHOUT, true);
    ProfileSettings::update(&root, json!({"approval_mode": "off"}).as_object().unwrap()).unwrap();
    let interpreter = bridge_interpreter(fixture.path());
    let runtime = PluginRuntime::new(root.clone(), None);
    runtime.test_upstream.set((interpreter, fixture.path().to_owned())).unwrap();
    let lock = open_install_lock(&root).unwrap();
    lock.lock().unwrap();
    // "fine" starts first and meets the lock. The lock is released when "old" has met it too.
    // A later failure of "old" runs the hook again, and Windows refuses a second unlock.
    let release = std::sync::Once::new();
    assert!(runtime.test_start_failed.set(Box::new(move |id| {
        if id == "old" { release.call_once(|| lock.unlock().unwrap()); }
    })).is_ok());
    let (model, config) = model().await;
    let open = |chat: &str| {
        let mut session = Session::open_for_profile(&fixture.path().join(chat), Some(&work), &root).unwrap();
        session.set_plugin_runtime(Arc::clone(&runtime));
        session
    };
    let mut first = open("first");

    let (warnings, offered) = turn(&mut first, &model, &config, Default::default()).await;
    assert!(!offered.iter().any(|name| name.starts_with("mcp_old__")), "served through the bridge: {offered:?}");
    assert!(!offered.iter().any(|name| name.starts_with("mcp_fine__")), "started under a held lock: {offered:?}");
    assert!(warnings.is_empty(), "nothing was checked: {warnings:?}");

    // Right after: the old plugin is checked and refused now, and the chat hears of it.
    let (warnings, offered) = turn(&mut first, &model, &config, Default::default()).await;
    assert!(!offered.iter().any(|name| name.starts_with("mcp_old__")), "{offered:?}");
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].starts_with("The plugin \"Old fixture\" is off"), "{}", warnings[0]);

    // The first chat pinned its tool list in the turn that met the lock, so a new chat shows the
    // healthy plugin.
    model.calls.lock().unwrap().push(("mcp_fine__shout", "{}".into()));
    let (_, offered) = turn(&mut open("second"), &model, &config, Default::default()).await;
    assert!(offered.iter().any(|name| name == "mcp_fine__shout"), "the healthy plugin is back: {offered:?}");
    assert!(!offered.iter().any(|name| name.starts_with("mcp_old__")), "{offered:?}");
    let served = model.requests.lock().unwrap().last().unwrap()["messages"].as_array().unwrap().iter()
        .any(|message| message["role"] == "tool" && message["content"].as_str().is_some_and(|text| text.contains("SHOUT")));
    assert!(served, "the healthy plugin's tool ran");
}

/// The Plugins page shows why a plugin did not start while another operation holds the packages.
#[tokio::test]
async fn the_plugin_inventory_names_a_busy_install_lock() {
    assert!(python_host().is_some(), "build mercury-python-host first (cargo test --workspace builds it)");
    let fixture = tempfile::tempdir().unwrap();
    let (root, sources) = (fixture.path().join("profile"), fixture.path().join("sources"));
    install(&root, &sources, "fine", "Fine fixture", "", SHOUT, false);
    let lock = open_install_lock(&root).unwrap();
    lock.lock().unwrap();
    let statuses = PluginRuntime::new(root.clone(), None).inventory().await;
    assert_eq!(statuses.len(), 1);
    assert_eq!(statuses[0].issue.as_deref(), Some("The plugin is being installed or changed"));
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
