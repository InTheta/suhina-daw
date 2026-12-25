// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Device changes against a mutable fake inventory. No audio hardware or user profile files.
use super::*;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use suhina_session::{
    AudioSystem, InputChoice, LiveOutput, Player,
    audio::{DeviceInfo, Opened},
    blank_project,
};

const USB: &str = "USB 2+";
const DEFAULT: &str = "Speakers";
const NAME: &str = "Tracking 2";

struct Directory(PathBuf);

impl Directory {
    fn new() -> Self {
        let mut id = [0; 16];
        getrandom::fill(&mut id).unwrap();
        let dir = std::env::temp_dir().join(format!("studio-qa-{:032x}", u128::from_le_bytes(id)));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }

    fn file(&self) -> PathBuf {
        self.0.join("studio-audio-profiles.json")
    }
}

impl Drop for Directory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[derive(Default)]
struct Inventory {
    asio: bool,
    missing: bool,
    reject: bool,
    wrong_route: bool,
    attempts: Vec<OutputChoice>,
}

#[derive(Default)]
struct Driver(Mutex<Inventory>);
struct Stream(OutputInfo);

impl LiveOutput for Stream {
    fn info(&self) -> OutputInfo {
        self.0.clone()
    }
}

impl AudioSystem for Driver {
    fn hosts(&self) -> Vec<HostInfo> {
        let device = |name: &str| DeviceInfo {
            name: name.into(),
            default: name == DEFAULT,
            channels: 2,
            sample_rates: vec![48000],
            default_sample_rate: Some(48000),
            buffer_sizes: vec![128, 512],
            ..Default::default()
        };
        let mut devices = vec![device(DEFAULT)];
        let state = self.0.lock().unwrap();
        if !state.missing {
            devices.push(device(USB));
        }
        let name = if state.asio { "ASIO" } else { "WASAPI" };
        vec![HostInfo { name: name.into(), default: true, devices, ..Default::default() }]
    }

    fn open(
        &self,
        project: &suhina_engine::model::Project,
        audio: &suhina_engine::AudioPool,
        _: &suhina_engine::DeviceAssets,
        choice: &OutputChoice,
        _: Option<Player>,
    ) -> Result<Opened, String> {
        let mut state = self.0.lock().unwrap();
        state.attempts.push(choice.clone());
        let usb = choice.device.as_deref() == Some(USB);
        if usb && (state.reject || state.missing) {
            return Err("Driver refused USB".into());
        }
        let info = OutputInfo {
            host: if state.asio { "ASIO" } else { "WASAPI" }.into(),
            exclusive: state.asio,
            device: if usb && !state.wrong_route { USB } else { DEFAULT }.into(),
            channels: 2,
            requested_sample_rate: choice.sample_rate,
            requested_buffer_frames: choice.buffer_frames,
            sample_rate: 48000,
            engine_block: choice.buffer_frames.unwrap_or(512),
            buffer_frames: 480,
            ..Default::default()
        };
        drop(state);
        let mut renderer = suhina_engine::Renderer::stopped(project, audio, 48000, suhina_session::devices())
            .map_err(|e| e.to_string())?;
        Ok(Opened {
            player: Player::with_output(renderer.controller(), None, Arc::new(Stream(info))),
            notice: None,
            plugins_kept: true,
        })
    }
}

fn editor(dir: &Path) -> (App, Arc<Driver>) {
    let mut app = App::new();
    let driver = Arc::new(Driver::default());
    app.set_session(Session::new(blank_project()), &[]);
    app.projects.set_audio_system(driver.clone());
    app.projects.set_output_choice(OutputChoice::default());
    app.settings.set_output_choice(app.projects.output_choice());
    app.projects.open_output(None).unwrap();
    app.settings.agents = true;
    app.engineer.studio_enabled = true;
    app.set_file_library(suhina_library::Library::new(Some(dir.to_path_buf())));
    app.frame_ctx = Some(Context::default());
    (app, driver)
}

fn command(app: &mut App, id: &str, params: Value) -> Result<Value, String> {
    let target = app.studio_target().unwrap().0;
    app.studio_command(Some(target), id, &params)
}

fn propose(app: &mut App) -> Result<Value, String> {
    command(
        app,
        "studio.latencyPropose",
        json!({
            "device": USB, "sampleRate": 48000, "bufferFrames": 128, "saveAs": NAME
        }),
    )
}

fn apply(app: &mut App) -> &'static str {
    let p = app.engineer.workspace.latency.take().unwrap();
    app.apply_latency(&p)
}

