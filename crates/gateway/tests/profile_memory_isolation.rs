//! Two profiles in one `gateway host` process, each with the Reliquary memory plugin and a
//! `register(ctx)` plugin. Each chat must keep to its own profile and project: at first, after a
//! session switch, with turns in flight together, and after the process restarts.
//!
//! | Case | What must be true                                  | Checked by               |
//! |------|----------------------------------------------------|--------------------------|
//! | C1   | A turn is captured into the REL of its place       | `World::remember`        |
//! | C2   | `memory_query` returns the fact of that place      | `World::recall`          |
//! | C3   | The Archive search follows the chat or the project | `World::check_archive`   |
//! | C4   | The `register(ctx)` plugin sees its own scope      | `World::check_plugin`    |
//! | C5   | The scope follows a session switch                 | `World::check_switches`  |
//! | C6   | The scope holds with turns in flight together      | `World::check_together`  |
//! | C7   | A graceful restart keeps scopes, facts and state   | `World::check_restarted` |
//! | C8   | A killed process keeps them too                    | `World::check_restarted` |
//! | C9   | The ids of one profile do nothing in the other     | `World::check_refusals`  |
//! | C10  | No model server gets data of the other profile     | `check_provider_traffic` |
#![cfg(feature = "reliquary")]

use anyhow::{Context, Result, bail, ensure};
use axum::{
    Extension, Json, Router,
    extract::State,
    http::{HeaderMap, StatusCode, header},
    response::IntoResponse,
    routing::post,
};
use mercury_engine::{
    Config,
    credentials::EndpointStore,
    plugins::{CatalogEntry, Installed, PluginProvenance, PluginSource},
    settings::ProfileSettings,
};
use mercury_gateway::{
    client::{ClientMessage, ClientOptions, GatewayClient},
    owner,
};
use mercury_library::{Library, Project};
use mercury_reliquary_plugin::{
    EmbeddingNormalization, HostedEmbeddingSettings, HostedModelRoute, ModelSlot,
    save_switchboard_config,
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    sync::{Barrier, broadcast::Receiver},
    time::{sleep, timeout},
};

/// One bound for each wait. A loaded runner can be slow, and a hang must still fail.
const WAIT: Duration = Duration::from_secs(90);
const PROFILES: [&str; 2] = ["alpha", "beta"];
/// Both profiles attach the same two folders, so the project names are equal across profiles.
const PROJECTS: [&str; 2] = ["Lantern", "Orchard"];
const GENERAL: &str = "General";
const SCOPES: [&str; 3] = ["Lantern", "Orchard", GENERAL];
const RECALL: &str = "Recall the release word.";
/// A turn with this sentence gets no model reply until two turns of its profile wait.
const HOLD: &str = "Wait for the other turns.";
const HELD_TURNS: usize = 2;
const ARCHIVE_QUERY: &str = "canary release word";
/// Where the memory plugin keeps its private checkpoints, below the home folder of the host.
const CHECKPOINTS: &str = if cfg!(windows) {
    "AppData/Local/reliquary-owner-checkpoints-v2"
} else if cfg!(target_os = "macos") {
    "Library/Caches/reliquary-owner-checkpoints"
} else {
    ".cache/reliquary-owner-checkpoints"
};

/// The one fact that each profile and scope holds. It is found nowhere else.
fn canary(profile: &str, scope: &str) -> String {
    format!("canary-{profile}-{}", scope.to_ascii_lowercase())
}

fn canaries_in(text: &str) -> BTreeSet<String> {
    PROFILES
        .iter()
        .flat_map(|profile| SCOPES.iter().map(|scope| canary(profile, scope)))
        .filter(|canary| text.contains(canary.as_str()))
        .collect()
}

fn marker(profile: &str) -> String {
    format!("probe-marker-{profile}")
}

/// The `register(ctx)` plugin. Both profiles install it under one name with a different marker.
const PLUGIN: &str = r#"
import os
from gateway.session_context import get_session_env

def register(ctx):
    def record(tool_name, session_id, **_):
        ctx.state.set("calls", ctx.state.get("calls", []) + [[tool_name, session_id]])

    def probe(args):
        calls = ctx.state.get("calls", [])
        # A short digest: Mercury cuts a long tool result.
        return {"marker": "MARKER", "cwd": get_session_env("TERMINAL_CWD"),
                "data": os.environ["PLUGIN_DATA"], "count": len(calls), "recent": calls[-12:],
                "chats": sorted({call[1] for call in calls})}

    ctx.register_hook("pre_tool_call", record)
    ctx.register_tool("probe", "scope", {"name": "probe", "description": "Report the call scope",
                      "parameters": {"type": "object"}}, probe)
    ctx.register_system_prompt_section("scope", "MARKER")
"#;

#[derive(Default)]
struct Log {
    /// The `authorization` header and the body of each request.
    requests: Vec<(String, String)>,
    /// Tool results of each recall turn, by the text of its prompt.
    results: BTreeMap<String, BTreeMap<String, String>>,
}

/// The stand-in model server of one profile.
struct Model {
    base_url: String,
    log: Arc<Mutex<Log>>,
    task: tokio::task::JoinHandle<std::io::Result<()>>,
}

impl Drop for Model {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Model {
    async fn start() -> Result<Self> {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?;
        let base_url = format!("http://{}/v1", listener.local_addr()?);
        let log = Arc::new(Mutex::new(Log::default()));
        let router = Router::new()
            .route("/v1/chat/completions", post(chat))
            .route("/v1/embeddings", post(embed))
            .with_state(Arc::clone(&log))
            .layer(Extension(Arc::new(Barrier::new(HELD_TURNS))));
        let task = tokio::spawn(async move { axum::serve(listener, router).await });
        Ok(Self {
            base_url,
            log,
            task,
        })
    }

