// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The desktop app's side of ADR 0028: agents work on the projects open in the window.
//!
//! [`AppEndpoints`] runs on a tokio runtime of its own. It holds the build's [`Endpoint::App`]
//! (one instance per build: a second start hands its files over and exits) and, while the person
//! lets agents in, serves MCP on [`Endpoint::Mcp`]. A tool call becomes a [`Job`] that the window
//! runs between frames on its own `Projects`, so an agent's edit is shown at once and is an undo
//! step in the tab's history. Every connection waits until the person allows it.

use std::collections::HashMap;
use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::time::Duration;

use rmcp::ServiceExt;
use serde_json::{Value, json};
use suhina_session::Projects;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{Notify, watch};

use crate::endpoint::{self, Endpoint, Listener, Stream};
use crate::server::SuhinaMcp;

/// The frame owner supplies desktop actions without linking the UI into the MCP crate.
/// A projects-only host never advertises or executes Studio commands.
pub trait StudioHost {
    fn projects_mut(&mut self) -> &mut Projects;
    fn studio_enabled(&self) -> bool {
        false
    }
    fn studio_command(&mut self, _project: Option<u32>, _id: &str, _params: &Value) -> Result<Value, String> {
        Err("Studio is not enabled in this editor".into())
    }
}

impl StudioHost for Projects {
    fn projects_mut(&mut self) -> &mut Projects {
        self
    }
}

/// Work an agent's tool call advances once per frame; true finishes the job.
pub type Job = Box<dyn FnMut(&mut dyn StudioHost) -> bool + Send>;

/// Asks the window to draw a frame soon (`egui::Context::request_repaint`).
pub type Wake = Arc<dyn Fn() + Send + Sync>;

/// Longest "open these files" message a second start may send.
const MAX_OPEN_MESSAGE: u64 = 64 * 1024;
/// Most jobs the window runs in one frame; the rest wait for the next.
const JOBS_PER_FRAME: usize = 64;

/// What the window learns about agents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppEvent {
    /// A client connected and says it is `client`: ask the person whether to let it in, then
    /// call [`AppEndpoints::answer`].
    Ask { connection: u64, client: String },
    /// A connection ended (the client left, the person disconnected or denied it).
    Gone { connection: u64 },
}

/// The person's answer to a connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Consent {
    Waiting,
    Allowed,
    Denied,
}

/// One connection, as the window sees it.
struct Connection {
    verified_codex: bool,
    studio_key: Option<String>,
    client: String,
    consent: watch::Sender<Consent>,
    end: Arc<Notify>,
}

/// What the runtime's tasks and the window share.
struct Shared {
    connections: Mutex<HashMap<u64, Connection>>,
    events: mpsc::Sender<AppEvent>,
    wake: Wake,
}

impl Shared {
    fn tell(&self, event: AppEvent) {
        let _ = self.events.send(event);
        (self.wake)();
    }

    fn connections(&self) -> std::sync::MutexGuard<'_, HashMap<u64, Connection>> {
        self.connections.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// How an attached [`SuhinaMcp`] reaches the window: its jobs queue, and the person's answer for
/// its connection.
#[derive(Clone)]
pub struct AppHost {
    /// Set after the handshake only for regular attached clients. Embedded provider tasks
    /// have a narrower one-use grant and must not gain access to the desktop's media library.
    desktop: Arc<AtomicBool>,
    jobs: mpsc::Sender<Job>,
    wake: Wake,
    consent: watch::Receiver<Consent>,
}

impl AppHost {
    /// Runs `f` on the window's projects once the person has allowed the connection; waits for
    /// their answer first.
    pub(crate) async fn run<T: Send + 'static>(
        &self,
        f: impl FnOnce(&mut Projects) -> Result<T, String> + Send + 'static,
    ) -> Result<T, String> {
        let mut f = Some(f);
        self.poll(move |projects, cancelled| {
            if cancelled {
                return Some(Err("the request was cancelled".into()));
            }
            f.take().map(|f| f(projects))
        })
        .await
    }

