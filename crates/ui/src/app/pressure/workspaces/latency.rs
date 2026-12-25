// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Agents can request an output review. Only the editor's Apply button can reopen audio.
use super::*;
use crate::{App, app::Status};
use suhina_session::{OutputChoice, OutputInfo, audio::HostInfo};

#[derive(Clone, Copy, PartialEq, Debug)]
struct Profile {
    rate: u32,
    frames: u32,
}

impl Profile {
    fn parse(params: &Value) -> Result<Self, String> {
        let (Some(rate @ (44100 | 48000 | 88200 | 96000)), Some(frames @ (64 | 128 | 256 | 480 | 512 | 1024))) =
            (params["sampleRate"].as_u64(), params["bufferFrames"].as_u64())
        else {
            return Err("Choose a supported sampleRate and bufferFrames".into());
        };
        if params.as_object().is_none_or(|o| o.len() != 2) {
            return Err("Only sampleRate and bufferFrames can be proposed".into());
        }
        Ok(Self { rate: rate as u32, frames: frames as u32 })
    }

    fn supported(self, hosts: &[HostInfo], output: &OutputInfo, choice: &OutputChoice) -> bool {
        let Some(host) = hosts.iter().find(|h| {
            h.name == output.host && h.error.is_none() && choice.host.as_ref().map_or(h.default, |name| *name == h.name)
        }) else {
            return false;
        };
        let Some(device) = host
            .devices
            .iter()
            .find(|d| d.name == output.device && choice.device.as_ref().map_or(d.default, |name| *name == d.name))
        else {
            return false;
        };
        // Shared WASAPI accepts an arbitrary engine block. Its fixed callback period
        // can be 480 even though the Settings menu lists only powers of two.
        (device.sample_rates.contains(&self.rate) || device.default_sample_rate == Some(self.rate))
            && (device.buffer_sizes.contains(&self.frames)
                || (host.name == "WASAPI" && !choice.exclusive && self.frames == 480))
    }
}

pub(super) struct Proposal {
    target: Target,
    source: Option<std::path::PathBuf>,
    history: (usize, u64),
    changes: u64,
    edits: u64,
    opened: u64,
    previous: OutputChoice,
    output: OutputInfo,
    profile: Profile,
    review: String,
    state: &'static str,
    started: Instant,
}

fn same_route(a: &OutputInfo, b: &OutputInfo) -> bool {
    !b.failed
        && !b.fallback
        && a.host == b.host
        && a.device == b.device
        && a.input == b.input
        && a.input_channels == b.input_channels
        && a.channels == b.channels
        && a.cue_pair == b.cue_pair
        && a.exclusive == b.exclusive
}

impl App {
    fn review_output(&self) -> Result<OutputInfo, String> {
        let s = self.session().ok_or("Project closed")?;
        if !self.studio_enabled()
            || !self.settings.agents
            || self.dialog_holds_actions()
            || self.settings_open
            || self.pending_drop.is_some()
            || self.engineer.benchmark.is_some()
            || self.engineer.workspace.task.is_some()
            || self.engineer.assistant.locked()
            || self.engineer.master.monitor_open()
            || self.engineer.cue_owner.is_some()
            || self.engineer.studio.cue.is_some()
            || self.browser.preview_pending()
            || self.browser.previewing.is_some()
            || s.ara_preview().is_some()
            || master::blocked(s)
            || s.has_unsaved_changes()
            || s.player().is_some_and(|p| p.preview_monitor().playing() || p.monitor().pending_jump().is_some())
        {
            return Err(
                "Save the project, stop transport, recording and previews, and finish editor tasks first".into()
            );
        }
        self.projects.ensure_output_can_close().map_err(String::from)?;
        s.player()
            .and_then(|p| p.output_info())
            .filter(|o| !o.failed && !o.fallback && o.sample_rate > 0 && o.engine_block > 0)
            .ok_or_else(|| "Open a working audio output first".into())
    }

    fn check_device(&self, profile: Profile, output: &OutputInfo) -> Result<(), String> {
        let system = self.projects.audio_system().ok_or("No audio system")?;
        if !profile.supported(&system.hosts(), output, self.projects.output_choice()) {
            return Err("The current device does not offer this profile".into());
        }
        Ok(())
    }

