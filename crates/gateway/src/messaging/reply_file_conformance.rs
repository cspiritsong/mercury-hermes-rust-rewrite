use super::*;
use mercury_engine::plugins::{CatalogEntry, Installed, PluginProvenance, PluginSource};

async fn fixture(
    root: &Path,
    model: &Model,
    tools: bool,
    attachments: bool,
) -> (RunningGateway, Driver, Ingress, std::path::PathBuf) {
    let mut push = Driver::new(Transport::Push, "reply-files", true);
    push.fixture.capabilities.attachments = attachments;
    let mut access = policy();
    access.direct_tools = tools;
    let gateway = model.gateway(root, vec![push.config(access)]).await;
    let ingress = push.ready().await;
    push.push(dm("start", "files", "hello")).await;
    push.sent().await.finish(confirmed("hello"));
    let state = status(&gateway, |s| {
        input(s, "start").is_some_and(|row| row["stage"] == "done" || row["state"] == "done")
    })
    .await;
    let session = input(&state, "start").unwrap()["session"].as_str().unwrap();
    let workspace = gateway
        .shared
        .library
        .session(session)
        .unwrap()
        .directory
        .join("workspace");
    fs::create_dir_all(&workspace).unwrap();
    (gateway, push, ingress, workspace)
}

async fn respond(model: &Model, push: &Driver, text: &str) -> Sent {
    model.set_waiting_reply(text);
    model.release_waiting_turn();
    assert_eq!(
        push.push(dm("request", "files", "steer wait"))
            .await
            .disposition,
        Disposition::Accepted
    );
    push.sent().await
}