#[test]
fn switch_is_reviewed_then_persisted_and_recalled_in_a_fresh_editor() {
    let dir = Directory::new();
    let (mut app, driver) = editor(&dir.0);
    let pending = propose(&mut app).unwrap();
    assert_eq!(pending["state"], "pending");
    assert_eq!(pending["device"], USB);
    assert_eq!(pending["previous"]["device"], DEFAULT);
    assert_eq!(driver.0.lock().unwrap().attempts.len(), 1);
    assert!(!dir.file().exists());
    assert_eq!(apply(&mut app), "applied");
    let live = app.review_output().unwrap();
    assert_eq!(live.device, USB);
    assert_eq!(live.engine_block, 128);
    assert_eq!(live.buffer_frames, 480);
    assert_eq!(app.settings.output_choice().device.as_deref(), Some(USB));
    assert_eq!(app.settings.output_choice(), *app.projects.output_choice());
    let text = app.take_changed_settings().unwrap().to_text();
    let (restored, _) = crate::settings::Settings::from_text(&text);
    assert_eq!(restored.output_choice(), *app.projects.output_choice());
    drop(app);

    let saved = fs::read(dir.file()).unwrap();
    let (mut app, driver) = editor(&dir.0);
    let listed = command(&mut app, "studio.latencyProfiles", json!({})).unwrap();
    assert_eq!(listed["profiles"][0]["name"], NAME);
    assert_eq!(listed["profiles"][0]["available"], true);
    let recall = json!({"profile":NAME});
    command(&mut app, "studio.latencyPropose", recall.clone()).unwrap();
    driver.0.lock().unwrap().missing = true;
    assert_eq!(apply(&mut app), "stale");
    let listed = command(&mut app, "studio.latencyProfiles", json!({})).unwrap();
    assert_eq!(listed["profiles"][0]["available"], false);
    assert!(command(&mut app, "studio.latencyPropose", recall.clone()).is_err());
    assert_eq!(driver.0.lock().unwrap().attempts.len(), 1);
    driver.0.lock().unwrap().missing = false;
    command(&mut app, "studio.latencyPropose", recall).unwrap();
    assert_eq!(apply(&mut app), "applied");
    assert_eq!(app.review_output().unwrap().device, USB);
    assert_eq!(fs::read(dir.file()).unwrap(), saved);
}

#[test]
fn unwritable_profile_store_reports_unsaved_without_reopening_twice() {
    let dir = Directory::new();
    let (mut app, driver) = editor(&dir.0);
    propose(&mut app).unwrap();
    // A directory cannot be opened for writing as the catalog lock, even under elevated CI.
    fs::create_dir(dir.file().with_extension("lock")).unwrap();
    assert_eq!(apply(&mut app), "applied_unsaved");
    assert_eq!(driver.0.lock().unwrap().attempts.len(), 2);
    assert_eq!(app.review_output().unwrap().device, USB);
    assert_eq!(app.settings.output_choice().device.as_deref(), Some(USB));
    assert!(!dir.file().exists());
}

#[test]
fn failed_or_misdirected_switch_restores_automatic_defaults_and_input_memory() {
    for wrong_route in [false, true] {
        let dir = Directory::new();
        let (mut app, driver) = editor(&dir.0);
        let before = app.projects.device_inputs().clone();
        propose(&mut app).unwrap();
        {
            let mut state = driver.0.lock().unwrap();
            state.reject = !wrong_route;
            state.wrong_route = wrong_route;
        }
        assert_eq!(apply(&mut app), "rolled_back");
        let state = driver.0.lock().unwrap();
        assert_eq!(state.attempts.len(), 3);
        assert_eq!(state.attempts[1].device.as_deref(), Some(USB));
        assert_eq!(state.attempts[2], OutputChoice::default());
        drop(state);
        assert_eq!(app.projects.output_choice(), &OutputChoice::default());
        assert_eq!(app.settings.output_choice(), OutputChoice::default());
        assert_eq!(app.projects.device_inputs(), &before);
        let restored = app.review_output().unwrap();
        assert_eq!(restored.device, DEFAULT);
        assert_eq!(restored.engine_block, 512);
        assert!(!dir.file().exists());
    }
}

#[test]
fn asio_is_exclusive_even_when_the_wasapi_preference_is_off() {
    let dir = Directory::new();
    let (mut app, driver) = editor(&dir.0);
    driver.0.lock().unwrap().asio = true;
    app.projects.set_output_choice(OutputChoice { host: Some("ASIO".into()), ..Default::default() });
    app.settings.set_output_choice(app.projects.output_choice());
    app.projects.reopen_output().unwrap();
    assert!(app.review_output().unwrap().exclusive);
    assert!(!app.projects.output_choice().exclusive);
    propose(&mut app).unwrap();
    assert_eq!(apply(&mut app), "applied");
    let live = app.review_output().unwrap();
    assert_eq!(live.host, "ASIO");
    assert_eq!(live.device, USB);
    assert!(live.exclusive);
    assert!(!app.settings.output_choice().exclusive);
}

#[test]
fn same_output_cannot_retry_a_missing_microphone_during_a_format_change() {
    let dir = Directory::new();
    let (mut app, driver) = editor(&dir.0);
    // A failed input can leave the output open and the input preference intact.
    let choice = OutputChoice { input: InputChoice::Named("Offline mic".into()), ..Default::default() };
    app.projects.set_output_choice(choice.clone());
    app.settings.set_output_choice(&choice);
    let request = json!({"sampleRate":48000,"bufferFrames":128});
    assert!(command(&mut app, "studio.latencyPropose", request).is_err());
    assert_eq!(driver.0.lock().unwrap().attempts.len(), 1);
    assert_eq!(app.projects.output_choice(), &choice);
    assert!(!dir.file().exists());
}

#[test]
fn remembered_microphone_blocks_output_only_review_even_if_added_after_proposal() {
    let dir = Directory::new();
    let (mut app, driver) = editor(&dir.0);
    propose(&mut app).unwrap();
    let key = OutputChoice { device: Some(USB.into()), ..Default::default() }.device_key();
    let mut inputs = app.projects.device_inputs().clone();
    inputs.entry(key).or_default().input = InputChoice::Named("Mic".into());
    app.projects.set_device_inputs(inputs.clone());
    assert_eq!(apply(&mut app), "stale");
    assert!(propose(&mut app).is_err());
    assert_eq!(driver.0.lock().unwrap().attempts.len(), 1);
    assert_eq!(app.projects.device_inputs(), &inputs);
    assert!(!dir.file().exists());
}