    fn fresh_latency(&self, p: &Proposal) -> bool {
        p.started.elapsed() < Duration::from_secs(120)
            && self.studio_target() == Some(p.target)
            && self.projects.outputs_opened() == p.opened
            && self.projects.output_choice() == &p.previous
            && self.session().is_some_and(|s| {
                s.source() == p.source.as_deref()
                    && s.undo_steps() == p.history
                    && s.change_count() == p.changes
                    && s.rack().periodic_snapshot_stats().confirmed_changes == p.edits
            })
            && self.review_output().is_ok_and(|o| {
                same_route(&p.output, &o)
                    && o.sample_rate == p.output.sample_rate
                    && o.engine_block == p.output.engine_block
            })
    }

    fn expire_latency(&mut self) {
        if let Some(p) = self.engineer.workspace.latency.as_ref()
            && p.state == "pending"
            && !self.fresh_latency(p)
            && let Some(review) = self.engineer.workspace.latency.as_mut()
        {
            review.state = "stale";
        }
    }

    pub(super) fn latency_command(&mut self, target: Target, id: &str, params: &Value) -> Result<Value, String> {
        self.expire_latency();
        match id {
            "studio.latencyPropose" => {
                let profile = Profile::parse(params)?;
                if self.engineer.workspace.latency.as_ref().is_some_and(|p| p.state == "pending") {
                    return Err("A latency review is already open".into());
                }
                let ctx = self.frame_ctx.as_ref().ok_or("Editor is starting")?;
                let output = self.review_output()?;
                self.check_device(profile, &output)?;
                let s = self.session().ok_or("Project closed")?;
                let mut bytes = [0; 16];
                getrandom::fill(&mut bytes).map_err(|_| "Could not create review ID")?;
                self.engineer.workspace.latency = Some(Proposal {
                    target,
                    source: s.source().map(ToOwned::to_owned),
                    history: s.undo_steps(),
                    changes: s.change_count(),
                    edits: s.rack().periodic_snapshot_stats().confirmed_changes,
                    opened: self.projects.outputs_opened(),
                    previous: self.projects.output_choice().clone(),
                    output,
                    profile,
                    review: format!("{:032x}", u128::from_le_bytes(bytes)),
                    state: "pending",
                    started: Instant::now(),
                });
                ctx.request_repaint();
            }
            "studio.latencyCancel" => {
                let p = self
                    .engineer
                    .workspace
                    .latency
                    .as_mut()
                    .filter(|p| {
                        p.target == target
                            && p.state == "pending"
                            && params.as_object().is_some_and(|o| o.len() == 1)
                            && params["review"].as_str() == Some(p.review.as_str())
                    })
                    .ok_or("No matching pending review")?;
                p.state = "cancelled";
                if let Some(ctx) = &self.frame_ctx {
                    ctx.request_repaint();
                }
            }
            "studio.latencyStatus" if params == &json!({}) => {}
            _ => return Err("Invalid latency request".into()),
        }
        let Some(p) = self.engineer.workspace.latency.as_ref().filter(|p| p.target == target) else {
            return Ok(json!({"project":target.0,"state":"idle"}));
        };
        Ok(json!({"project":target.0,"state":p.state,"review":p.review,
            "sampleRate":p.profile.rate,"bufferFrames":p.profile.frames,
            "previous": {"sampleRate":p.output.sample_rate,"engineBlock":p.output.engine_block,
                         "callbackFrames":p.output.buffer_frames}}))
    }

