//! A channel chat is told when a plugin is off because another Python built its packages.

use super::*;
use mercury_engine::plugins::{CatalogEntry, Installed, PluginProvenance, PluginSource};
use std::{fs, path::Path};

/// An installed plugin whose compiled packages a Python 3.13 install left behind.
fn install_old_plugin(root: &Path) {
    let plugin = root.join("plugins/old");
    fs::create_dir_all(&plugin).unwrap();
    fs::write(plugin.join("plugin.yaml"), "name: old\nversion: 1.0.0\n").unwrap();
    fs::write(plugin.join("__init__.py"), "def register(ctx):\n    ctx.register_hook('pre_tool_call', lambda **_: None)\n").unwrap();
    let generation = "generation-0000000000000000";
    let packages = root.join("plugin-data/old/python-package-generations").join(generation);
    fs::create_dir_all(&packages).unwrap();
    fs::write(packages.join("native.cpython-313-x86_64-linux-gnu.so"), "").unwrap();
    let source = PluginSource::from_catalog(&CatalogEntry {
        repo: "https://example.test/fixtures/plugins".into(), sha: "f".repeat(40), ..Default::default()
    }).unwrap();
    let record = Installed {
        name: "old".into(), title: "Old fixture".into(), version: "1.0.0".into(), sha: source.commit.clone(),
        enabled: true, servers: vec!["python".into()], python_package_generation: Some(generation.into()),
        provenance: Some(PluginProvenance::capture(source, &plugin, &[], Some(&packages)).unwrap()),
        ..Default::default()
    };
    fs::write(root.join("plugins/installed.json"), serde_json::to_vec(&[record]).unwrap()).unwrap();
}

#[tokio::test]
async fn a_channel_reply_says_once_that_a_plugin_with_old_packages_is_off() {
    let root = TempDir::new().unwrap();
    install_old_plugin(root.path());
    let model = Model::new().await;
    let push = Driver::new(Transport::Push, "old-packages", false);
    let mut access = policy();
    access.direct_tools = true;
    let gateway = model.gateway(root.path(), vec![push.config(access)]).await;
    push.ready().await;

    push.push(dm("one", "a", "hello")).await;
    let first = reply(&push.sent().await.attempt).to_owned();
    for part in ["Old fixture", "tools and its checks are off", "install it again"] {
        assert!(first.contains(part), "{part:?} is missing: {first}");
    }
    assert!(first.ends_with("\n\nanswer hello"), "{first}");
    status(&gateway, |state| input(state, "one").is_some_and(|row| row["state"] == "done")).await;

    push.push(dm("two", "a", "again")).await;
    assert_eq!(reply(&push.sent().await.attempt), "answer again");
    let state = status(&gateway, |state| input(state, "two").is_some_and(|row| row["state"] == "done")).await;

    // A desktop that watches this conversation gets the same line as a warning event.
    let session = gateway.shared.session(input(&state, "two").unwrap()["session"].as_str().unwrap()).await.unwrap();
    let warnings: Vec<String> = lock(&session.view).replay.iter()
        .filter(|event| event["type"] == "message.warning")
        .map(|event| event["payload"]["message"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(first.starts_with(&warnings[0]), "{warnings:?}");
    gateway.shutdown().await.unwrap();
}