fn stored(ingress: &Ingress) -> Vec<Vec<u8>> {
    ingress
        .store
        .read(|tx| {
            let mut stmt = tx.prepare("SELECT bytes FROM messaging_media WHERE connection=?1")?;
            Ok(stmt
                .query_map([&ingress.connection], |row| row.get(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .unwrap()
}

fn message(sent: &Sent) -> &Message {
    let DeliveryBody::Reply(message) = &sent.attempt.payload.body else {
        panic!("expected a reply")
    };
    message
}

#[tokio::test]
async fn outbound_policy_stages_only_approved_bytes_and_retries_the_same_snapshot() {
    let root = TempDir::new().unwrap();
    let model = Model::new().await;
    let (gateway, push, ingress, workspace) = fixture(root.path(), &model, true, true).await;
    fs::create_dir(workspace.join("generated")).unwrap();
    for (path, data) in [
        (".env.local", "protected fixture"),
        (".gitignore", "draft*.txt"),
        (".hermesignore", "private/"),
        ("draft-1.txt", "ignored fixture"),
        ("wrong.png", "unsupported file"),
        ("artifact.bin", "unknown format"),
        ("notes.md", "password=harmless-sample"),
        ("generated/table.csv", "time,total\n1,25"),
    ] {
        fs::write(workspace.join(path), data).unwrap();
    }
    let sent = respond(&model,&push,"Here is the table.\nMEDIA:.env.local\nMEDIA:draft-1.txt\nMEDIA:wrong.png\nMEDIA:artifact.bin\nMEDIA:notes.md\nMEDIA:generated/table.csv\nEnd of report.").await;
    assert_eq!(
        message(&sent).text,
        "Here is the table.\nEnd of report.\nOne or more reply files could not be sent."
    );
    assert_eq!(message(&sent).attachments.len(), 1);
    let file = message(&sent).attachments[0].clone();
    assert_eq!(file.name(), "table.csv");
    let approved = b"time,total\n1,25";
    assert_eq!(
        ingress.reply_artifact(&sent.attempt, &file).await.unwrap(),
        approved
    );
    assert_eq!(stored(&ingress), [approved.to_vec()]);
    let delivery = sent.attempt.delivery_id.clone();
    let outbox: String = ingress
        .store
        .read(|tx| {
            Ok(tx.query_row(
                "SELECT intent FROM messaging_deliveries WHERE id=?1",
                [&delivery],
                |row| row.get(0),
            )?)
        })
        .unwrap();
    assert!(outbox.contains("table.csv"));
    for private in [
        ".env.local",
        "draft-1.txt",
        "wrong.png",
        "artifact.bin",
        "notes.md",
        "generated/",
        "harmless-sample",
        "MEDIA:",
        "protected fixture",
        "ignored fixture",
        "unsupported file",
        "unknown format",
    ] {
        assert!(!outbox.contains(private));
    }
    fs::write(workspace.join("generated/table.csv"), b"changed").unwrap();
    fs::write(workspace.join(".hermesignore"), "*.csv").unwrap();
    sent.finish(DeliveryResult::Retryable {
        after: Duration::from_millis(50),
        scope: RetryScope::Destination,
    });
    let retry = push.sent().await;
    assert_eq!(retry.attempt.delivery_id, delivery);
    assert_eq!(retry.attempt.attempt, 2);
    assert_eq!(message(&retry).attachments, [file.clone()]);
    assert_eq!(
        ingress.reply_artifact(&retry.attempt, &file).await.unwrap(),
        approved
    );
    assert_eq!(stored(&ingress), [approved.to_vec()]);
    retry.finish(confirmed("file-accepted"));
    gateway.shutdown().await.unwrap();
}

#[tokio::test]
async fn outbound_file_limit_and_the_connection_capability_still_apply() {
    for (tools, attachments, expected) in [(false, true, 0), (true, false, 0), (true, true, 8)] {
        let root = TempDir::new().unwrap();
        let model = Model::new().await;
        let (gateway, push, ingress, workspace) =
            fixture(root.path(), &model, tools, attachments).await;
        let mut answer = String::new();
        for i in 0..9 {
            fs::write(
                workspace.join(format!("report-{i}.txt")),
                format!("output {i}"),
            )
            .unwrap();
            answer.push_str(&format!("MEDIA:report-{i}.txt\n"));
        }
        let sent = respond(&model, &push, &answer).await;
        assert_eq!(
            message(&sent).text,
            "One or more reply files could not be sent."
        );
        assert_eq!(message(&sent).attachments.len(), expected);
        assert_eq!(stored(&ingress).len(), expected);
        sent.finish(confirmed("refused"));
        gateway.shutdown().await.unwrap();
    }
}

#[tokio::test]
async fn only_the_reincluded_csv_reaches_storage_outbox_and_delivery() {
    for wildcard in ["*", "**"] {
        let root = TempDir::new().unwrap();
        let model = Model::new().await;
        let (gateway, push, ingress, workspace) = fixture(root.path(), &model, true, true).await;
        for dir in ["reports", "shared"] {
            fs::create_dir(workspace.join(dir)).unwrap();
        }
        fs::write(
            workspace.join(".gitignore"),
            format!("reports/\n!reports/{wildcard}\nshared/{wildcard}\n!shared/summary.csv\n"),
        )
        .unwrap();
        let approved = b"total\n25";
        fs::write(workspace.join("reports/draft.csv"), b"draft\n10").unwrap();
        fs::write(workspace.join("shared/summary.csv"), approved).unwrap();
        fs::write(workspace.join("shared/other.csv"), b"other\n5").unwrap();
        let sent = respond(
            &model,
            &push,
            "MEDIA:reports/draft.csv\nMEDIA:shared/summary.csv\nMEDIA:shared/other.csv",
        )
        .await;
        let files = &message(&sent).attachments;
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].name(), "summary.csv");
        assert_eq!(
            ingress
                .reply_artifact(&sent.attempt, &files[0])
                .await
                .unwrap(),
            approved
        );
        assert_eq!(stored(&ingress), [approved.to_vec()]);
        let outbox: String = ingress
            .store
            .read(|tx| {
                Ok(tx.query_row(
                    "SELECT intent FROM messaging_deliveries WHERE id=?1",
                    [&sent.attempt.delivery_id],
                    |row| row.get(0),
                )?)
            })
            .unwrap();
        assert!(outbox.contains("summary.csv"));
        assert!(!outbox.contains("draft.csv") && !outbox.contains("other.csv"));
        sent.finish(confirmed("summary"));
        gateway.shutdown().await.unwrap();
    }
}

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

/// A channel with room tools for direct messages and no interactive prompts. Its turns are
/// unattended for the gateway, so a reply may be silent, while the chat still gets the warning.
async fn quiet_channel(root: &Path, model: &Model, account: &str) -> (RunningGateway, Driver) {
    install_old_plugin(root);
    let mut push = Driver::new(Transport::Push, account, false);
    push.fixture.capabilities.interactive_prompts = false;
    let mut access = policy();
    access.direct_tools = true;
    let gateway = model.gateway(root, vec![push.config(access)]).await;
    push.ready().await;
    (gateway, push)
}

/// The next message gets a reply that leads with the warning, and the one after it does not.
async fn warned_once_from_here(gateway: &RunningGateway, push: &Driver) {
    push.push(dm("next", "a", "hello")).await;
    let sent = push.sent().await;
    let warned = reply(&sent.attempt);
    assert!(warned.starts_with("The plugin \"Old fixture\" is off:"), "{warned}");
    assert_eq!(warned.matches("Old fixture").count(), 1, "{warned}");
    assert!(warned.ends_with("\n\nanswer hello"), "{warned}");
    status(gateway, |state| input(state, "next").is_some_and(|row| row["state"] == "done")).await;
    push.push(dm("last", "a", "again")).await;
    assert_eq!(reply(&push.sent().await.attempt), "answer again");
}

/// How many warning events a desktop that watches the conversation of this input has seen.
async fn warning_events(gateway: &RunningGateway, id: &str) -> usize {
    let state = status(gateway, |state| input(state, id).is_some()).await;
    let session = gateway.shared.session(input(&state, id).unwrap()["session"].as_str().unwrap()).await.unwrap();
    lock(&session.view).replay.iter().filter(|event| event["type"] == "message.warning").count()
}

#[tokio::test]
async fn a_silent_turn_sends_no_plugin_warning_and_the_next_reply_has_it() {
    // One silent turn, two silent turns, and a blank answer, which is no reply either.
    for silent in [&["[SILENT]"][..], &["`[SILENT]`", "[SILENT]"], &[" \n "]] {
        let root = TempDir::new().unwrap();
        let model = Model::new().await;
        let (gateway, push) = quiet_channel(root.path(), &model, "silent-turns").await;
        for (turn, answer) in silent.iter().enumerate() {
            let id = format!("silent-{turn}");
            model.set_waiting_reply(answer);
            model.release_waiting_turn();
            push.push(dm(&id, "a", "steer wait")).await;
            let state = status(&gateway, |state| input(state, &id).is_some_and(|row| row["state"] == "done")).await;
            assert_eq!(input(&state, &id).unwrap()["reason"], "no_final_reply", "{answer}: {state}");
        }
        assert!(push.sent.try_recv().is_err(), "a silent turn sends nothing");
        warned_once_from_here(&gateway, &push).await;
        assert_eq!(warning_events(&gateway, "last").await, 1, "the desktop event is not repeated");
        gateway.shutdown().await.unwrap();
    }
}

#[tokio::test]
async fn an_interrupted_turn_sends_no_plugin_warning_and_the_next_reply_has_it() {
    let root = TempDir::new().unwrap();
    let model = Model::new().await;
    let (gateway, push) = quiet_channel(root.path(), &model, "interrupted-turn").await;
    push.push(dm("stopped", "a", "hold")).await;
    wait_for_model(&model, "hold").await;
    let generation = active_generation(&gateway, "stopped").await;
    push.push(control("stop", "a", Control::Interrupt { execution_generation: generation })).await;
    status(&gateway, |state| input(state, "stopped").is_some_and(|row| row["state"] == "done")).await;
    assert!(push.sent.try_recv().is_err(), "an interrupted turn sends nothing");
    warned_once_from_here(&gateway, &push).await;
    gateway.shutdown().await.unwrap();
}

/// A reply that is only a file is a reply: the warning is its text.
#[tokio::test]
async fn a_reply_with_only_a_file_carries_the_plugin_warning_of_a_silent_turn() {
    let root = TempDir::new().unwrap();
    let model = Model::new().await;
    let (gateway, push) = quiet_channel(root.path(), &model, "file-reply").await;
    model.set_waiting_reply("[SILENT]");
    model.release_waiting_turn();
    push.push(dm("silent", "a", "steer wait")).await;
    let state = status(&gateway, |state| input(state, "silent").is_some_and(|row| row["state"] == "done")).await;
    let session = input(&state, "silent").unwrap()["session"].as_str().unwrap().to_owned();
    let workspace = gateway.shared.library.session(&session).unwrap().directory.join("workspace");
    fs::create_dir_all(&workspace).unwrap();
    fs::write(workspace.join("report.txt"), "total 25").unwrap();
    model.set_waiting_reply("MEDIA:report.txt");
    model.release_waiting_turn();
    push.push(dm("file", "a", "steer wait")).await;
    let sent = push.sent().await;
    assert!(reply(&sent.attempt).starts_with("The plugin \"Old fixture\" is off:"), "{}", reply(&sent.attempt));
    assert!(!reply(&sent.attempt).contains('\n'), "{}", reply(&sent.attempt));
    assert_eq!(message(&sent).attachments.len(), 1);
    gateway.shutdown().await.unwrap();
}

/// No command binds a channel to a group chat today, so this builds that binding by hand. It holds
/// one rule: the warning comes from the engine that ran the turn, which in a group chat is the
/// member's engine. A channel runs only the first turn of a round, so there is one reply to read.
#[tokio::test]
async fn a_channel_reply_from_a_group_member_says_that_its_plugin_is_off() {
    let root = TempDir::new().unwrap();
    let model = Model::new().await;
    let push = Driver::new(Transport::Push, "group-old-packages", false);
    let connection = store::key("connection", &("fixture", "group-old-packages")).unwrap();
    let event = dm("one", "a", "hello");
    let route = store::Route::new(&connection, event.room.clone(), None).unwrap();

    let setup = model.gateway(root.path(), vec![]).await;
    let library = &setup.shared.library;
    let bots = ["Ada", "Bo"].map(|name| library.create_bot(name, "", "", "").unwrap().name);
    install_old_plugin(&library.bot_profile(&bots[0]).unwrap());
    let registrations = bots.map(|name| library.bot_registration(&name).unwrap());
    let group = library.create_registered_group("Room", &registrations).unwrap();
    let chat = library.group_chat(&group.id).unwrap();
    let db = store::Store::open(root.path()).unwrap();
    let candidate = store::Candidate { event, decision: Ok(route.clone()), protection: None };
    db.intake(&connection, 0, vec![candidate], None).unwrap().unwrap();
    let key = store::key("channel-session", &(&route.id, route.revision)).unwrap();
    Settings { source: "channel".into(), channel_route: Some(route.id.clone()), creation_key: Some(key), ..Default::default() }
        .save(&chat.directory)
        .unwrap();
    db.bind(&route, &chat.id).unwrap();
    setup.shutdown().await.unwrap();

    let mut access = policy();
    access.direct_tools = true;
    let gateway = model.gateway(root.path(), vec![push.config(access)]).await;
    push.ready().await;
    let first = reply(&push.sent().await.attempt).to_owned();
    assert!(first.starts_with("The plugin \"Old fixture\" is off:"), "{first}");
    assert_eq!(first.matches("Old fixture").count(), 1, "{first}");
    assert!(first.contains("\n\nanswer hello"), "{first}");
    gateway.shutdown().await.unwrap();
}
