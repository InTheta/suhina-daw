// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The app's endpoints end to end (ADR 0028): one instance per build, and an agent that waits
//! for the person's answer and then works on the window's projects through its job queue.

#![allow(clippy::panic, clippy::unwrap_used)] // test helpers outside #[test] functions

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use suhina_automation::endpoint::{self, Endpoint};
use suhina_automation::{AppEndpoints, AppEvent, StartError};
use suhina_session::Projects;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

/// A folder of its own per test, so each test is a build of its own.
fn build_folder(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("suhina-attach-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn start(folder: &std::path::Path) -> AppEndpoints {
    match AppEndpoints::start(folder, Arc::new(|| {})) {
        Ok(endpoints) => endpoints,
        Err(e) => panic!("{e:?}"),
    }
}

/// Runs `step` as the window would, every few milliseconds, until it returns `Some`.
fn frames<T>(mut step: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if let Some(value) = step() {
            return value;
        }
        assert!(Instant::now() < deadline, "timed out");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_second_start_of_the_build_hands_its_project_to_the_first() {
    let folder = build_folder("instance");
    let first = start(&folder);
    let Err(StartError::Running(running)) = AppEndpoints::start(&folder, Arc::new(|| {})) else {
        panic!("a second start of the same build must find the first");
    };
    let project = folder.join("song.suhina");
    std::fs::write(&project, b"{}").unwrap();
    running.hand_over(std::slice::from_ref(&project)).unwrap();
    let files = frames(|| first.take_opens());
    assert_eq!(files.len(), 1);
    assert!(files[0].ends_with("song.suhina"), "{files:?}");
    // A start with no project only brings the window forward.
    running.hand_over(&[]).unwrap();
    assert_eq!(frames(|| first.take_opens()), Vec::<PathBuf>::new());
    // Another build's folder is another build.
    let other = start(&build_folder("instance-other"));
    drop(other);
    let _ = std::fs::remove_dir_all(&folder);
}

/// A client speaking MCP line by line over the build's MCP endpoint, on the endpoints' runtime.
/// `calls` are sent after the handshake; each answer (or `None` when the connection closed)
/// comes back on the returned channel.
fn agent(endpoints: &AppEndpoints, folder: &std::path::Path, calls: Vec<Value>) -> mpsc::Receiver<Option<Value>> {
    let (send, answers) = stepped_agent(endpoints, folder);
    for call in calls {
        send.send(call).unwrap();
    }
    answers
}

/// A connected client that sends one settled tool call per value sent on the returned channel.
fn stepped_agent(
    endpoints: &AppEndpoints,
    folder: &std::path::Path,
) -> (tokio::sync::mpsc::UnboundedSender<Value>, mpsc::Receiver<Option<Value>>) {
    let key = endpoint::build_key(folder);
    let (calls, mut incoming) = tokio::sync::mpsc::unbounded_channel();
    let (send, answers) = mpsc::channel();
    endpoints.runtime().spawn(async move {
        let stream = loop {
            match endpoint::connect(&key, Endpoint::Mcp).await {
                Ok(stream) => break stream,
                Err(_) => tokio::time::sleep(Duration::from_millis(20)).await,
            }
        };
        let (read, mut write) = tokio::io::split(stream);
        let mut lines = BufReader::new(read).lines();
        let init = json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {
            "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "Test agent", "version": "1"}}});
        send_line(&mut write, init).await;
        let _ = lines.next_line().await;
        send_line(&mut write, json!({"jsonrpc": "2.0", "method": "notifications/initialized"})).await;
        let mut id = 0;
        while let Some(call) = incoming.recv().await {
            id += 1;
            let request = json!({"jsonrpc": "2.0", "id": id, "method": "tools/call", "params": call});
            if !send_line(&mut write, request).await {
                let _ = send.send(None);
                return;
            }
            let answer = loop {
                match lines.next_line().await {
                    Ok(Some(line)) => {
                        let value: Value = serde_json::from_str(&line).unwrap_or(Value::Null);
                        if value["id"] == json!(id) {
                            break Some(value);
                        }
                    }
                    _ => break None,
                }
            };
            let closed = answer.is_none();
            let _ = send.send(answer);
            if closed {
                return;
            }
        }
    });
    (calls, answers)
}

/// Sends one JSON-RPC message as a line; false when the connection is gone.
async fn send_line(write: &mut (impl tokio::io::AsyncWrite + Unpin), message: Value) -> bool {
    let mut text = message.to_string();
    text.push('\n');
    write.write_all(text.as_bytes()).await.is_ok() && write.flush().await.is_ok()
}

fn text(answer: &Value) -> String {
    answer["result"]["content"][0]["text"].as_str().unwrap_or_default().to_string()
}

fn is_error(answer: &Value) -> bool {
    answer["result"]["isError"] == json!(true)
}

#[test]
fn an_allowed_agent_works_on_the_windows_projects_and_never_closes_a_tab() {
    let folder = build_folder("allow");
    let endpoints = start(&folder);
    endpoints.set_enabled(true);
    let mut projects = Projects::new();
    let calls = vec![
        json!({"name": "command_run", "arguments": {"id": "project.list"}}),
        json!({"name": "command_run", "arguments": {"id": "project.close", "params": {"project": 1}}}),
        json!({"name": "project_open", "arguments": {"path": "song.suhina"}}),
    ];
    let answers = agent(&endpoints, &folder, calls);
    // The agent connects and the window is asked about it; nothing runs before the answer.
    let (connection, client) = frames(|| {
        endpoints.take_events().into_iter().find_map(|e| match e {
            AppEvent::Ask { connection, client } => Some((connection, client)),
            AppEvent::Gone { .. } => None,
        })
    });
    assert_eq!(client, "Test agent");
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(endpoints.run_jobs(&mut projects), 0, "a call waits for the person's answer");
    assert!(answers.try_recv().is_err());
    assert!(endpoints.connected().is_empty());
    endpoints.answer(connection, true);
    assert_eq!(endpoints.connected(), vec![(connection, "Test agent".to_string())]);
    // The window runs the agent's work between frames.
    let listed = frames(|| {
        endpoints.run_jobs(&mut projects);
        answers.try_recv().ok()
    })
    .expect("an answer");
    assert!(!is_error(&listed), "{listed}");
    let close = frames(|| answers.try_recv().ok()).expect("an answer");
    assert!(is_error(&close) && text(&close).contains("never close a tab"), "{close}");
    let open = frames(|| answers.try_recv().ok()).expect("an answer");
    assert!(is_error(&open) && text(&open).contains("the person opens projects"), "{open}");
    // The person disconnects it.
    endpoints.disconnect(connection);
    frames(|| endpoints.take_events().into_iter().any(|e| e == AppEvent::Gone { connection }).then_some(()));
    assert!(endpoints.connected().is_empty());
    let _ = std::fs::remove_dir_all(&folder);
}

#[test]
fn reasking_allowed_agents_asks_again_and_lets_them_work_after_allow() {
    let folder = build_folder("reask");
    let endpoints = start(&folder);
    endpoints.set_enabled(true);
    let mut projects = Projects::new();
    let (calls, answers) = stepped_agent(&endpoints, &folder);
    let connection = frames(|| {
        endpoints.take_events().into_iter().find_map(|e| match e {
            AppEvent::Ask { connection, .. } => Some(connection),
            AppEvent::Gone { .. } => None,
        })
    });
    endpoints.answer(connection, true);
    let call = json!({"name": "command_run", "arguments": {"id": "project.list"}});
    calls.send(call.clone()).unwrap();
    let first = frames(|| {
        endpoints.run_jobs(&mut projects);
        answers.try_recv().ok()
    })
    .expect("an answer");
    assert!(!is_error(&first), "{first}");
    assert_eq!(endpoints.connected(), vec![(connection, "Test agent".to_string())]);

    // Closing or replacing the last project with a remembered decision made calls wait again.
    endpoints.reask_allowed();
    assert!(endpoints.connected().is_empty());
    let (again, client) = frames(|| {
        endpoints.take_events().into_iter().find_map(|e| match e {
            AppEvent::Ask { connection, client } => Some((connection, client)),
            AppEvent::Gone { .. } => None,
        })
    });
    assert_eq!(again, connection);
    assert_eq!(client, "Test agent");
    endpoints.answer(connection, true);
    assert_eq!(endpoints.connected(), vec![(connection, "Test agent".to_string())]);
    calls.send(call).unwrap();
    let second = frames(|| {
        endpoints.run_jobs(&mut projects);
        answers.try_recv().ok()
    })
    .expect("an answer");
    assert!(!is_error(&second), "{second}");
    let _ = std::fs::remove_dir_all(&folder);
}

#[test]
fn a_denied_agent_is_disconnected_and_nothing_listens_while_agents_are_off() {
    let folder = build_folder("deny");
    let endpoints = start(&folder);
    let key = endpoint::build_key(&folder);
    // Off by default: nothing listens.
    let absent = endpoints.runtime().block_on(endpoint::connect(&key, Endpoint::Mcp));
    assert!(absent.is_err_and(|e| endpoint::is_absent(&e)));
    endpoints.set_enabled(true);
    let mut projects = Projects::new();
    let answers = agent(&endpoints, &folder, vec![json!({"name": "command_run", "arguments": {"id": "project.list"}})]);
    let connection = frames(|| {
        endpoints.take_events().into_iter().find_map(|e| match e {
            AppEvent::Ask { connection, .. } => Some(connection),
            AppEvent::Gone { .. } => None,
        })
    });
    endpoints.answer(connection, false);
    let answer = frames(|| {
        endpoints.run_jobs(&mut projects);
        answers.try_recv().ok()
    });
    if let Some(answer) = answer {
        assert!(is_error(&answer) && text(&answer).contains("did not allow"), "{answer}");
    }
    assert!(endpoints.connected().is_empty());
    let _ = std::fs::remove_dir_all(&folder);
}

/// Run against the packaged CLI and worker in an isolated endpoint folder.
#[cfg(windows)]
#[test]
#[ignore = "requires PRESSURE_TEST_PACKAGE with both Windows executables"]
fn studio_agent_controls_only_the_target_over_mcp() {
    use std::io::{BufRead, Write};
    use std::process::{Command, Stdio};
    let package = PathBuf::from(std::env::var_os("PRESSURE_TEST_PACKAGE").unwrap());
    // Attestation requires the test host, worker and CLI to be actual siblings.
    let host = std::env::current_exe().unwrap();
    if std::env::var_os("PRESSURE_TEST_CHILD").is_none() {
        let folder = std::env::temp_dir().join(format!("studio-agent-control-{}", std::process::id()));
        std::fs::create_dir(&folder).unwrap();
        for exe in ["pressure-runtime.exe", "suhina-cli.exe"] {
            std::fs::copy(package.join(exe), folder.join(exe)).unwrap();
        }
        let probe = folder.join("studio-probe.exe");
        std::fs::copy(host, &probe).unwrap();
        let result = Command::new(probe)
            .env("PRESSURE_TEST_CHILD", "1")
            .args(["--ignored", "--exact", "studio_agent_controls_only_the_target_over_mcp"])
            .status()
            .unwrap();
        std::fs::remove_dir_all(folder).unwrap();
        assert!(result.success());
        return;
    }
    let folder = host.parent().unwrap().to_path_buf();
    let endpoints = start(&folder);
    endpoints.set_enabled(true);
    // Every refusal closes that grant. Use a fresh MCP session and private journal per case.
    for (round, case) in ["devices", "cancel", "switch", "concurrent"].into_iter().enumerate() {
        let request = format!("{:016x}{round:016x}", std::process::id());
        let job = std::env::temp_dir().join(format!("pressure-task-{request}"));
        std::fs::create_dir(&job).unwrap();
        let base = folder.join(case);
        std::fs::create_dir(&base).unwrap();
        let mut projects = Projects::new();
        let id =
            projects.add(suhina_session::Session::new(suhina_session::blank_project()), Some("Probe".into())).unwrap();
        let info = projects.execute("project.info", &json!({})).unwrap();
        let scope = base.join("scope.json");
        std::fs::write(
            &scope,
            json!({"live":true,"task_key":"test-only","request_id":request,"job_dir":job,"provider":"Test agent",
            "project":id.0,"editor":info["editor_instance"],"identity":info["project_id"],"source":info["source"]})
            .to_string(),
        )
        .unwrap();
        let mut child = Command::new(folder.join("pressure-runtime.exe"))
            .args(["session"])
            .arg(scope)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = child.stdin.take().unwrap();
        let (tx, rx) = mpsc::channel();
        let stdout = child.stdout.take().unwrap();
        std::thread::spawn(move || {
            for line in std::io::BufReader::new(stdout).lines().map_while(Result::ok) {
                if tx.send(serde_json::from_str::<Value>(&line).unwrap()).is_err() {
                    break;
                }
            }
        });
        let mut send = |i: u32, name: &str, args: Value| {
            writeln!(
                input,
                "{}",
                json!({"jsonrpc":"2.0","id":i,"method":"tools/call","params":{"name":name,"arguments":args}})
            )
            .unwrap();
            input.flush().unwrap();
        };
        send(1, "studio_context", json!({}));
        let conn = frames(|| {
            endpoints.take_events().into_iter().find_map(|e| match e {
                AppEvent::Ask { connection, .. } => Some(connection),
                _ => None,
            })
        });
        assert_eq!(endpoints.run_jobs(&mut projects), 0);
        assert_eq!(endpoints.take_studio_key(conn).as_deref(), Some("test-only"));
        assert_eq!(endpoints.take_studio_key(conn), None);
        endpoints.answer(conn, true);
        let response = |projects: &mut Projects| {
            frames(|| {
                endpoints.run_jobs(projects);
                rx.try_recv().ok()
            })
        };
        let context = response(&mut projects);
        assert!(!is_error(&context), "{context}");
        let tracks = projects.execute("project.tracks", &json!({})).unwrap();
        assert_eq!(std::fs::read_to_string(job.join("progress")).unwrap(), "Reading");
        send(2, "studio_command", json!({"id":"track.setMute","params":{"tracks":[1],"mute":true}}));
        let reply = response(&mut projects);
        assert!(!is_error(&reply), "{reply}");
        let journal = || {
            std::fs::read_to_string(base.join("actions"))
                .unwrap()
                .lines()
                .map(|line| serde_json::from_str::<Value>(line).unwrap())
                .collect::<Vec<_>>()
        };
        let first_edit = journal();
        assert_eq!(first_edit.len(), 1);
        let receipt = &first_edit[0];
        assert_eq!(receipt["request_id"], request);
        assert_eq!(receipt["provider"], "Test agent");
        assert_eq!(receipt["project"], id.0);
        assert_eq!(receipt["outcome"], "verified");
        assert_eq!(receipt["before"][0]["name"], tracks[0]["name"]);
        assert_eq!(receipt["before"][0]["value"], false);
        assert_eq!(receipt["after"][0]["value"], true);
        assert_eq!(std::fs::read_to_string(job.join("progress")).unwrap(), "Verifying");
        assert!(!base.join("pending").exists());
        let mut expected = tracks.clone();
        expected[0]["mute"] = json!(true);
        assert_eq!(projects.execute("project.tracks", &json!({})).unwrap(), expected);
        if case == "devices" {
            send(8, "studio_command", json!({"id":"track.adjustVolume","params":{"tracks":[1],"db":-1.5}}));
            let changed = response(&mut projects);
            assert!(!is_error(&changed), "{changed}");
            let edits = journal();
            assert_eq!(edits[1]["before"][0]["unit"], "dB");
            assert_eq!(edits[1]["before"][0]["value"], 0.0);
            assert_eq!(edits[1]["after"][0]["value"], -1.5);
            send(3, "studio_command", json!({"id":"device.add","params":{"track":"main","id":"eq"}}));
            assert!(!is_error(&response(&mut projects)));
            assert_eq!(projects.get(id).unwrap().project().main_channel().unwrap().devices.len(), 1);
            send(6, "studio_context", json!({}));
            let ctx = response(&mut projects);
            let data: Value = serde_json::from_str(&text(&ctx)).unwrap();
            assert_eq!(data["main"][0]["name"], "EQ");
            let first = &data["main"][0]["params"][0];
            assert!(first["id"].is_string(), "{data}");
            send(
                7,
                "studio_command",
                json!({"id":"device.setParam","params":{"track":"main","device":0,"param":first["id"],"value":first["value"]}}),
            );
            assert!(!is_error(&response(&mut projects)));
            send(4, "studio_command", json!({"id":"track.delete","params":{"tracks":[1]}}));
            assert!(is_error(&response(&mut projects)));
            let edits = journal();
            assert_eq!(edits.len(), 4);
            assert!(edits.iter().all(|e| e["outcome"] == "verified"));
            assert_eq!(edits[2]["after"][0]["value"], json!(["EQ"]));
            assert_eq!(edits[3]["after"][0]["parameter"], first["id"]);
        } else {
            match case {
                "cancel" => std::fs::write(job.join("cancel"), "").unwrap(),
                "switch" => {
                    projects
                        .add(suhina_session::Session::new(suhina_session::blank_project()), Some("Other".into()))
                        .unwrap();
                }
                "concurrent" => {
                    projects.execute("track.setMute", &json!({"tracks":[2],"mute":true})).unwrap();
                    expected[1]["mute"] = json!(true);
                }
                _ => panic!("unexpected case"),
            }
            send(5, "studio_command", json!({"id":"track.setMute","params":{"tracks":[1],"mute":false}}));
            assert!(is_error(&response(&mut projects)));
            assert_eq!(projects.execute_in(Some(id), "project.tracks", &json!({})).unwrap(), expected);
            if case == "concurrent" {
                assert_eq!(journal()[1]["outcome"], "concurrent");
            } else {
                assert_eq!(journal(), first_edit);
            }
            if case == "switch" {
                assert_eq!(projects.execute("project.tracks", &json!({})).unwrap(), tracks);
            }
        }
        drop(input);
        assert!(child.wait().unwrap().success());
        std::fs::remove_dir_all(job).unwrap();
    }
}

/// No editor at handshake, followed by two desktop lifetimes and an in-place CLI swap.
#[cfg(windows)]
#[test]
#[ignore = "requires PRESSURE_TEST_PACKAGE"]
fn cold_attach_survives_a_package_swap_and_restart() {
    use std::io::{BufRead, Write};
    use std::process::{Command, Stdio};
    let dir = std::env::temp_dir().join(format!("studio-lifetime-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let exe = dir.join("suhina-cli.exe");
    let package = PathBuf::from(std::env::var_os("PRESSURE_TEST_PACKAGE").unwrap());
    std::fs::copy(package.join("suhina-cli.exe"), &exe).unwrap();
    let mut child =
        Command::new(&exe).args(["mcp", "--attach"]).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    let mut input = child.stdin.take().unwrap();
    let (tx, rx) = mpsc::channel();
    let out = child.stdout.take().unwrap();
    std::thread::spawn(move || {
        for line in std::io::BufReader::new(out).lines().map_while(Result::ok) {
            if tx.send(serde_json::from_str::<Value>(&line).unwrap()).is_err() {
                break;
            }
        }
    });
    let mut send = |v: Value| writeln!(input, "{v}").unwrap();
    let read = || rx.recv_timeout(Duration::from_secs(10)).unwrap();
    send(
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"clientInfo":{"name":"probe","version":"1"},"protocolVersion":"2025-06-18","capabilities":{}}}),
    );
    assert!(read()["result"]["serverInfo"].is_object());
    send(json!({"jsonrpc":"2.0","method":"notifications/initialized"}));
    send(json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}));
    assert!(read()["result"]["tools"].is_array());
    for round in 0..2 {
        let endpoints = start(&dir);
        endpoints.set_enabled(true);
        let mut projects = Projects::new();
        let title = format!("Lifetime {round}");
        projects.add(suhina_session::Session::new(suhina_session::blank_project()), Some(title.clone())).unwrap();
        send(
            json!({"jsonrpc":"2.0","id":3+round,"method":"tools/call","params":{"name":"command_run","arguments":{"id":"project.list","params":{}}}}),
        );
        let reply = frames(|| {
            for event in endpoints.take_events() {
                if let AppEvent::Ask { connection, .. } = event {
                    endpoints.answer(connection, true);
                }
            }
            endpoints.run_jobs(&mut projects);
            rx.try_recv().ok()
        });
        assert!(text(&reply).contains(&title), "{reply}");
        if round == 0 {
            std::fs::rename(&exe, dir.join("previous.exe")).unwrap();
            std::fs::copy(package.join("suhina-cli.exe"), &exe).unwrap();
        }
        drop(endpoints);
        std::thread::sleep(Duration::from_millis(250));
        send(json!({"jsonrpc":"2.0","method":"ping","id":10+round}));
        assert_eq!(read()["id"], 10 + round);
    }
    drop(input);
    assert!(child.wait().unwrap().success());
    std::fs::remove_dir_all(dir).unwrap();
}
