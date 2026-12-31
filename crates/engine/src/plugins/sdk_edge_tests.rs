//! Where the engine refuses a plugin that its host loaded: the message for a tool name, and the plugin's cleanup.
use super::*;
use std::time::Duration;

/// `mark` adds a word to the file `marks` in the data folder of the plugin.
const MARKS: &str = "import os, time\ndef mark(word):\n    with open(os.path.join(os.environ['PLUGIN_DATA'], 'marks'), 'a') as out: out.write(word + ' ')\n";

/// A legacy plugin with one tool. `register` leaves a mark and adds a cleanup, then runs `line`.
fn kit(tool: &str, cleanup: &str, line: &str) -> String {
    format!("{MARKS}def end():\n    {cleanup}\ndef register(ctx):\n    mark('setup')\n    ctx.on_unload(end)\n    ctx.register_tool('{tool}', 'kit', {{}}, lambda arguments, **_: 'RAN')\n    {line}\n")
}

fn marks(root: &Path, id: &str) -> String {
    fs::read_to_string(root.join("plugin-data").join(id).join("marks")).unwrap_or_default()
}

fn too_long(name: &str, length: usize) -> String {
    format!("MCP tool name \"{name}\" is too long: {length} characters with its prefix, and the limit is 64")
}

/// The prefix `mcp_fit__` has 9 characters, so a name of 55 is the longest that fits.
#[tokio::test]
async fn a_tool_name_of_55_letters_runs_and_56_get_a_message_with_the_limit() {
    let fixture = tempfile::tempdir().unwrap();
    let (root, sources, runtime) = with_agent(fixture.path());
    let (fits, over, huge) = ("a".repeat(55), "a".repeat(56), "a".repeat(5000));
    for (id, name) in [("big", &over), ("far", &huge), ("fit", &fits)] {
        install(&root, &sources, id, id, "", &kit(name, "pass", "pass"), false);
    }
    let issues: Vec<_> = runtime.inventory().await.into_iter().map(|status| (status.id, status.issue)).collect();
    // A very long name is cut in the message. The length is that of the whole name.
    assert_eq!(issues, [
        ("big".to_owned(), Some(too_long(&over, 65))),
        ("far".to_owned(), Some(too_long(&huge[..128], 5009))),
        ("fit".to_owned(), None),
    ]);
    ProfileSettings::update(&root, json!({"approval_mode": "off"}).as_object().unwrap()).unwrap();
    let work = fixture.path().join("work");
    fs::create_dir_all(&work).unwrap();
    let (model, config) = model().await;
    let mut session = Session::open_for_profile(&fixture.path().join("chat"), Some(&work), &root).unwrap();
    session.set_plugin_runtime(Arc::clone(&runtime));
    let called: &'static str = Box::leak(format!("mcp_fit__{fits}").into_boxed_str());
    model.calls.lock().unwrap().push((called, "{}".into()));
    let (_, offered) = turn(&mut session, &model, &config, Default::default()).await;
    assert!(offered.iter().any(|name| name == called), "{offered:?}");
    assert!(!offered.iter().any(|name| name.ends_with(&over)), "{offered:?}");
    let result = model.requests.lock().unwrap().last().unwrap()["messages"].as_array().unwrap().last().unwrap()["content"].clone();
    assert!(result.as_str().unwrap().contains("RAN"), "{result}");
}

/// A name with a letter that the model cannot take gets the message without the name, also when it is too long. So no
/// line break or other such letter of a server gets into a message.
#[tokio::test]
async fn a_tool_name_with_a_bad_letter_is_not_put_in_the_message() {
    let home = tempfile::tempdir().unwrap();
    for name in [String::new(), "line\nbreak".to_owned(), "a\u{f1}adir".to_owned(), "a b".repeat(30)] {
        let tools = json!({"tools": [{"name": name, "inputSchema": {"type": "object"}}]});
        let client = crate::mcp::ClientMcp {
            name: "docs".into(),
            fingerprint: "fixture".into(),
            active: Arc::new(|| true),
            send: Arc::new(move |_, _| {
                let tools = tools.clone();
                Box::pin(async move { Ok(tools) })
            }),
        };
        let error = client.connect(home.path()).await.err().unwrap();
        assert_eq!(error.to_string(), "MCP tool name cannot be exposed to this model", "{name:?}");
    }
}

/// The host loads the plugin, and the engine then refuses its tool name.
#[tokio::test]
async fn cleanup_runs_one_time_when_the_engine_refuses_a_start() {
    let fixture = tempfile::tempdir().unwrap();
    let (root, sources, runtime) = with_agent(fixture.path());
    install(&root, &sources, "big", "Big", "", &kit(&"a".repeat(56), "mark('cleanup')", "pass"), false);
    install(&root, &sources, "fit", "Fit", "", &kit("act", "mark('cleanup')", "pass"), false);
    for _ in 0..2 {
        assert!(runtime.inventory().await.remove(0).issue.is_some());
        assert_eq!(marks(&root, "big"), "setup cleanup ");
        assert_eq!(marks(&root, "fit"), "setup ", "a plugin that is on keeps running");
    }
    runtime.unload().await;
    assert_eq!(marks(&root, "big"), "setup cleanup ");
    assert_eq!(marks(&root, "fit"), "setup cleanup ");
}

/// The host runs the cleanup itself when `register` fails. The engine's request to unload must not run it again.
#[tokio::test]
async fn cleanup_runs_one_time_after_a_failed_register() {
    let fixture = tempfile::tempdir().unwrap();
    let (root, sources, runtime) = with_agent(fixture.path());
    install(&root, &sources, "big", "Big", "", &kit("act", "mark('cleanup')", "raise ValueError"), false);
    assert!(runtime.inventory().await.remove(0).issue.is_some());
    runtime.unload().await;
    assert_eq!(marks(&root, "big"), "setup cleanup ");
}

/// The cleanup gets the same three seconds as at an unload. Then the host is stopped, and the message is the same.
#[tokio::test]
async fn a_cleanup_that_hangs_does_not_hold_a_refused_start() {
    let fixture = tempfile::tempdir().unwrap();
    let (root, sources, runtime) = with_agent(fixture.path());
    let over = "a".repeat(56);
    install(&root, &sources, "big", "Big", "", &kit(&over, "mark('starts'); time.sleep(600); mark('ends')", "pass"), false);
    let status = tokio::time::timeout(Duration::from_secs(30), runtime.inventory()).await
        .expect("the refused start waits for the cleanup").remove(0);
    assert_eq!(status.issue, Some(too_long(&over, 65)));
    assert_eq!(marks(&root, "big"), "setup starts ");
}
