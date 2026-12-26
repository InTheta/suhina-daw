// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Headless editor QA. Real files, editor dispatch, workers and renders. A/B stays paused
//! so these tests never open the machine's default monitoring device.
use crate::App;
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
};
use suhina_session::{Session, blank_project};

struct Profile(PathBuf);

impl Profile {
    fn new() -> Self {
        let mut id = [0; 16];
        getrandom::fill(&mut id).unwrap();
        let path = std::env::temp_dir().join(format!("studio-demo-{:032x}", u128::from_le_bytes(id)));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for Profile {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn editor(dir: &Path) -> App {
    let mut app = App::new();
    app.set_session(Session::new(blank_project()), &[]);
    app.set_file_library(suhina_library::Library::new(Some(dir.to_owned())));
    app.settings.agents = true;
    app.engineer.studio_enabled = true;
    app.frame_ctx = Some(egui::Context::default());
    app
}

fn command(app: &mut App, id: &str, params: Value) -> Result<Value, String> {
    let target = app.studio_target().unwrap().0;
    app.studio_command(Some(target), id, &params)
}

fn control(app: &mut App, action: &str, review: &Value) -> Result<Value, String> {
    let mut params = json!({"action":action});
    if !review.is_null() {
        params["review"] = review.clone();
    }
    command(app, "studio.demoControl", params)
}

fn render(app: &mut App, action: &str, expected: &str) -> Value {
    let started = control(app, action, &Value::Null).unwrap();
    assert_eq!(started["pending"], true, "{started}");
    let session = app.projects.session_mut(None).unwrap();
    let engineer = &mut app.engineer;
    engineer.assistant.demo_wait(session, &mut engineer.master);
    let result = control(app, "status", &Value::Null).unwrap();
    assert_eq!(result["state"], expected, "{result}");
    assert_eq!(result["pending"], false);
    result
}

fn check_stems(session: &Session) {
    let project = session.project();
    assert_eq!(project.transport.tempo_bpm, 132.);
    for name in ["Kick", "Snare", "Hats", "Sub bass", "Cloud keys", "Signal"] {
        assert!(project.tracks.iter().any(|track| track.name == name), "missing {name}");
    }
    let lanes = project.arrangement.lanes.iter().filter(|lane| !lane.clips.is_empty()).collect::<Vec<_>>();
    assert_eq!(lanes.len(), 6);
    for lane in lanes {
        assert_eq!(lane.clips.len(), 1);
        let clip = &lane.clips[0];
        assert!(clip.start == 0. && !clip.audio.warped && (clip.length - 64.).abs() < 0.0001);
    }
    assert_eq!(session.audio().files.len(), 6);
    for audio in session.audio().files.values() {
        assert_eq!((audio.channels, audio.sample_rate, audio.frames()), (2, 48000, 1_396_364));
        assert!(audio.samples.iter().any(|s| s.abs() > 0.001));
    }
}

fn compare(app: &mut App) -> Value {
    let ready = render(app, "prepare", "ready");
    let review = &ready["review"];
    assert!(review.as_str().is_some_and(|s| !s.is_empty()));
    for action in ["a", "b", "a"] {
        let result = control(app, action, review).unwrap();
        let deck = &result["comparison"];
        assert_eq!(deck["side"], action.to_ascii_uppercase());
        assert_eq!(deck["playing"], false);
        assert_eq!(deck["matched"], true);
        assert_eq!(deck["pair"], true);
        let level = |i: usize| deck["sources"][i]["integrated_lufs"].as_f64().unwrap();
        let matched = |i: usize| level(i) + deck["gain_db"][i].as_f64().unwrap();
        assert!((level(0) - level(1)).abs() > 0.001, "EQ left both renders identical in loudness");
        assert!((matched(0) - matched(1)).abs() < 0.001);
    }
    review.clone()
}

fn exercise(dir: &Path) -> PathBuf {
    let mut app = editor(dir);
    let original = app.studio_target().unwrap().0;
    let started = command(&mut app, "studio.demoOpen", json!({})).unwrap();
    assert_eq!(started["pending"], true, "{started}");
    app.wait_demo();
    let state = command(&mut app, "studio.demoState", json!({})).unwrap();
    assert_eq!(state["state"], "ready", "{state}");
    let session = app.session().unwrap();
    let path = session.source().unwrap().to_owned();
    assert!(path.starts_with(dir) && path.ends_with("Night Signal.suhina"));
    let saved = fs::read(&path).unwrap();
    let doc: Value = serde_json::from_slice(&saved).unwrap();
    for part in doc["project"]["contents"].as_array().unwrap() {
        let audio = &part["lanes"][0]["audio"];
        assert!(audio["absolute_file"].is_null());
        assert_eq!(Path::new(audio["file"].as_str().unwrap()).components().count(), 1);
    }
    check_stems(session);
    let mut before = session.project().clone();
    let undo = session.undo_steps().0;
    assert!(before.main_channel().unwrap().devices.is_empty());
    assert!(control(&mut app, "prepare", &Value::Null).is_err());
    let measured = render(&mut app, "measure", "measured");
    let metrics = &measured["metrics"];
    assert!(metrics["integrated_lufs"].is_number() && metrics["true_peak_dbtp"].is_number());
    eprintln!("{} measured {metrics}", path.display());

    let first = compare(&mut app);
    let discarded = control(&mut app, "discard", &first).unwrap();
    assert_eq!(discarded["state"], "discarded");
    assert!(discarded["comparison"].is_null());
    let history = command(&mut app, "studio.masterHistory", json!({})).unwrap();
    let first_report = &history["reviews"][0];
    assert_eq!(first_report["outcome"], "discarded");
    assert!(first_report["text"].as_str().unwrap().contains("Measured alignment"));
    assert_ne!(first_report["id"], first);
    assert!(app.studio_command(Some(original), "studio.masterExport", &json!({"id":first_report["id"]})).is_err());
    assert_eq!(app.session().unwrap().project(), &before);
    assert_eq!(app.session().unwrap().undo_steps().0, undo);

    let second = compare(&mut app);
    assert_ne!(first, second);
    assert!(control(&mut app, "apply", &first).is_err());
    let blind = control(&mut app, "blind", &second).unwrap();
    assert_eq!(blind["comparison"]["blind"], true);
    assert!(blind["comparison"].get("sources").is_none());
    assert!(command(&mut app, "studio.masterHistory", json!({})).is_err());
    assert!(command(&mut app, "studio.masterExport", json!({"id":first_report["id"]})).is_err());
    assert!(command(&mut app, "studio.masterAccept", json!({"review":second})).is_err());
    assert!(control(&mut app, "apply", &second).is_err());
    let revealed = control(&mut app, "reveal", &second).unwrap();
    assert_eq!(revealed["comparison"]["blind"], false);
    let apply = json!({"action":"apply","review":second});
    assert!(app.studio_command(Some(original), "studio.demoControl", &apply).is_err());
    assert_eq!(app.session().unwrap().project(), &before);
    let accepted = control(&mut app, "apply", &second).unwrap();
    assert_eq!(accepted["state"], "accepted");
    assert_eq!(accepted["canUndo"], true);
    let session = app.session().unwrap();
    assert_eq!(session.undo_steps().0, undo + 1);
    assert_eq!(session.project().main_channel().unwrap().devices.len(), 1);
    let undone = control(&mut app, "undo", &accepted["review"]).unwrap();
    assert_eq!(undone["state"], "undone");
    assert_eq!(undone["canUndo"], false);
    let history = command(&mut app, "studio.masterHistory", json!({})).unwrap();
    let entries = history["reviews"].as_array().unwrap();
    assert_eq!(entries.len(), 3);
    assert_eq!(&entries[2], first_report);
    assert_eq!(entries[0]["outcome"], "undone");
    assert_eq!(entries[1]["outcome"], "accepted");
    assert_ne!(entries[0]["id"], entries[1]["id"]);
    assert_eq!(
        entries[0]["text"].as_str().unwrap().lines().skip(1).collect::<Vec<_>>(),
        entries[1]["text"].as_str().unwrap().lines().skip(1).collect::<Vec<_>>()
    );
    assert!(control(&mut app, "undo", &second).is_err());
    let session = app.session().unwrap();
    assert_eq!(session.undo_steps().0, undo);
    // Undo deliberately keeps the high-water mark so later edits cannot recycle device IDs.
    before.next_id = session.project().next_id;
    assert_eq!(session.project(), &before);
    assert_eq!(fs::read(&path).unwrap(), saved);
    path
}

#[test]
fn offline_demo_rejects_replaced_session_in_same_tab() {
    let profile = Profile::new();
    let mut app = editor(&profile.0);
    let original = app.studio_target().unwrap();
    command(&mut app, "studio.demoOpen", json!({})).unwrap();
    assert!(command(&mut app, "studio.demoOpen", json!({})).is_err());
    *app.projects.session_mut(None).unwrap() = Session::new(blank_project());
    let replacement = app.studio_target().unwrap();
    assert_eq!(original.0, replacement.0);
    assert_ne!(original.1, replacement.1);
    app.wait_demo();
    let state = command(&mut app, "studio.demoState", json!({})).unwrap();
    assert_eq!(state["state"], "failed", "{state}");
    assert_eq!(app.studio_target(), Some(replacement));
    assert!(app.session().unwrap().source().is_none());
    assert!(control(&mut app, "measure", &Value::Null).is_err());
}

#[test]
fn offline_demo_two_profiles() {
    let first = Profile::new();
    let second = Profile::new();
    let path = exercise(&first.0);
    // Relocate the whole session before reopening so absolute references cannot mask missing media.
    let moved = second.0.join("Transferred");
    let folder = path.parent().unwrap();
    assert!(folder.starts_with(&first.0) && folder != first.0);
    fs::rename(folder, &moved).unwrap();
    drop(first);
    let (mut reopened, warnings) = Session::open(&moved.join("Night Signal.suhina")).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    let (pool, warnings) = suhina_media::load_project_audio(reopened.project(), &moved);
    assert!(warnings.is_empty(), "{warnings:?}");
    reopened.set_audio(pool);
    assert_eq!(reopened.master_reviews().len(), 0);
    check_stems(&reopened);
    drop(reopened);
    let fresh = Profile::new();
    exercise(&fresh.0);
}

#[test]
#[ignore = "Set PRESSURE_DEMO_EXPORT to a new absolute directory to keep the generated demo"]
fn offline_demo_export_profile() {
    let path = PathBuf::from(std::env::var_os("PRESSURE_DEMO_EXPORT").unwrap());
    assert!(path.is_absolute());
    fs::create_dir(&path).unwrap();
    eprintln!("Saved demo project at {}", exercise(&path).display());
}

/// Generate original presentation frames by driving the same editor and renderer.
#[test]
#[ignore = "Requires a graphics adapter and a fresh PRESSURE_DEMO_FRAMES directory"]
fn offline_demo_presentation() {
    let dir = PathBuf::from(std::env::var_os("PRESSURE_DEMO_FRAMES").unwrap());
    assert!(dir.is_absolute());
    fs::create_dir(&dir).unwrap();
    let mut app = editor(&dir);
    let mut settings = app.settings().clone();
    settings.theme = "suhina-studio".into();
    settings.animations = false;
    app.set_settings(&app.frame_ctx.clone().unwrap(), settings);
    let mut h = egui_kittest::Harness::builder()
        .allow_missing_glyphs()
        .with_size((1280., 720.))
        .with_pixels_per_point(1.5)
        .wgpu()
        .build_ui_state(|ui, app: &mut App| app.ui(ui), app);
    crate::kit::theme::install(&h.ctx);
    h.run_steps(4);
    command(h.state_mut(), "studio.demoOpen", json!({})).unwrap();
    h.state_mut().wait_demo();
    let shot = |h: &mut egui_kittest::Harness<'_, App>, name: &str| {
        h.run_steps(5);
        h.render().unwrap().save(dir.join(format!("{name}.png"))).unwrap();
    };
    shot(&mut h, "start");
    command(h.state_mut(), "studio.workspace", json!({"view":"arrangement"})).unwrap();
    shot(&mut h, "arrangement");
    command(h.state_mut(), "studio.workspace", json!({"view":"mastering"})).unwrap();
    render(h.state_mut(), "measure", "measured");
    shot(&mut h, "measured");
    let ready = render(h.state_mut(), "prepare", "ready");
    fs::write(dir.join("pair.json"), ready.to_string()).unwrap();
    let ticket = &ready["review"];
    for action in ["a", "b", "blind", "reveal"] {
        control(h.state_mut(), action, ticket).unwrap();
        shot(&mut h, action);
    }
    control(h.state_mut(), "apply", ticket).unwrap();
    shot(&mut h, "applied");
    h.state_mut().projects.session_mut(None).unwrap().save(&dir.join("EQ.suhina"), true).unwrap();
    control(h.state_mut(), "undo", ticket).unwrap();
    shot(&mut h, "undone");
}

#[test]
fn offline_demo_local_entry_works_without_agent_access() {
    let profile = Profile::new();
    let mut app = editor(&profile.0);
    app.settings.agents = false;
    assert!(command(&mut app, "studio.demoOpen", json!({})).is_err());
    app.engineer.demo.requested = true;
    app.poll_demo();
    app.wait_demo();
    let target = app.studio_target().unwrap();
    app.engineer.reset_capture(Some((Some(target.0), target.1)));
    assert_eq!(app.engineer.demo.owner, Some(target));
    assert!(!app.settings.agents);
    check_stems(app.session().unwrap());
}