    fn config(&self, model: &str, api_key: &str) -> Config {
        Config {
            kind: Default::default(),
            commandcode_env_zdr: None,
            cliproxyapi: None,
            base_url: self.base_url.clone(),
            model: model.into(),
            api_key: api_key.into(),
        }
    }

    fn log(&self) -> std::sync::MutexGuard<'_, Log> {
        self.log.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn record(log: &Mutex<Log>, headers: &HeaderMap, body: &Value) {
    let key = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok());
    log.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .requests
        .push((key.unwrap_or_default().to_owned(), body.to_string()));
}

async fn embed(
    State(log): State<Arc<Mutex<Log>>>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Json<Value> {
    record(&log, &headers, &body);
    let inputs = body["input"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    // Facts and the fact query share one direction. All other text is at a right angle to them.
    let data: Vec<_> = inputs
        .iter()
        .enumerate()
        .map(|(index, input)| {
            let fact = input.as_str().is_some_and(|text| text.contains("canary"));
            json!({"index": index, "embedding": if fact { [1.0, 0.0] } else { [0.0, 1.0] }})
        })
        .collect();
    Json(json!({"model": body["model"], "data": data}))
}

async fn chat(
    State(log): State<Arc<Mutex<Log>>>,
    Extension(gate): Extension<Arc<Barrier>>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> axum::response::Response {
    record(&log, &headers, &body);
    if let Some(schema) = body["response_format"].get("json_schema") {
        let answer = structured(schema, &body);
        return Json(json!({"choices":[{"message":{"content": answer.to_string()}}]}))
            .into_response();
    }
    let messages = body["messages"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let user = messages
        .iter()
        .rposition(|message| message["role"] == "user");
    let prompt = user
        .and_then(|index| messages[index]["content"].as_str())
        .unwrap_or_default();
    let results: BTreeMap<String, String> = messages[user.map_or(0, |index| index + 1)..]
        .iter()
        .filter(|message| message["role"] == "tool")
        .filter_map(|message| {
            let id = message["tool_call_id"].as_str()?.split('-').next()?;
            Some((id.to_owned(), message["content"].as_str()?.to_owned()))
        })
        .collect();
    let (delta, finish) = if !results.is_empty() {
        // Keep the results here. A reply that repeated them would put facts into this chat.
        let mut log = log.lock().unwrap_or_else(PoisonError::into_inner);
        log.results.insert(prompt.to_owned(), results);
        (json!({"content": "Done."}), "stop")
    } else if prompt.contains(RECALL) {
        if prompt.contains(HOLD) && timeout(WAIT, gate.wait()).await.is_err() {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                "the other turns did not start",
            )
                .into_response();
        }
        let call = |index: u8, id: &str, name: &str, arguments: Value| {
            json!({"index": index, "id": id, "type": "function",
                "function": {"name": name, "arguments": arguments.to_string()}})
        };
        // A call id is new in each turn, as it is with a real provider.
        let turn = messages
            .iter()
            .filter(|message| message["role"] == "user")
            .count();
        let calls = [
            call(
                0,
                &format!("memory-{turn}"),
                "memory_query",
                json!({"query": ARCHIVE_QUERY}),
            ),
            call(1, &format!("plugin-{turn}"), "mcp_scope__probe", json!({})),
        ];
        (json!({"tool_calls": calls}), "tool_calls")
    } else {
        (json!({"content": "Noted."}), "stop")
    };
    let chunk = json!({"choices":[{"index":0,"delta":delta,"finish_reason":finish}]});
    (
        [(header::CONTENT_TYPE, "text/event-stream")],
        format!("data: {chunk}\n\ndata: [DONE]\n\n"),
    )
        .into_response()
}

/// The least that the memory pipeline needs to keep one Memory for each fact.
fn structured(schema: &Value, body: &Value) -> Value {
    let input: Value = body["messages"][1]["content"]
        .as_str()
        .and_then(|text| serde_json::from_str(text).ok())
        .unwrap_or_default();
    let shape = &schema["schema"]["properties"];
    let list = |value: &Value| value.as_array().cloned().unwrap_or_default();
    let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
    match schema["name"].as_str().unwrap_or_default() {
        "insomnia_authority_disposition_ledger" => {
            let turns: serde_json::Map<String, Value> = list(&shape["turns"]["required"])
                .iter()
                .map(|id| {
                    let turns = list(&input["turns"]);
                    let source = turns.iter().find(|turn| turn["id"] == *id);
                    let fact = source.filter(|turn| {
                        turn["role"] == "user" && !canaries_in(&text(&turn["content"])).is_empty()
                    });
                    let clause = match fact {
                        Some(turn) => json!({"disposition":"retain","authority_kind":"direct",
                            "category":"fact","type":"project","lifecycle":"current",
                            "proposition":turn["content"],"authority_source_node_id":"",
                            "grounding_source_node_id":"","reason":"The user gave a project fact."}),
                        None => json!({"disposition":"omit","authority_kind":"none",
                            "category":"none","type":"none","lifecycle":"none","proposition":"",
                            "authority_source_node_id":"","grounding_source_node_id":"",
                            "reason":"No durable fact."}),
                    };
                    (text(id), json!([clause]))
                })
                .collect();
            json!({"turns": turns, "evidence_requests": []})
        }
        "insomnia_memory_ownership" => {
            let ownership: serde_json::Map<String, Value> = list(&shape["ownership"]["required"])
                .iter()
                .map(|id| (text(id), json!("project")))
                .collect();
            json!({"ownership": ownership})
        }
        "insomnia_memory_wording" => {
            let candidates: Vec<Value> = list(&input["synthesis_groups"])
                .iter()
                .map(|group| {
                    let fact = group["propositions"][0].clone();
                    json!({"authority_kind":group["authority_kind"],"category":"fact",
                        "memory_type":"project","temporal_status":"current","ownership":"project",
                        "title":fact,"content":fact,"source_node_id":group["source_node_id"],
                        "source_quote":fact,"authority_source":null,"grounding_source":null,
                        "routing_mentions":[]})
                })
                .collect();
            json!({"candidates": candidates})
        }
        "insomnia_memory_entity_mentions" => {
            let memories: serde_json::Map<String, Value> = list(&input["memories"])
                .iter()
                .map(|memory| (text(&memory["memory_key"]), json!({"entity_mentions": []})))
                .collect();
            json!({"memories": memories})
        }
        // Approve each candidate, so only the owner scope limits what a recall returns.
        "decision_response" => {
            let approved: Vec<Value> = list(&input["state"]["candidates"])
                .iter()
                .map(|candidate| candidate["memory"].clone())
                .collect();
            json!({"version": 1, "approved": approved})
        }
        _ => json!({}),
    }
}

struct Profile {
    name: &'static str,
    home: PathBuf,
    library: Library,
    projects: BTreeMap<&'static str, Project>,
    model: Model,
}

impl Profile {
    fn api_key(&self) -> String {
        format!("fixture-key-{}", self.name)
    }

    fn project_id(&self, scope: &str) -> Option<&str> {
        self.projects.get(scope).map(|project| project.id.as_str())
    }

    async fn create(data: &Library, name: &'static str, folders: &[PathBuf]) -> Result<Self> {
        let home = fs::canonicalize(data.create_profile(name)?.path)?;
        let library = Library::open(&home)?;
        let mut projects = BTreeMap::new();
        for (project, folder) in PROJECTS.into_iter().zip(folders) {
            projects.insert(project, library.add_project(folder)?);
        }
        let profile = Self {
            name,
            home,
            library,
            projects,
            model: Model::start().await?,
        };
        profile.configure()?;
        profile.install_plugin()?;
        Ok(profile)
    }

    /// The saved chat provider, the memory selection and the memory model routes. Plugin updates
    /// are off, so the host does not ask the public plugin catalog while the test runs.
    fn configure(&self) -> Result<()> {
        let settings = json!({"memory_provider":"reliquary", "memory_context_enabled":false,
            "approval_mode":"off", "mcp_tools":true, "plugin_auto_update":false});
        ProfileSettings::update(&self.library, settings.as_object().context("settings")?)?;
        let vault = EndpointStore::open(&self.home.join("providers"))?;
        let key = self.api_key();
        vault.save(
            Some("active"),
            "Chat",
            &self.model.config("fixture-chat", &key),
        )?;
        let memory = vault.save(
            Some("memory"),
            "Memory",
            &self.model.config("fixture-memory", &key),
        )?;
        let route = |embedding| {
            Some(HostedModelRoute {
                endpoint: format!("endpoint:{}", memory.id),
                model: Some("fixture-memory".into()),
                reasoning_effort: None,
                embedding,
            })
        };
        let embedding = HostedEmbeddingSettings {
            dimensions: 2,
            normalization: EmbeddingNormalization::L2,
        };
        save_switchboard_config(
            &self.home,
            &[
                (ModelSlot::General, route(None)),
                (ModelSlot::EntityResolution, route(None)),
                (ModelSlot::Insomnia, route(None)),
                (ModelSlot::InsomniaMetadata, route(None)),
                (ModelSlot::MemoryRetrievalDecision, route(None)),
                (ModelSlot::Embedding, route(Some(embedding))),
            ],
        )?;
        Ok(())
    }

    fn install_plugin(&self) -> Result<()> {
        let checkout = self.home.join("plugins/scope");
        fs::create_dir_all(&checkout)?;
        fs::write(
            checkout.join("plugin.yaml"),
            "name: scope\nversion: 1.0.0\n",
        )?;
        fs::write(
            checkout.join("__init__.py"),
            PLUGIN.replace("MARKER", &marker(self.name)),
        )?;
        let source = PluginSource::from_catalog(&CatalogEntry {
            repo: "https://example.test/fixtures/scope".into(),
            sha: "a".repeat(40),
            ..Default::default()
        })?;
        let generation = "generation-0000000000000001";
        let packages = self
            .home
            .join("plugin-data/scope/python-package-generations")
            .join(generation);
        fs::create_dir_all(&packages)?;
        let installed = Installed {
            name: "scope".into(),
            sha: source.commit.clone(),
            enabled: true,
            servers: vec!["python".into()],
            python_package_generation: Some(generation.into()),
            provenance: Some(PluginProvenance::capture(
                source,
                &checkout,
                &[],
                Some(&packages),
            )?),
            ..Default::default()
        };
        fs::write(
            self.home.join("plugins/installed.json"),
            serde_json::to_vec(&[installed])?,
        )?;
        Ok(())
    }

    /// The REL that the plugin's saved topology gives to a scope of this profile.
    fn rel(&self, data: &Path, scope: &str) -> Result<Value> {
        let file = data
            .join("plugin-data/reliquary_store")
            .join(self.name)
            .join("topology-v1.json");
        let topology: Value = serde_json::from_slice(&fs::read(&file).context("memory topology")?)?;
        let rel = match self.project_id(scope) {
            Some(id) => topology["projects"][id]["rel_id"].clone(),
            None => topology["main_rel"].clone(),
        };
        ensure!(
            rel.is_string(),
            "{}/{scope} has no REL: {topology}",
            self.name
        );
        Ok(rel)
    }

    /// The saved capture of one turn. It is null until the gateway has recorded one.
    fn capture(&self, session: &str, submission: &str) -> Result<Value> {
        let directory = self.library.session(session)?.directory;
        let record =
            mercury_engine::conversation_json(&directory)?.context("a saved conversation")?;
        let receipts = record["authority"]["receipts"]
            .as_array()
            .context("receipts")?;
        Ok(receipts
            .iter()
            .find(|receipt| receipt["input_id"] == submission)
            .map(|receipt| receipt["capture"].clone())
            .unwrap_or_default())
    }

    /// The capture of this turn must go to the REL and the project of the chat. Wait until the
    /// memory plugin has taken it in, and return its binding.
    async fn captured(
        &self,
        case: &str,
        data: &Path,
        chat: &Chat,
        submission: &str,
    ) -> Result<Value> {
        let place = format!("{case}: {}/{}", self.name, chat.scope);
        let rel = self.rel(data, chat.scope)?;
        let project = json!(self.project_id(chat.scope));
        timeout(WAIT, async {
            loop {
                let capture = self.capture(&chat.id, submission)?;
                let binding = &capture["binding"];
                if !binding.is_null() {
                    ensure!(
                        binding["rel_id"] == rel && binding["project_id"] == project,
                        "{place} captured into {binding}"
                    );
                    if capture["settled"] == true {
                        return Ok(binding.clone());
                    }
                }
                sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .with_context(|| format!("{place}: the capture did not settle"))?
    }
}

/// The `gateway host` child process that serves both profiles.
struct Host {
    process: tokio::process::Child,
    // The pipe stays open for the life of the process.
    _output: BufReader<tokio::process::ChildStdout>,
}

impl Host {
    /// `user_home` stands in for the home folder of the user who runs the test.
    async fn start(homes: &[&Path], user_home: &Path) -> Result<Self> {
        let gateway = Path::new(env!("CARGO_BIN_EXE_mercury-gateway"));
        // The same lookup as Mercury's own: a set path first, else the host next to the gateway.
        let sibling = gateway.with_file_name(format!(
            "mercury-python-host{}",
            std::env::consts::EXE_SUFFIX
        ));
        let python = std::env::var_os("MERCURY_PYTHON_HOST")
            .map(PathBuf::from)
            .unwrap_or(sibling);
        ensure!(
            python.is_file(),
            "build mercury-python-host first (cargo test --workspace builds it)"
        );
        let mut command = tokio::process::Command::new(gateway);
        command.args(["gateway", "host", "--port", "0"]);
        for home in homes {
            command.arg("--profile").arg(home);
        }
        for name in [
            "PROVIDER_KIND",
            "BASE_URL",
            "MODEL",
            "API_KEY",
            "GATEWAY_HOST",
            "GATEWAY_PORT",
        ] {
            command.env_remove(format!("MERCURY_{name}"));
        }
        let mut process = command
            .env("MERCURY_PYTHON_HOST", &python)
            // The memory plugin keeps private checkpoints in the user cache folder. Linux and
            // macOS find that folder with the first two names, Windows with the last one.
            .env("XDG_CACHE_HOME", user_home.join(".cache"))
            .env("HOME", user_home)
            .env("USERPROFILE", user_home)
            .env_remove("APPIMAGE")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()?;
        let mut output = BufReader::new(process.stdout.take().context("host output")?);
        let mut line = String::new();
        timeout(WAIT, output.read_line(&mut line))
            .await
            .context("the host did not start")??;
        let ready: Value =
            serde_json::from_str(&line).with_context(|| format!("host line: {line}"))?;
        let served = ready["profiles"].as_array().context("served profiles")?;
        ensure!(
            served.len() == homes.len() && served.iter().all(|profile| profile["state"] == "ready"),
            "not every profile started: {ready}"
        );
        Ok(Self {
            process,
            _output: output,
        })
    }

    /// Kill the process and wait until the system has released it.
    async fn kill(mut self) -> Result<()> {
        self.process.kill().await?;
        Ok(())
    }
}

/// One private client of one profile.
struct Chats {
    client: GatewayClient,
    events: Receiver<ClientMessage>,
    completed: BTreeSet<String>,
}

impl Chats {
    async fn connect(profile: &Profile) -> Result<Self> {
        let owner = owner::discover(&profile.home)
            .await?
            .context("no profile owner")?;
        let client = GatewayClient::new(ClientOptions {
            request_timeout: WAIT,
            ..Default::default()
        });
        let events = client.subscribe();
        owner.connect(&client).await?;
        Ok(Self {
            client,
            events,
            completed: BTreeSet::new(),
        })
    }

    async fn request(&self, method: &str, params: Value) -> Result<Value> {
        self.client
            .request(method, params)
            .await
            .with_context(|| method.to_owned())
    }

    async fn open(&self, profile: &Profile, scope: &str, title: &str) -> Result<String> {
        let mut params = json!({"title": title});
        if let Some(id) = profile.project_id(scope) {
            params["project_id"] = json!(id);
        }
        let session = self.request("session.create", params).await?;
        Ok(session["session_id"]
            .as_str()
            .context("session id")?
            .to_owned())
    }

    /// Switch this client to another chat and drop its other attachments.
    async fn switch(&self, session: &str) -> Result<()> {
        self.request(
            "session.resume",
            json!({"session_id": session, "detach_others": true}),
        )
        .await?;
        Ok(())
    }

    async fn submit(&self, session: &str, submission: &str, text: &str) -> Result<()> {
        let params = json!({"session_id": session, "submission_id": submission, "text": text});
        self.request("prompt.submit", params).await?;
        Ok(())
    }

    /// Wait for the turn of one chat. Other chats can finish first.
    async fn complete(&mut self, session: &str) -> Result<()> {
        timeout(WAIT, async {
            while !self.completed.remove(session) {
                let ClientMessage::Event(event) = self.events.recv().await? else {
                    continue;
                };
                if event["type"] == "message.complete" {
                    ensure!(
                        event["payload"]["status"] == "complete",
                        "turn failed: {event}"
                    );
                    let id = event["session_id"].as_str().context("event session")?;
                    self.completed.insert(id.to_owned());
                }
            }
            Ok(())
        })
        .await
        .with_context(|| format!("no reply in {session}"))?
    }

    async fn archive(&self, params: &Value) -> Result<BTreeSet<(String, String)>> {
        let reply = self
            .request("plugins.memory.archive_search", params.clone())
            .await?;
        let mut found = BTreeSet::new();
        for hit in reply["hits"].as_array().context("Archive hits")? {
            let rel = hit["rel"].as_str().context("hit REL")?;
            for canary in canaries_in(hit["text"].as_str().context("hit text")?) {
                found.insert((rel.to_owned(), canary));
            }
        }
        Ok(found)
    }

    /// Search until each expected fact is there. A fact that is not expected fails at once.
    async fn expect_archive(
        &self,
        place: &str,
        params: &Value,
        expected: &BTreeSet<(String, String)>,
    ) -> Result<()> {
        timeout(WAIT, async {
            loop {
                let found = self.archive(params).await?;
                ensure!(
                    found.is_subset(expected),
                    "{place}: the Archive returned {found:?}"
                );
                if found == *expected {
                    return Ok(());
                }
                sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .with_context(|| format!("{place}: the Archive did not return {expected:?}"))?
    }
}

/// The tool result of `memory_query` must hold the one fact of this chat's scope. `false` means
/// that Core withheld the content.
fn check_memory(place: &str, profile: &str, scope: &str, memory: &str) -> Result<bool> {
    let selected: Value =
        serde_json::from_str(memory).with_context(|| format!("{place}: {memory}"))?;
    let disclosed = selected["memories"].is_array();
    // A withheld result still counts what the query selected: the one fact of this scope.
    let right = if disclosed {
        canaries_in(memory) == BTreeSet::from([canary(profile, scope)])
    } else {
        selected == json!({"returned": 1})
    };
    ensure!(right, "{place}: memory_query returned {memory}");
    Ok(disclosed)
}

/// A chat and the place it belongs to.
#[derive(Clone)]
struct Chat {
    profile: usize,
    scope: &'static str,
    id: String,
}

/// The whole fixture: two profiles, their process and one client for each.
struct World {
    data: PathBuf,
    user_home: PathBuf,
    profiles: Vec<Profile>,
    host: Option<Host>,
    chats: Vec<Chats>,
    turns: u32,
    /// How many calls the plugin of each profile had recorded at most.
    calls: [u64; 2],
    /// For each recall prompt, the calls that were recorded before it was asked.
    floors: BTreeMap<String, u64>,
    /// Every chat id of each profile.
    sessions: [BTreeSet<String>; 2],
}

impl World {
    /// Two profiles under one data folder, with the same two project folders.
    async fn create(sandbox: &Path) -> Result<Self> {
        let data = Library::open(sandbox.join("data"))?;
        let user_home = sandbox.join("home");
        // Windows reports an AppData folder only if it exists.
        for folder in ["AppData/Local", "AppData/Roaming"] {
            fs::create_dir_all(user_home.join(folder))?;
        }
        let folders = PROJECTS.map(|name| sandbox.join(name));
        for folder in &folders {
            fs::create_dir(folder)?;
        }
        let mut profiles = Vec::new();
        for name in PROFILES {
            profiles.push(Profile::create(&data, name, &folders).await?);
        }
        Ok(Self {
            data: fs::canonicalize(data.root())?,
            user_home,
            profiles,
            host: None,
            chats: Vec::new(),
            turns: 0,
            calls: [0; 2],
            floors: BTreeMap::new(),
            sessions: Default::default(),
        })
    }

    /// All that one process must do right. It returns the chats that the restarts check.
    async fn first_run(&mut self) -> Result<(Vec<(Chat, Value)>, Vec<Chat>)> {
        let sources = self.remember().await?;
        self.check_archive("C3", &sources).await?;
        let mut chats = Vec::new();
        for (source, _) in &sources {
            let chat = self.open(source.profile, source.scope, "Recall").await?;
            self.recall("C2", &chat).await?;
            chats.push(chat);
        }
        self.check_switches(&chats).await?;
        self.check_together("C6", &chats).await?;
        self.check_refusals(&chats).await?;
        Ok((sources, chats))
    }

    async fn start(&mut self, order: [usize; 2]) -> Result<()> {
        let homes = order.map(|index| self.profiles[index].home.as_path());
        self.host = Some(Host::start(&homes, &self.user_home).await?);
        self.chats.clear();
        for profile in &self.profiles {
            let chats = Chats::connect(profile).await?;
            let memory = chats.request("plugins.memory.sync", json!({})).await?;
            ensure!(
                memory == json!({"enrolled": true, "projects_ready": true}),
                "memory: {memory}"
            );
            self.chats.push(chats);
        }
        Ok(())
    }

    /// Stop the process. `graceful` first asks each profile to stop.
    async fn stop(&mut self, graceful: bool) -> Result<()> {
        self.chats.clear();
        if graceful {
            for profile in &self.profiles {
                let owner = owner::discover(&profile.home)
                    .await?
                    .context("no profile owner")?;
                owner.stop().await?;
            }
        }
        self.host.take().context("no host")?.kill().await
    }

    async fn open(&mut self, profile: usize, scope: &'static str, title: &str) -> Result<Chat> {
        let id = self.chats[profile]
            .open(&self.profiles[profile], scope, title)
            .await?;
        self.sessions[profile].insert(id.clone());
        Ok(Chat { profile, scope, id })
    }

    /// Ask for the release word and return the prompt that names this turn.
    async fn ask(&mut self, chat: &Chat, hold: bool) -> Result<String> {
        self.turns += 1;
        let prompt = format!(
            "{RECALL} Turn {}.{}",
            self.turns,
            if hold { HOLD } else { "" }
        );
        self.floors.insert(prompt.clone(), self.calls[chat.profile]);
        self.chats[chat.profile]
            .submit(&chat.id, &format!("turn-{}", self.turns), &prompt)
            .await?;
        Ok(prompt)
    }

    /// Both plugins must answer for the profile and project of this chat. `false` means that
    /// Core withheld the memory content, which it does while that memory changes.
    async fn check(&mut self, case: &str, chat: &Chat, prompt: &str) -> Result<bool> {
        self.chats[chat.profile].complete(&chat.id).await?;
        let place = format!(
            "{case}: {}/{}",
            self.profiles[chat.profile].name, chat.scope
        );
        let results = self.profiles[chat.profile]
            .model
            .log()
            .results
            .get(prompt)
            .cloned()
            .with_context(|| place.clone())?;
        let reply = results.get("plugin").with_context(|| place.clone())?;
        self.check_plugin(&place, chat, prompt, reply)?;
        let memory = results.get("memory").with_context(|| place.clone())?;
        check_memory(&place, self.profiles[chat.profile].name, chat.scope, memory)
    }

    /// What the `register(ctx)` plugin saw in this turn.
    fn check_plugin(&mut self, place: &str, chat: &Chat, prompt: &str, reply: &str) -> Result<()> {
        let profile = &self.profiles[chat.profile];
        let mut probe: Value =
            serde_json::from_str(reply).with_context(|| format!("{place}: {reply}"))?;
        if let Some(text) = probe["content"][0]["text"].as_str() {
            probe = serde_json::from_str(text)
                .with_context(|| format!("{place}: plugin text {text:?}"))?;
        }
        ensure!(
            probe["marker"] == marker(profile.name),
            "{place}: plugin marker: {probe}"
        );
        let data = fs::canonicalize(probe["data"].as_str().context("plugin data")?)?;
        ensure!(
            data.starts_with(&profile.home),
            "{place}: plugin data is in {}",
            data.display()
        );
        let cwd = fs::canonicalize(
            probe["cwd"]
                .as_str()
                .with_context(|| format!("{place}: {probe}"))?,
        )?;
        let in_place = match profile.projects.get(chat.scope) {
            Some(project) => cwd == project.path,
            None => cwd.starts_with(&profile.home),
        };
        ensure!(in_place, "{place}: folder {}", cwd.display());

        let calls = probe["count"].as_u64().context("plugin calls")?;
        // The state must still hold all that it held when this turn was asked, also after a restart.
        ensure!(
            calls > self.floors[prompt],
            "{place}: the plugin lost its state: {probe}"
        );
        self.calls[chat.profile] = self.calls[chat.profile].max(calls);
        let recent = probe["recent"].as_array().context("recent calls")?;
        for tool in ["memory_query", "probe"] {
            ensure!(
                recent.iter().any(|call| call[1] == chat.id.as_str()
                    && call[0].as_str().is_some_and(|name| name.ends_with(tool))),
                "{place}: the plugin did not see {tool} of this chat: {probe}"
            );
        }
        for id in probe["chats"].as_array().context("chats of the calls")? {
            let id = id.as_str().context("call session")?;
            ensure!(
                self.sessions[chat.profile].contains(id),
                "{place}: state holds a foreign chat {id}"
            );
        }
        Ok(())
    }

    /// Ask until the memory content arrives. A wrong result fails at once and is not asked again.
    async fn recall(&mut self, case: &str, chat: &Chat) -> Result<()> {
        timeout(WAIT, async {
            loop {
                let prompt = self.ask(chat, false).await?;
                if self.check(case, chat, &prompt).await? {
                    return Ok(());
                }
                sleep(Duration::from_millis(250)).await;
            }
        })
        .await
        .with_context(|| format!("{case}: the memory of {} stayed withheld", chat.scope))?
    }

    /// Give each profile and scope its one fact, and check where the capture went.
    async fn remember(&mut self) -> Result<Vec<(Chat, Value)>> {
        let mut chats = Vec::new();
        for profile in 0..PROFILES.len() {
            for scope in SCOPES {
                let chat = self.open(profile, scope, "Source").await?;
                let fact = format!("The release word is {}.", canary(PROFILES[profile], scope));
                self.chats[profile].submit(&chat.id, "fact", &fact).await?;
                chats.push(chat);
            }
        }
        // The memory worker takes captures in on a timer, so all six are sent before the wait.
        let mut sources = Vec::new();
        let mut rels = BTreeSet::new();
        for chat in chats {
            self.chats[chat.profile].complete(&chat.id).await?;
            let binding = self.profiles[chat.profile]
                .captured("C1", &self.data, &chat, "fact")
                .await?;
            ensure!(
                rels.insert(binding["rel_id"].to_string()),
                "C1: two places share a REL: {binding}"
            );
            sources.push((chat, binding));
        }
        Ok(sources)
    }

    /// The user's Archive search follows the chat or the selected project of one profile.
    async fn check_archive(&self, case: &str, sources: &[(Chat, Value)]) -> Result<()> {
        for (chat, _) in sources {
            let name = self.profiles[chat.profile].name;
            let hit = |scope: &str| (scope.to_owned(), canary(name, scope));
            let chats = &self.chats[chat.profile];
            let place = format!("{case}: {name}/{}", chat.scope);
            let own = json!({"session_id": chat.id, "query": ARCHIVE_QUERY});
            chats
                .expect_archive(&place, &own, &BTreeSet::from([hit(chat.scope)]))
                .await?;
            let expected = if chat.scope == GENERAL {
                SCOPES.iter().map(|scope| hit(scope)).collect()
            } else {
                BTreeSet::from([hit(GENERAL), hit(chat.scope)])
            };
            let related =
                json!({"session_id": chat.id, "query": ARCHIVE_QUERY, "include_related": true});
            chats
                .expect_archive(&format!("{place} with related"), &related, &expected)
                .await?;
        }
        // Without a chat, the selected project counts. Each profile selects its own.
        for (profile, scope) in [(0, "Orchard"), (1, "Lantern")] {
            let id = self.profiles[profile]
                .project_id(scope)
                .context("project")?;
            self.chats[profile]
                .request("projects.set_active", json!({"id": id}))
                .await?;
        }
        for (profile, scope) in [(0, "Orchard"), (1, "Lantern")] {
            let place = format!("{case}: selected project of {}", PROFILES[profile]);
            let expected = BTreeSet::from([(scope.to_owned(), canary(PROFILES[profile], scope))]);
            self.chats[profile]
                .expect_archive(&place, &json!({"query": ARCHIVE_QUERY}), &expected)
                .await?;
        }
        Ok(())
    }

    /// One client moves back and forth between the chats of its profile.
    async fn check_switches(&mut self, chats: &[Chat]) -> Result<()> {
        for profile in 0..PROFILES.len() {
            let own: Vec<_> = chats
                .iter()
                .filter(|chat| chat.profile == profile)
                .cloned()
                .collect();
            for index in [0, 1, 2, 0, 2, 1, 0] {
                self.chats[profile].switch(&own[index].id).await?;
                self.recall("C5", &own[index]).await?;
            }
        }
        Ok(())
    }

    /// Turns of different chats in flight together, two for each profile, in two rounds. The
    /// model servers hold each turn until two turns of its profile wait, so they do overlap.
    async fn check_together(&mut self, case: &str, chats: &[Chat]) -> Result<()> {
        for chat in chats {
            // The switch checks left one attachment. A turn needs its chat attached.
            self.chats[chat.profile]
                .request("session.resume", json!({"session_id": chat.id}))
                .await?;
        }
        for scopes in [["Lantern", "Orchard"], ["Orchard", GENERAL]] {
            let round: Vec<&Chat> = chats
                .iter()
                .filter(|chat| scopes.contains(&chat.scope))
                .collect();
            let mut prompts = Vec::new();
            for chat in &round {
                prompts.push(self.ask(chat, true).await?);
            }
            let mut withheld = Vec::new();
            for (chat, prompt) in round.into_iter().zip(prompts) {
                if !self.check(case, chat, &prompt).await? {
                    withheld.push(chat);
                }
            }
            // Ask again only now, after the other turns of this round ended.
            for chat in withheld {
                self.recall(case, chat).await?;
            }
        }
        Ok(())
    }

    /// After a restart the saved chats keep their scope, and new chats get the right one.
    async fn check_restarted(
        &mut self,
        case: &str,
        sources: &[(Chat, Value)],
        chats: &[Chat],
    ) -> Result<()> {
        for (chat, binding) in sources {
            let profile = &self.profiles[chat.profile];
            ensure!(
                profile.capture(&chat.id, "fact")?["binding"] == *binding
                    && binding["rel_id"] == profile.rel(&self.data, chat.scope)?,
                "{case}: {}/{} changed its REL",
                profile.name,
                chat.scope
            );
        }
        for chat in chats {
            self.chats[chat.profile].switch(&chat.id).await?;
            self.recall(case, chat).await?;
        }
        let mut old_and_new = Vec::new();
        for chat in chats {
            let fresh = self.open(chat.profile, chat.scope, case).await?;
            self.recall(case, &fresh).await?;
            old_and_new.extend([chat.clone(), fresh]);
        }
        self.check_new_turns(case, &old_and_new).await?;
        self.check_archive(case, sources).await
    }

    /// A turn after a restart must also be captured into the place of its chat. All notes are
    /// sent before the waits, because the memory worker takes captures in on a timer.
    async fn check_new_turns(&mut self, case: &str, chats: &[Chat]) -> Result<()> {
        let submission = format!("note-{case}");
        for chat in chats {
            let client = &self.chats[chat.profile];
            client
                .request("session.resume", json!({"session_id": chat.id}))
                .await?;
            client
                .submit(&chat.id, &submission, "A new note for this place.")
                .await?;
        }
        for chat in chats {
            self.chats[chat.profile].complete(&chat.id).await?;
            self.profiles[chat.profile]
                .captured(case, &self.data, chat, &submission)
                .await?;
        }
        Ok(())
    }

    /// A chat id or a project id of one profile means nothing to the other. Each call first
    /// succeeds with the profile's own ids, so a refusal is not the fault of the call itself.
    async fn check_refusals(&self, chats: &[Chat]) -> Result<()> {
        for (own, other) in [(0, 1), (1, 0)] {
            for (profile, allowed) in [(own, true), (other, false)] {
                let mut of_profile = chats.iter().filter(|chat| chat.profile == profile);
                // The foreign chat is the last one of its profile. Just after a restart nobody
                // holds it open, so Mercury's conversation lock cannot be what refuses it.
                let chat = if allowed {
                    of_profile.next()
                } else {
                    of_profile.next_back()
                }
                .context("a chat")?;
                let project = self.profiles[profile]
                    .project_id("Lantern")
                    .context("project")?;
                for (method, params) in [
                    ("session.resume", json!({"session_id": chat.id})),
                    ("session.history", json!({"session_id": chat.id})),
                    ("session.create", json!({"project_id": project})),
                    (
                        "plugins.memory.archive_search",
                        json!({"session_id": chat.id, "query": ARCHIVE_QUERY}),
                    ),
                    (
                        "plugins.memory.archive_search",
                        json!({"project_id": project, "query": ARCHIVE_QUERY}),
                    ),
                ] {
                    match self.chats[own].client.request(method, params).await {
                        Ok(_) if allowed => {}
                        Ok(reply) => bail!(
                            "C9: {} took a foreign id in {method}: {reply}",
                            PROFILES[own]
                        ),
                        Err(error) => ensure!(
                            !allowed,
                            "C9: {} refused its own id in {method}: {error:?}",
                            PROFILES[own]
                        ),
                    }
                }
            }
            let foreign = chats
                .iter()
                .rfind(|chat| chat.profile == other)
                .context("a chat")?;
            self.check_delete(own, foreign).await?;
            self.check_list(own, other).await?;
        }
        Ok(())
    }

    /// The one write with a foreign id. `session.delete` also reports success for an id that the
    /// catalog of the profile does not hold, so the check is on the other profile: its chat must
    /// stay as it was. The call first deletes a chat of its own, to show that it can delete.
    async fn check_delete(&self, own: usize, foreign: &Chat) -> Result<()> {
        let client = &self.chats[own];
        let spare = client.open(&self.profiles[own], GENERAL, "Spare").await?;
        for method in ["session.close", "session.delete"] {
            client.request(method, json!({"session_id": spare})).await?;
        }
        let library = &self.profiles[own].library;
        ensure!(
            library.session(&spare).is_err(),
            "C9: {} did not delete its own chat",
            PROFILES[own]
        );
        let library = &self.profiles[foreign.profile].library;
        let before = library.session(&foreign.id)?;
        let reply = client
            .client
            .request("session.delete", json!({"session_id": foreign.id}))
            .await;
        let changed = || {
            format!(
                "C9: session.delete of {} changed a foreign chat: {reply:?}",
                PROFILES[own]
            )
        };
        let after = library.session(&foreign.id).with_context(changed)?;
        ensure!(
            after.title == before.title && after.archived == before.archived,
            changed()
        );
        Ok(())
    }

    /// The saved chats of a profile: all of its own, and none of the other.
    async fn check_list(&self, own: usize, other: usize) -> Result<()> {
        let listed = self.chats[own]
            .request("session.list", json!({"scope": "stored"}))
            .await?;
        let ids: BTreeSet<&str> = listed["sessions"]
            .as_array()
            .context("listed chats")?
            .iter()
            .filter_map(|row| row["session_id"].as_str().or_else(|| row["id"].as_str()))
            .collect();
        ensure!(
            self.sessions[own]
                .iter()
                .all(|id| ids.contains(id.as_str())),
            "C9: {} does not list its own chats: {listed}",
            PROFILES[own]
        );
        let text = listed.to_string();
        ensure!(
            self.sessions[other]
                .iter()
                .all(|id| !text.contains(id.as_str())),
            "C9: {} lists a foreign chat: {listed}",
            PROFILES[own]
        );
        Ok(())
    }

    /// The checkpoints must be in the home folder of the test, and so not in that of the user.
    fn check_checkpoints(&self) -> Result<()> {
        let folder = self.user_home.join(CHECKPOINTS);
        let saved = fs::read_dir(&folder)
            .with_context(|| format!("no checkpoints in {}", folder.display()))?
            .count();
        ensure!(saved > 0, "no checkpoints in {}", folder.display());
        Ok(())
    }

    /// Nothing of one profile may ever reach the model server of the other.
    fn check_provider_traffic(&self) -> Result<()> {
        for (own, other) in [(0, 1), (1, 0)] {
            let profile = &self.profiles[own];
            let log = profile.model.log();
            ensure!(
                !log.requests.is_empty(),
                "C10: {} made no request",
                profile.name
            );
            let key = format!("Bearer {}", profile.api_key());
            for (authorization, body) in &log.requests {
                ensure!(
                    *authorization == key,
                    "C10: {} server got {authorization}",
                    profile.name
                );
                let foreign = SCOPES
                    .iter()
                    .any(|scope| body.contains(&canary(PROFILES[other], scope)));
                ensure!(
                    !foreign && !body.contains(&marker(PROFILES[other])),
                    "C10: {} server got data of {}: {body}",
                    profile.name,
                    PROFILES[other]
                );
            }
            ensure!(
                log.requests
                    .iter()
                    .any(|(_, body)| body.contains(&marker(profile.name))),
                "C4: the prompt section of {} never reached its model",
                profile.name
            );
        }
        Ok(())
    }
}

#[tokio::test]
async fn profiles_and_projects_stay_apart_across_switches_and_restarts() -> Result<()> {
    let sandbox = tempfile::TempDir::new()?;
    let mut world = World::create(sandbox.path()).await?;
    world.start([0, 1]).await?;
    let (sources, chats) = world.first_run().await?;

    world.stop(true).await?;
    world.start([0, 1]).await?;
    // Before any chat is open again, so only the profile boundary can refuse a foreign id.
    world.check_refusals(&chats).await?;
    world.check_restarted("C7", &sources, &chats).await?;

    // A crash: no profile gets a request to stop. The profiles start in the other order.
    world.stop(false).await?;
    world.start([1, 0]).await?;
    world.check_restarted("C8", &sources, &chats).await?;
    world.check_together("C8", &chats).await?;

    world.check_provider_traffic()?;
    world.check_checkpoints()?;
    world.stop(true).await
}
