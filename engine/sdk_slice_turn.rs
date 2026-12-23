//! One real Mercury turn with an installed SDK plugin and a stand-in model on the loopback.
//!
//! This file is not part of the code branch. Copy it to `crates/engine/tests/` to repeat the turn.
//! It drives the turn only. `assess_turns.py` reads what the model got and what the plugin did.
//!
//!   SLICE_PROFILE    an empty folder for the Mercury profile
//!   SLICE_PLUGIN     the plugin folder
//!   SLICE_MODEL_URL  the base URL of the stand-in model
//!   SLICE_CANCEL_ON  optional: cancel the turn when this file exists
use mercury_engine::plugins::{CatalogEntry, Installed, PluginProvenance, PluginSource};
use mercury_engine::{Config, Event, Session};
use std::{fs, path::PathBuf, time::Duration};
use tokio_util::sync::CancellationToken;

fn path(name: &str) -> PathBuf {
    PathBuf::from(std::env::var_os(name).unwrap_or_else(|| panic!("{name} is required")))
}

/// Record the plugin as an installed and approved package, with its real content hashes.
fn install(root: &std::path::Path, plugin: &std::path::Path) {
    let name = plugin.file_name().unwrap().to_string_lossy().into_owned();
    let checkout = root.join("plugins").join(&name);
    fs::create_dir_all(&checkout).unwrap();
    for file in ["__init__.py", "plugin.yaml"] {
        fs::copy(plugin.join(file), checkout.join(file)).unwrap();
    }
    let pin = PluginSource::from_catalog(&CatalogEntry {
        repo: format!("https://example.test/{name}"),
        sha: "f".repeat(40),
        ..Default::default()
    })
    .unwrap();
    let generation = "generation-0000000000000001";
    let packages = root.join("plugin-data").join(&name).join("python-package-generations").join(generation);
    fs::create_dir_all(&packages).unwrap();
    let record = Installed {
        name,
        sha: pin.commit.clone(),
        enabled: true,
        servers: vec!["python".into()],
        python_package_generation: Some(generation.into()),
        provenance: Some(PluginProvenance::capture(pin, &checkout, &[], Some(&packages)).unwrap()),
        ..Default::default()
    };
    fs::write(root.join("plugins/installed.json"), serde_json::to_vec(&[record]).unwrap()).unwrap();
}

#[tokio::test]
async fn sdk_slice_turn() {
    let root = path("SLICE_PROFILE");
    install(&root, &path("SLICE_PLUGIN"));
    let mut session = Session::open(&root).unwrap();
    let config = Config {
        base_url: std::env::var("SLICE_MODEL_URL").unwrap(),
        model: "mock-model".into(),
        api_key: "not-a-credential".into(),
        ..Default::default()
    };
    let (sender, receiver) = async_channel::unbounded::<Event>();
    let events = tokio::spawn(async move {
        let mut text = String::new();
        while let Ok(event) = receiver.recv().await {
            match event {
                Event::Text(part) => text.push_str(&part),
                Event::Warning(warning) => println!("TURN warning {warning}"),
                Event::Approval { answer, .. } => answer.send(true).await.unwrap(),
                Event::Clarification { answer, .. } => answer.send(String::new()).await.unwrap(),
                _ => {}
            }
        }
        text
    });
    let cancel = CancellationToken::new();
    if let Some(marker) = std::env::var_os("SLICE_CANCEL_ON").map(PathBuf::from) {
        let cancel = cancel.clone();
        tokio::spawn(async move {
            while !marker.exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            cancel.cancel();
        });
    }
    let turn = session.turn(config, "Use the plugin's tool.".into(), sender, cancel);
    match tokio::time::timeout(Duration::from_secs(120), turn).await.unwrap() {
        Ok(()) => println!("TURN ended"),
        Err(error) => println!("TURN error {error:#}"),
    }
    println!("TURN text {}", events.await.unwrap());
    // A chat stays open after a stopped turn. The engine tells the plugin host then.
    if std::env::var_os("SLICE_CANCEL_ON").is_some() {
        tokio::time::sleep(Duration::from_secs(3)).await;
    }
    drop(session);
}