    fn apply_latency(&mut self, p: &Proposal) -> &'static str {
        if p.state != "pending"
            || !self.fresh_latency(p)
            || self.check_device(p.profile, &p.output).is_err()
            || !self.fresh_latency(p)
        {
            return "stale";
        }
        let params = json!({"sampleRate":p.profile.rate,"bufferFrames":p.profile.frames});
        let Ok(next) = p.previous.with_params(&params) else { return "stale" };
        if self.reopen_checked(&params, &next, &p.output, p.profile) {
            self.settings.set_output_choice(&next);
            self.settings_changed = true;
            self.status = Status::Done("Applied audio latency settings".into());
            return "applied";
        }
        // setOutput retains a failed choice for retry. Restore even a previous
        // automatic setting (zero) and verify the live route after reopening.
        let old = json!({"sampleRate":p.previous.sample_rate.unwrap_or(0),
            "bufferFrames":p.previous.buffer_frames.unwrap_or(0)});
        if self.reopen_checked(
            &old,
            &p.previous,
            &p.output,
            Profile { rate: p.output.sample_rate, frames: p.output.engine_block },
        ) {
            self.status = Status::Error("Audio change failed. Restored the previous output.".into());
            "rolled_back"
        } else {
            self.status = Status::Error("Failed to restore audio. Check Settings > Audio before playing.".into());
            "failed"
        }
    }

    fn reopen_checked(
        &mut self,
        params: &Value,
        expected: &OutputChoice,
        route: &OutputInfo,
        profile: Profile,
    ) -> bool {
        self.projects.execute("audio.setOutput", params).is_ok()
            && self.projects.output_choice() == expected
            && self.session().and_then(Session::player).and_then(|p| p.output_info()).is_some_and(|o| {
                same_route(route, &o) && o.sample_rate == profile.rate && o.engine_block == profile.frames
            })
    }

    pub(super) fn latency_dialog(&mut self) {
        self.expire_latency();
        let Some(p) = self.engineer.workspace.latency.as_ref().filter(|p| p.state == "pending") else { return };
        let Some(ctx) = self.frame_ctx.as_ref() else { return };
        ctx.request_repaint_after(Duration::from_secs(120).saturating_sub(p.started.elapsed()));
        let modal = crate::kit::floating::modal(ctx, egui::Id::unique(("latency-review", &p.review))).show(ctx, |ui| {
            ui.set_width(390.);
            ui.heading("Apply audio settings for all projects?");
            ui.label(format!("An agent requested a change on {} / {}.", p.output.host, p.output.device));
            ui.label(format!(
                "Current rate {} Hz, engine block {} frames, last device callback {} frames.",
                p.output.sample_rate, p.output.engine_block, p.output.buffer_frames
            ));
            ui.label(format!("Requested rate {} Hz and block {} frames.", p.profile.rate, p.profile.frames));
            ui.label("Applying reopens audio and may restart plug-ins. The driver may keep a different callback size.");
            ui.horizontal(|ui| {
                if button_if(ui, "Decline", true).clicked() {
                    Some(false)
                } else if button_if(ui, "Apply", true).clicked() {
                    Some(true)
                } else {
                    None
                }
            })
            .inner
        });
        if modal.inner.is_none() && !modal.should_close() {
            return;
        }
        let Some(mut p) = self.engineer.workspace.latency.take() else { return };
        p.state = if modal.inner == Some(true) { self.apply_latency(&p) } else { "declined" };
        self.engineer.workspace.latency = Some(p);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use suhina_session::{
        AudioSystem, LiveOutput, Player,
        audio::{DeviceInfo, Opened},
        blank_project,
    };

    struct System;
    struct Live(OutputChoice);
    impl LiveOutput for Live {
        fn info(&self) -> OutputInfo {
            OutputInfo {
                host: "WASAPI".into(),
                device: "Speakers".into(),
                sample_rate: 48000,
                engine_block: self.0.buffer_frames.unwrap_or(1024),
                buffer_frames: 480,
                ..Default::default()
            }
        }
    }
    impl AudioSystem for System {
        fn hosts(&self) -> Vec<HostInfo> {
            vec![HostInfo {
                name: "WASAPI".into(),
                default: true,
                devices: vec![DeviceInfo {
                    name: "Speakers".into(),
                    default: true,
                    sample_rates: vec![48000],
                    buffer_sizes: vec![256, 512],
                    ..Default::default()
                }],
                ..Default::default()
            }]
        }
        fn open(
            &self,
            project: &suhina_engine::model::Project,
            audio: &suhina_engine::AudioPool,
            _: &suhina_engine::DeviceAssets,
            choice: &OutputChoice,
            _: Option<Player>,
        ) -> Result<Opened, String> {
            if choice.buffer_frames == Some(256) {
                return Err("Rejected block".into());
            }
            let mut renderer = suhina_engine::Renderer::stopped(project, audio, 48000, suhina_session::devices())
                .map_err(|e| e.to_string())?;
            Ok(Opened {
                player: Player::with_output(renderer.controller(), None, Arc::new(Live(choice.clone()))),
                notice: None,
                plugins_kept: true,
            })
        }
    }
    fn setup() -> Result<(App, u32), String> {
        let mut app = App::new();
        app.set_session(Session::new(blank_project()), &[]);
        app.projects.set_audio_system(Arc::new(System));
        app.projects.set_output_choice(OutputChoice::default());
        app.projects.open_output(None).map_err(String::from)?;
        app.settings.agents = true;
        app.engineer.studio_enabled = true;
        app.frame_ctx = Some(Context::default());
        let id = app.studio_target().ok_or("Missing project")?.0;
        Ok((app, id))
    }

    #[test]
    fn only_local_apply_can_change_the_output() {
        let (mut app, id) = setup().unwrap();
        let requested = json!({"sampleRate":48000,"bufferFrames":480});
        let count = app.projects.outputs_opened();
        for bad in [
            json!({"sampleRate":48000,"bufferFrames":480,"device":"Other"}),
            json!({"sampleRate":44100,"bufferFrames":480}),
            json!({"sampleRate":48000,"bufferFrames":1}),
        ] {
            assert!(app.studio_command(Some(id), "studio.latencyPropose", &bad).is_err());
        }
        let reply = app.studio_command(Some(id), "studio.latencyPropose", &requested).unwrap();
        assert_eq!(reply["state"], "pending");
        assert!(app.studio_command(Some(id), "studio.latencyPropose", &requested).is_err());
        assert!(app.studio_command(Some(id), "studio.latencyCancel", &json!({"review":"wrong"})).is_err());
        let cancel = json!({"review":reply["review"]});
        assert_eq!(app.studio_command(Some(id), "studio.latencyCancel", &cancel).unwrap()["state"], "cancelled");
        assert!(app.studio_command(Some(id), "studio.latencyCancel", &cancel).is_err());
        app.studio_command(Some(id), "studio.latencyPropose", &requested).unwrap();
        let proposal = app.engineer.workspace.latency.take().unwrap();
        app.browser.previewing = Some("preview".into());
        assert_eq!(app.apply_latency(&proposal), "stale");
        app.browser.previewing = None;
        assert_eq!(app.projects.outputs_opened(), count);
        app.studio_command(Some(id), "studio.latencyPropose", &requested).unwrap();
        let proposal = app.engineer.workspace.latency.take().unwrap();
        assert_eq!(app.apply_latency(&proposal), "applied");
        assert_eq!(app.settings.output_choice().buffer_frames, Some(480));
        assert_eq!(app.apply_latency(&proposal), "stale");
    }

    #[test]
    fn changed_output_or_project_cannot_reuse_a_review() {
        let (mut app, id) = setup().unwrap();
        let requested = json!({"sampleRate":48000,"bufferFrames":480});
        app.studio_command(Some(id), "studio.latencyPropose", &requested).unwrap();
        app.projects.reopen_output().unwrap();
        let status = app.studio_command(Some(id), "studio.latencyStatus", &json!({})).unwrap();
        assert_eq!(status["state"], "stale");
        app.studio_command(Some(id), "studio.latencyPropose", &requested).unwrap();
        let p = app.engineer.workspace.latency.take().unwrap();
        app.set_session(Session::new(blank_project()), &[]);
        assert_eq!(app.apply_latency(&p), "stale");
        assert_eq!(app.projects.output_choice(), &p.previous);
    }

    #[test]
    fn failed_reopen_restores_automatic_choice() {
        let (mut app, id) = setup().unwrap();
        let before = app.settings.output_choice();
        app.studio_command(Some(id), "studio.latencyPropose", &json!({"sampleRate":48000,"bufferFrames":256})).unwrap();
        let p = app.engineer.workspace.latency.take().unwrap();
        assert_eq!(app.apply_latency(&p), "rolled_back");
        assert_eq!(app.projects.output_choice(), &p.previous);
        assert_eq!(app.settings.output_choice(), before);
        assert_eq!(app.review_output().unwrap().engine_block, 1024);
    }
}