    /// Advances bounded preparation on frames, without retaining access to the projects.
    /// Cancellation is delivered once so the operation can release its pending state reads.
    pub(crate) async fn poll<T: Send + 'static>(
        &self,
        mut f: impl FnMut(&mut Projects, bool) -> Option<Result<T, String>> + Send + 'static,
    ) -> Result<T, String> {
        self.poll_host(move |host, cancelled| f(host.projects_mut(), cancelled)).await
    }

    pub(crate) async fn run_studio<T: Send + 'static>(
        &self,
        f: impl FnOnce(&mut dyn StudioHost) -> Result<T, String> + Send + 'static,
    ) -> Result<T, String> {
        let mut f = Some(f);
        let desktop = self.desktop.clone();
        self.poll_host(move |host, cancelled| {
            if cancelled || !desktop.load(Ordering::Acquire) || !host.studio_enabled() {
                return Some(Err("Studio requires an approved desktop connection to a Studio editor".into()));
            }
            f.take().map(|f| f(host))
        })
        .await
    }

    async fn poll_host<T: Send + 'static>(
        &self,
        mut f: impl FnMut(&mut dyn StudioHost, bool) -> Option<Result<T, String>> + Send + 'static,
    ) -> Result<T, String> {
        let mut consent = self.consent.clone();
        loop {
            let now = *consent.borrow_and_update();
            match now {
                Consent::Allowed => break,
                Consent::Denied => return Err("the person did not allow this connection".into()),
                Consent::Waiting => {
                    if consent.changed().await.is_err() {
                        return Err("the connection was closed".into());
                    }
                }
            }
        }
        let (send, receive) = tokio::sync::oneshot::channel();
        let mut send = Some(send);
        let job: Job = Box::new(move |host| {
            let cancelled = send.as_ref().is_none_or(|s| s.is_closed()) || *consent.borrow() != Consent::Allowed;
            if let Some(result) = f(host, cancelled) {
                if let Some(send) = send.take() {
                    let _ = send.send(result);
                }
                true
            } else {
                cancelled
            }
        });
        self.jobs.send(job).map_err(|_| "Suhina has closed".to_string())?;
        (self.wake)();
        receive.await.map_err(|_| "Suhina has closed".to_string())?
    }
}

#[cfg(test)]
mod studio_tests {
    use super::*;

    #[test]
    fn studio_queue_rechecks_revocation_and_excludes_task_grants_and_plain_projects() {
        struct Editor(Projects);
        impl StudioHost for Editor {
            fn projects_mut(&mut self) -> &mut Projects {
                &mut self.0
            }
            fn studio_enabled(&self) -> bool {
                true
            }
        }
        let runtime = tokio::runtime::Runtime::new().unwrap();
        for (desktop, enabled, revoke) in
            [(true, true, false), (false, true, false), (true, false, false), (true, true, true)]
        {
            let (send, rx) = mpsc::channel();
            let (answer, consent) = watch::channel(Consent::Allowed);
            let host =
                AppHost { desktop: Arc::new(AtomicBool::new(desktop)), jobs: send, wake: Arc::new(|| {}), consent };
            let work = runtime.spawn(async move { host.run_studio(|_| Ok(42)).await });
            let mut job = rx.recv().unwrap();
            if revoke {
                answer.send(Consent::Denied).unwrap();
            }
            let mut editor = Editor(Projects::new());
            let target: &mut dyn StudioHost = if enabled { &mut editor } else { &mut editor.0 };
            assert!(job(target));
            assert_eq!(runtime.block_on(work).unwrap().ok(), (desktop && enabled && !revoke).then_some(42));
        }
    }
}

/// Another app of this build is running; [`Running::hand_over`] gives it the files to open.
#[derive(Debug, Clone)]
pub struct Running {
    key: String,
}

impl Running {
    /// Asks the running app to open `files` as tabs (none: only come forward) and waits for it
    /// to say it got them.
    pub fn hand_over(&self, files: &[PathBuf]) -> io::Result<()> {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
        let files: Vec<String> = files
            .iter()
            .map(|f| f.canonicalize().unwrap_or_else(|_| f.clone()))
            .map(|f| crate::workspace::display_path(&f))
            .collect();
        runtime.block_on(async {
            let mut stream = endpoint::connect(&self.key, Endpoint::App).await?;
            let mut line = json!({ "open": files }).to_string();
            line.push('\n');
            stream.write_all(line.as_bytes()).await?;
            stream.flush().await?;
            let mut answer = String::new();
            let mut reader = BufReader::new(&mut stream).take(1024);
            tokio::time::timeout(Duration::from_secs(10), reader.read_line(&mut answer))
                .await
                .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "the running Suhina did not answer"))??;
            Ok(())
        })
    }
}

// Startup and restart can race the desktop binding its endpoint. Retry only opening
// the pipe, never a request that could already have been delivered.
async fn connect_desktop(key: &str, wait: Duration) -> io::Result<Box<dyn Stream>> {
    let until = tokio::time::Instant::now() + wait;
    loop {
        match endpoint::connect(key, Endpoint::Mcp).await {
            Err(e) if endpoint::is_absent(&e) && tokio::time::Instant::now() < until => {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            result => return result,
        }
    }
}

/// Keep stdio alive even if the editor has not started yet. Discover the real
/// attached tool surface locally, without constructing a standalone project.
pub async fn attach_stdio(folder: &std::path::Path) -> Result<(), String> {
    let key = endpoint::build_key(folder);
    let stream = endpoint::connect(&key, Endpoint::Mcp).await.ok();
    run_bridge(&key, stream, tokio::io::stdin(), tokio::io::stdout()).await
}

fn offline_inventory() -> Box<dyn Stream> {
    let (client, server) = tokio::io::duplex(65536);
    let host = AppHost {
        desktop: Default::default(),
        jobs: mpsc::channel().0,
        wake: Arc::new(|| {}),
        consent: watch::channel(Consent::Denied).1,
    };
    tokio::spawn(async move {
        if let Ok(running) = SuhinaMcp::attached(host).serve(tokio::io::split(server)).await {
            let _ = running.waiting().await;
        }
    });
    Box::new(client)
}

async fn run_bridge(
    key: &str,
    stream: Option<Box<dyn Stream>>,
    input: impl tokio::io::AsyncRead + Unpin,
    mut output: impl tokio::io::AsyncWrite + Unpin,
) -> Result<(), String> {
    // Keep the client connection alive across a desktop restart. Only a fresh tab listing
    // can reconnect. A lost edit may already have run, so never send it a second time.
    let mut input = BufReader::new(input).lines();
    let mut init = None;
    let mut pending: Vec<Value> = Vec::new();
    let mut inventory = stream.is_none();
    let mut pipe = Some(BufReader::new(stream.unwrap_or_else(offline_inventory)));
    let mut answer = Vec::new();
    let mut listing: Option<Value> = None;
    loop {
        tokio::select! {
            biased;
            read = async {
                match pipe.as_mut() {
                    Some(reader) => reader.read_until(b'\n', &mut answer).await,
                    None => std::future::pending().await,
                }
            } => {
                // EOF can return a partial JSON line. Forwarding it would corrupt the
                // next reply on the still-open Codex stdio transport.
                if !matches!(read, Ok(n) if n > 0) || !answer.ends_with(b"\n") {
                    pipe = None;
                    answer.clear();
                    listing = None;
                    for id in pending.drain(..) {
                        offline(&mut output, &id).await?;
                    }
                    continue;
                }
                if let Ok(v) = serde_json::from_slice::<Value>(&answer)
                    && let Some(id) = v.get("id").filter(|_| v.get("method").is_none())
                {
                    pending.retain(|p| p != id);
                    if listing.as_ref() == Some(id) {
                        if v.get("result").is_none() || v["result"]["isError"] == true {
                            pipe = None;
                        }
                        listing = None;
                    }
                }
                output.write_all(&answer).await.map_err(|e| e.to_string())?;
                output.flush().await.map_err(|e| e.to_string())?;
                answer.clear();
            }
            next = input.next_line() => {
                let Some(mut line) = next.map_err(|e| e.to_string())? else { return Ok(()) };
                let v = serde_json::from_str::<Value>(&line).unwrap_or_default();
                line.push('\n');
                // Modern Codex uses discovery alone. A client falling back to the older
                // protocol follows discovery with initialize, which takes precedence.
                if v["method"] == "initialize" || (init.is_none() && v["method"] == "server/discover") {
                    init = Some(line.clone());
                }
                let id = v.get("id").filter(|_| v.get("method").is_some());
                // MCP heartbeat probes the bridge, including during a desktop restart.
                if v["method"] == "ping" && let Some(id) = id {
                    let pong = json!({"jsonrpc":"2.0","id":id,"result":{}});
                    output.write_all(format!("{pong}\n").as_bytes()).await.map_err(|e| e.to_string())?;
                    output.flush().await.map_err(|e| e.to_string())?;
                    continue;
                }
                if inventory && v["method"] == "tools/call" {
                    if !fresh_list(&v) || !pending.is_empty() || id.is_none() {
                        if let Some(id) = id {
                            offline(&mut output, id).await?;
                        }
                        continue;
                    }
                    inventory = false;
                    pipe = None;
                    answer.clear();
                }
                if pipe.is_none() || listing.is_some() {
                    let Some(id) = id else { continue };
                    if pipe.is_none() && fresh_list(&v) && let Some(greeting) = &init
                        && let Ok(Ok(reader)) = tokio::time::timeout(Duration::from_secs(35), reconnect(key, greeting)).await
                    {
                        pipe = Some(reader);
                        listing = Some(id.clone());
                    } else {
                        offline(&mut output, id).await?;
                        continue;
                    }
                }
                if let Some(id) = id {
                    pending.push(id.clone());
                }
                if let Some(reader) = pipe.as_mut()
                    && reader.get_mut().write_all(line.as_bytes()).await.is_err()
                {
                    pipe = None;
                    listing = None;
                    answer.clear();
                    for id in pending.drain(..) {
                        offline(&mut output, &id).await?;
                    }
                }
            }
        }
    }
}

fn fresh_list(v: &Value) -> bool {
    v["method"] == "tools/call"
        && v["params"]["name"] == "command_run"
        && v["params"]["arguments"]["id"] == "project.list"
}

async fn offline(output: &mut (impl tokio::io::AsyncWrite + Unpin), id: &Value) -> Result<(), String> {
    let reply = json!({"jsonrpc":"2.0","id":id,"error":{"code":-32001,
        "message":"Pressure disconnected. An interrupted edit may have run. Call project.list to reconnect and check tab IDs before editing."}});
    output.write_all(format!("{reply}\n").as_bytes()).await.map_err(|e| e.to_string())?;
    output.flush().await.map_err(|e| e.to_string())
}

async fn reconnect(key: &str, init: &str) -> io::Result<BufReader<Box<dyn Stream>>> {
    let mut reader = BufReader::new(connect_desktop(key, Duration::from_secs(30)).await?);
    reader.get_mut().write_all(init.as_bytes()).await?;
    let mut line = String::new();
    reader.read_line(&mut line).await?;
    let response: Value = serde_json::from_str(&line)?;
    let request: Value = serde_json::from_str(init)?;
    if !line.ends_with('\n') || response["id"] != request["id"] || !response["result"].is_object() {
        return Err(io::Error::other("new session did not initialize"));
    }
    if request["method"] == "initialize" {
        reader.get_mut().write_all(b"{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n").await?;
    } else {
        // Discovery is only a probe. Complete the inline lifecycle with a metadata-only
        // tool inventory so the editor can process connection approval before the first
        // project request. Do not forward a past tool call or reuse its progress token.
        let inventory = json!({"jsonrpc":"2.0","id":"pressure-reconnect","method":"tools/list",
                              "params":{"_meta":request["params"]["_meta"]}});
        reader.get_mut().write_all(format!("{inventory}\n").as_bytes()).await?;
        line.clear();
        reader.read_line(&mut line).await?;
        let tools: Value = serde_json::from_str(&line)?;
        if !line.ends_with('\n') || tools["id"] != inventory["id"] || !tools["result"]["tools"].is_array() {
            return Err(io::Error::other("new session did not list tools"));
        }
    }
    Ok(reader)
}

#[test]
fn offline_start_lists_attached_tools_then_connects_to_the_first_editor() {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    runtime.block_on(async {
        let key = format!("cold-{}", std::process::id());
        let (client, bridge) = tokio::io::duplex(65536);
        let (read, write) = tokio::io::split(bridge);
        let scenario = async {
            let (read, mut send) = tokio::io::split(client);
            let mut replies = BufReader::new(read).lines();
            let hello = json!({"jsonrpc":"2.0","method":"initialize","id":1,"params":{"protocolVersion":"2025-06-18","clientInfo":{"name":"test","version":"1"},"capabilities":{}}});
            send.write_all(format!("{hello}\n").as_bytes()).await.unwrap();
            assert!(replies.next_line().await.unwrap().unwrap().contains("serverInfo"));
            for v in [
                json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
                json!({"jsonrpc":"2.0","method":"tools/list","id":2}),
            ] {
                send.write_all(format!("{v}\n").as_bytes()).await.unwrap();
            }
            let inventory: Value = serde_json::from_str(&replies.next_line().await.unwrap().unwrap()).unwrap();
            assert!(inventory["result"]["tools"].as_array().unwrap().iter().any(|tool| tool["name"] == "command_run"));
            let call = |id, cmd| json!({"jsonrpc":"2.0","method":"tools/call","id":id,"params":{"name":"command_run","arguments":{"id":cmd,"params":{}}}});
            for (id, cmd) in [(3, "project.save"), (4, "project.list")] {
                send.write_all(format!("{}\n",call(id,cmd)).as_bytes()).await.unwrap();
            }
            assert!(replies.next_line().await.unwrap().unwrap().contains("-32001"));
            let mut listener = Listener::bind(&key, Endpoint::Mcp).unwrap();
            let (read, mut write) = tokio::io::split(listener.accept().await.unwrap());
            let mut incoming = BufReader::new(read).lines();
            assert_eq!(incoming.next_line().await.unwrap().unwrap(),hello.to_string());
            write.write_all(b"{\"id\":1,\"result\":{}}\n").await.unwrap();
            assert!(incoming.next_line().await.unwrap().unwrap().contains("notifications/initialized"));
            assert_eq!(incoming.next_line().await.unwrap().unwrap(),call(4,"project.list").to_string());
            write.write_all(b"{\"id\":4,\"result\":{}}\n").await.unwrap();
            assert!(replies.next_line().await.unwrap().unwrap().contains("\"id\":4"));
        };
        tokio::time::timeout(Duration::from_secs(10), async {
            let (result, ()) = tokio::join!(run_bridge(&key, None, read, write), scenario);
            result.unwrap();
        }).await.unwrap();
    });
}

#[test]
fn disconnected_edits_are_not_replayed_on_a_new_session() {
    restart_scenario(false);
}

#[test]
fn codex_discovery_reconnects_without_a_legacy_initialized_notification() {
    restart_scenario(true);
}

#[cfg(test)]
fn restart_scenario(discovery: bool) {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    runtime.block_on(async {
        let key = format!("restore-{discovery}-{}", std::process::id());
        let (old, old_server) = tokio::io::duplex(4096);
        let (client, bridge) = tokio::io::duplex(4096);
        let (read, write) = tokio::io::split(bridge);
        let task = run_bridge(&key, Some(Box::new(old)), read, write);
        let scenario = async {
            let (read, mut send) = tokio::io::split(client);
            let mut replies = BufReader::new(read).lines();
            let mut old = BufReader::new(old_server).lines();
            let init = if discovery {
                r#"{"id":1,"method":"server/discover","params":{}}"#
            } else {
                r#"{"id":1,"method":"initialize","params":{}}"#
            };
            let edit =
                r#"{"id":2,"method":"tools/call","params":{"name":"command_run","arguments":{"id":"project.save"}}}"#;
            send.write_all(format!("{init}\n{edit}\n").as_bytes()).await.unwrap();
            assert_eq!(old.next_line().await.unwrap().unwrap(), init);
            assert_eq!(old.next_line().await.unwrap().unwrap(), edit);
            old.get_mut().write_all(b"{\"id\":2,\"res").await.unwrap();
            drop(old);
            for _ in 0..2 {
                let error: Value = serde_json::from_str(&replies.next_line().await.unwrap().unwrap()).unwrap();
                assert_eq!(error["error"]["code"], -32001);
            }
            send.write_all(format!("{edit}\n").as_bytes()).await.unwrap();
            assert!(replies.next_line().await.unwrap().unwrap().contains("-32001"));
            send.write_all(b"{\"id\":9,\"method\":\"ping\"}\n").await.unwrap();
            let pong: Value = serde_json::from_str(&replies.next_line().await.unwrap().unwrap()).unwrap();
            assert_eq!(pong, json!({"jsonrpc":"2.0","id":9,"result":{}}));
            let list =
                r#"{"id":3,"method":"tools/call","params":{"name":"command_run","arguments":{"id":"project.list"}}}"#;
            send.write_all(format!("{list}\n").as_bytes()).await.unwrap();
            tokio::time::sleep(Duration::from_millis(180)).await;
            let mut listener = Listener::bind(&key, Endpoint::Mcp).unwrap();
            let mut new = BufReader::new(listener.accept().await.unwrap());
            let mut hello = String::new();
            new.read_line(&mut hello).await.unwrap();
            assert_eq!(hello.trim(), init);
            new.get_mut().write_all(b"{\"id\":1,\"result\":{}}\n").await.unwrap();
            let (server, mut reply) = tokio::io::split(new);
            let mut requests = BufReader::new(server).lines();
            if discovery {
                let inventory: Value = serde_json::from_str(&requests.next_line().await.unwrap().unwrap()).unwrap();
                assert_eq!(inventory["method"], "tools/list");
                reply.write_all(b"{\"id\":\"pressure-reconnect\",\"result\":{\"tools\":[]}}\n").await.unwrap();
            } else {
                assert!(requests.next_line().await.unwrap().unwrap().contains("notifications/initialized"));
            }
            assert_eq!(requests.next_line().await.unwrap().unwrap(), list);
            reply.write_all(b"{\"id\":3,\"result\":{}}\n").await.unwrap();
            assert!(replies.next_line().await.unwrap().unwrap().contains("\"id\":3"));
        };
        tokio::time::timeout(Duration::from_secs(10), async {
            let (result, ()) = tokio::join!(task, scenario);
            result.unwrap();
        })
        .await
        .unwrap();
    });
}

#[test]
fn reconnect_requires_a_single_fresh_project_list() {
    let mut request = json!({"method":"tools/call","params":{"name":"command_run","arguments":{"id":"project.list"}}});
    assert!(fresh_list(&request));
    request["params"]["name"] = json!("command_batch");
    assert!(!fresh_list(&request));
    request["params"]["name"] = json!("command_run");
    request["params"]["arguments"]["id"] = json!("project.save");
    assert!(!fresh_list(&request));
}

/// The app's endpoints, owned by the window.
pub struct AppEndpoints {
    runtime: tokio::runtime::Runtime,
    shared: Arc<Shared>,
    jobs: mpsc::Receiver<Job>,
    job_sender: mpsc::Sender<Job>,
    pending: std::cell::RefCell<Vec<Job>>,
    events: mpsc::Receiver<AppEvent>,
    opens: mpsc::Receiver<Vec<PathBuf>>,
    enabled: watch::Sender<bool>,
}

impl AppEndpoints {
    /// Takes the endpoint of the build in `folder`: `Err(Running)` when another app of the build
    /// holds it. `wake` asks the window for a frame when there is something for it.
    pub fn start(folder: &std::path::Path, wake: Wake) -> Result<Self, StartError> {
        let key = endpoint::build_key(folder);
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("suhina-agents")
            .enable_all()
            .build()
            .map_err(StartError::Io)?;
        let lock = {
            let _entered = runtime.enter();
            Listener::bind(&key, Endpoint::App)
        };
        let lock = match lock {
            Ok(lock) => lock,
            Err(e) if endpoint::is_taken(&e) => return Err(StartError::Running(Running { key })),
            Err(e) => return Err(StartError::Io(e)),
        };
        let (events_tx, events) = mpsc::channel();
        let (opens_tx, opens) = mpsc::channel();
        let (job_sender, jobs) = mpsc::channel();
        let (enabled, enabled_rx) = watch::channel(false);
        let shared = Arc::new(Shared { connections: Mutex::new(HashMap::new()), events: events_tx, wake });
        runtime.spawn(serve_app(lock, opens_tx, Arc::clone(&shared)));
        runtime.spawn(serve_agents(key, enabled_rx, job_sender.clone(), Arc::clone(&shared)));
        Ok(Self { runtime, shared, jobs, job_sender, pending: Default::default(), events, opens, enabled })
    }

    /// Lets agents connect, or stops listening and ends every connection.
    pub fn set_enabled(&self, on: bool) {
        if *self.enabled.borrow() != on {
            let _ = self.enabled.send(on);
            if !on {
                for connection in self.shared.connections().values() {
                    let _ = connection.consent.send(Consent::Denied);
                    connection.end.notify_one();
                }
            }
        }
    }

    /// Runs the jobs agents have sent, in order, on the window's projects. Returns how many ran.
    pub fn run_jobs(&self, projects: &mut Projects) -> usize {
        self.run_jobs_with_studio(projects)
    }

    /// Run both ordinary project commands and approved desktop actions in queue order.
    pub fn run_jobs_with_studio(&self, host: &mut impl StudioHost) -> usize {
        let mut pending = self.pending.borrow_mut();
        let mut ran = pending.len();
        pending.retain_mut(|job| !job(host));
        while ran < JOBS_PER_FRAME {
            let Ok(mut job) = self.jobs.try_recv() else { break };
            if !job(host) {
                pending.push(job);
            }
            ran += 1;
        }
        if ran == JOBS_PER_FRAME || !pending.is_empty() {
            (self.shared.wake)();
        }
        ran
    }

    /// What happened with agents since the last call.
    pub fn take_events(&self) -> Vec<AppEvent> {
        self.events.try_iter().collect()
    }

    /// What later starts of this build asked since the last call: `Some` when one did, with the
    /// files to open (none when it had no project; the window only comes forward).
    pub fn take_opens(&self) -> Option<Vec<PathBuf>> {
        let asked: Vec<Vec<PathBuf>> = self.opens.try_iter().collect();
        (!asked.is_empty()).then(|| asked.into_iter().flatten().collect())
    }

    /// A Studio task must also match the editor's pending one-use grant.
    pub fn take_studio_key(&self, id: u64) -> Option<String> {
        self.shared.connections().get_mut(&id)?.studio_key.take()
    }

    /// Self-reported MCP names are never grounds for remembered consent.
    pub fn verified_codex(&self, id: u64) -> bool {
        self.shared.connections().get(&id).is_some_and(|c| c.verified_codex)
    }

    /// The person's answer to [`AppEvent::Ask`]. Deny ends the connection.
    pub fn answer(&self, connection: u64, allow: bool) {
        let connections = self.shared.connections();
        if let Some(c) = connections.get(&connection) {
            let _ = c.consent.send(if allow { Consent::Allowed } else { Consent::Denied });
            if !allow {
                c.end.notify_one();
            }
        }
    }

    /// Ends a connection.
    pub fn disconnect(&self, connection: u64) {
        if let Some(c) = self.shared.connections().get(&connection) {
            let _ = c.consent.send(Consent::Denied);
            c.end.notify_one();
        }
    }

    /// Makes every connection the person has allowed ask again: its calls wait until the
    /// person answers a new [`AppEvent::Ask`]. Used when closing or replacing the last open
    /// project ends a remembered decision.
    pub fn reask_allowed(&self) {
        let mut asks = Vec::new();
        {
            let connections = self.shared.connections();
            for (id, c) in connections.iter() {
                if *c.consent.borrow() == Consent::Allowed {
                    let _ = c.consent.send(Consent::Waiting);
                    asks.push((*id, c.client.clone()));
                }
            }
        }
        for (connection, client) in asks {
            self.shared.tell(AppEvent::Ask { connection, client });
        }
    }

    /// The connections the person has allowed: id and the name the client gives.
    pub fn connected(&self) -> Vec<(u64, String)> {
        let mut list: Vec<(u64, String)> = self
            .shared
            .connections()
            .iter()
            .filter(|(_, c)| *c.consent.borrow() == Consent::Allowed)
            .map(|(id, c)| (*id, c.client.clone()))
            .collect();
        list.sort();
        list
    }

    /// A host for a server in this process, allowed from the start (tests).
    #[doc(hidden)]
    pub fn local_host(&self) -> AppHost {
        let (_, consent) = watch::channel(Consent::Allowed);
        AppHost {
            desktop: Arc::new(AtomicBool::new(true)),
            jobs: self.job_sender.clone(),
            wake: Arc::clone(&self.shared.wake),
            consent,
        }
    }

    /// The runtime the endpoints run on (tests drive a client on it).
    #[doc(hidden)]
    pub fn runtime(&self) -> &tokio::runtime::Runtime {
        &self.runtime
    }
}

/// Why [`AppEndpoints::start`] did not start.
#[derive(Debug)]
pub enum StartError {
    /// Another app of this build is running.
    Running(Running),
    Io(io::Error),
}

/// Serves "open these files" from later starts of the build, for as long as the app runs.
async fn serve_app(mut lock: Listener, opens: mpsc::Sender<Vec<PathBuf>>, shared: Arc<Shared>) {
    loop {
        let Ok(stream) = lock.accept().await else {
            tokio::time::sleep(Duration::from_millis(200)).await;
            continue;
        };
        let opens = opens.clone();
        let shared = Arc::clone(&shared);
        tokio::spawn(async move {
            let files = read_open(stream).await;
            if let Some(files) = files {
                let _ = opens.send(files);
                (shared.wake)();
            }
        });
    }
}

/// Reads one `{"open": [...]}` line and answers it; `None` when it is not one.
async fn read_open(mut stream: Box<dyn Stream>) -> Option<Vec<PathBuf>> {
    let mut line = String::new();
    let mut reader = BufReader::new(&mut stream).take(MAX_OPEN_MESSAGE);
    tokio::time::timeout(Duration::from_secs(5), reader.read_line(&mut line)).await.ok()?.ok()?;
    drop(reader);
    let message: Value = serde_json::from_str(line.trim()).ok()?;
    let files = message.get("open")?.as_array()?.iter().filter_map(Value::as_str).map(PathBuf::from).collect();
    let _ = stream.write_all(b"{\"ok\":true}\n").await;
    let _ = stream.flush().await;
    Some(files)
}

/// Listens for agents while `enabled` is on.
async fn serve_agents(key: String, mut enabled: watch::Receiver<bool>, jobs: mpsc::Sender<Job>, shared: Arc<Shared>) {
    let next_id = Arc::new(AtomicU64::new(1));
    loop {
        if !*enabled.borrow_and_update() {
            if enabled.changed().await.is_err() {
                return;
            }
            continue;
        }
        let mut listener = match Listener::bind(&key, Endpoint::Mcp) {
            Ok(listener) => listener,
            Err(_) => {
                // Another process holds it (an app started with --new-instance does not
                // listen, so this is a leftover); try again in a moment.
                tokio::select! {
                    () = tokio::time::sleep(Duration::from_secs(2)) => {}
                    changed = enabled.changed() => if changed.is_err() { return },
                }
                continue;
            }
        };
        loop {
            tokio::select! {
                accepted = listener.accept() => {
                    if let Ok(stream) = accepted {
                        let id = next_id.fetch_add(1, Ordering::Relaxed);
                        tokio::spawn(serve_agent(id, stream, jobs.clone(), Arc::clone(&shared)));
                    }
                }
                changed = enabled.changed() => {
                    if changed.is_err() {
                        return;
                    }
                    if !*enabled.borrow() {
                        break;
                    }
                }
            }
        }
    }
}

fn agent_identity(claimed: &str, peer: Option<(String, bool)>) -> (String, bool) {
    let clean = |s: &str| {
        s.chars()
            .filter(|c| !c.is_control() && !matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
            .take(43)
            .collect::<String>()
    };
    let name = clean(claimed);
    let name = name.trim();
    match peer {
        Some((_, true)) => ("Codex".into(), true),
        Some((launcher, false)) if name.is_empty() => (format!("Local MCP via {}", clean(&launcher)), false),
        Some((launcher, false)) => (format!("{} via {}", name, clean(&launcher)), false),
        None if name.is_empty() => ("Local MCP client".into(), false),
        None => (name.into(), false),
    }
}

#[test]
fn names_are_never_proof_of_identity() {
    assert_eq!(agent_identity("Codex", None), ("Codex".into(), false));
    assert!(!agent_identity("Codex", Some(("python.exe".into(), false))).1);
    assert_eq!(agent_identity("\n\u{202e}", None), ("Local MCP client".into(), false));
    assert_eq!(agent_identity("", Some(("codex.exe".into(), true))), ("Codex".into(), true));
}

/// One agent's connection: MCP over `stream`, its tool calls waiting for the person's answer.
async fn serve_agent(id: u64, stream: Box<dyn Stream>, jobs: mpsc::Sender<Job>, shared: Arc<Shared>) {
    let peer = stream.as_ref().agent_peer();
    let (consent_tx, consent) = watch::channel(Consent::Waiting);
    let end = Arc::new(Notify::new());
    let desktop = Arc::new(AtomicBool::new(false));
    let host = AppHost { desktop: desktop.clone(), jobs, wake: Arc::clone(&shared.wake), consent };
    let server = SuhinaMcp::attached(host);
    let running = tokio::select! {
        running = server.serve(tokio::io::split(stream)) => match running {
            Ok(running) => running,
            Err(_) => return,
        },
        () = end.notified() => return,
    };
    let claimed = running.peer().peer_info().map(|info| info.client_info.name.trim().to_string()).unwrap_or_default();
    // Never display task credentials or silently fall back to remembered client consent.
    let studio_key = claimed.strip_prefix("studio-task:").map(|key| {
        if peer.as_ref().is_some_and(|(name, _)| name == "Pressure Studio worker") {
            key.to_owned()
        } else {
            String::new()
        }
    });
    desktop.store(studio_key.is_none(), Ordering::Release);
    let (client, verified_codex) = agent_identity(if studio_key.is_some() { "Studio task" } else { &claimed }, peer);
    shared.connections().insert(
        id,
        Connection { verified_codex, studio_key, client: client.clone(), consent: consent_tx, end: Arc::clone(&end) },
    );
    shared.tell(AppEvent::Ask { connection: id, client });
    tokio::select! {
        _ = running.waiting() => {}
        // Dropping the running service ends the connection.
        () = end.notified() => {}
    }
    if let Some(connection) = shared.connections().remove(&id) {
        let _ = connection.consent.send(Consent::Denied);
    }
    shared.tell(AppEvent::Gone { connection: id });
}
