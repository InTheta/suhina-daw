// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The attached bridge runs these commands on the same editor thread as the picker.
use super::*;
use crate::App;

impl App {
    fn workspace_label(&self) -> &'static str {
        match self.engineer.workspace.view {
            View::Generation => "generation",
            View::Agents => "agents",
            View::Mastering => "mastering",
            View::Arrangement => "arrangement",
        }
    }

    pub(in crate::app) fn record_studio_work(&mut self, elapsed: Duration) {
        self.latency_dialog();
        self.poll_calibration();
        self.poll_demo();
        let Some(target) = self.studio_target() else { return };
        let running = self.session().and_then(Session::player).is_some_and(|p| p.monitor().running());
        let owner = (target, self.workspace_label(), running);
        if self.engineer.health.owner != Some(owner) {
            self.engineer.health.owner = Some(owner);
            self.engineer.health.frames.clear();
        }
        self.engineer.record_frame(elapsed);
    }

    fn performance(&self, target: Target) -> Result<Value, String> {
        let session = self.session().ok_or("No session")?;
        let snapshots = session.rack().periodic_snapshot_stats();
        let player = session.player();
        let running = player.is_some_and(|p| p.monitor().running());
        let view = self.workspace_label();
        let health = &self.engineer.health;
        let mut samples = if health.owner == Some((target, view, running)) {
            health.frames.iter().copied().collect::<Vec<_>>()
        } else {
            vec![]
        };
        let p95 = (!samples.is_empty()).then(|| playback::p95(&mut samples));
        Ok(json!({"project":target.0,"workspace":view,"running":running,
            "ui_frames":samples.len(),"ui_frame_p95_us":p95,"ui_frame_max_us":samples.iter().max(),
            "ui_over_16ms":samples.iter().filter(|&&v|v>16000).count(),
            "output":player.and_then(|p|p.output_info()).map(|o|o.to_json()),
            "renderer_load_percent":player.map(|p|p.cpu_monitor().load_percent()),
            "plugin_misses":player.map(|p|p.plugin_misses().0),"plugin_unsent":player.map(|p|p.plugin_time().0),
            "plugin_snapshots":{"reads":snapshots.reads,"failures":snapshots.failures,"elapsed_us":snapshots.elapsed.as_micros(),
                "max_us":snapshots.max_elapsed.as_micros(),"changes":snapshots.changes,
                "confirmed_changes":snapshots.confirmed_changes,"dirty":snapshots.dirty},
            "latency":master::latency(session)}))
    }

    /// Advertise editor-only controls in the native package.
    pub fn studio_enabled(&self) -> bool {
        self.engineer.studio_enabled && self.engineer.workspace.preview_peak.is_none()
    }

    /// Operate on the active project using the same review, cue and drop paths as the UI.
    pub fn studio_command(&mut self, project: Option<u32>, id: &str, params: &Value) -> Result<Value, String> {
        if !self.studio_enabled() || !self.settings.agents {
            return Err("Studio control is disabled".into());
        }
        let target = self.studio_target().ok_or("Open a project first")?;
        if project != Some(target.0) && !(project.is_none() && id == "studio.state") {
            return Err("Read the active project again".into());
        }
        if matches!(
            id,
            "studio.latencyProfiles" | "studio.latencyPropose" | "studio.latencyStatus" | "studio.latencyCancel"
        ) {
            return self.latency_command(target, id, params);
        }
        if matches!(id, "studio.latencyMeasure" | "studio.latencyMeasurement") {
            return self.calibration_command(target, id, params);
        }
        if id == "studio.performance" {
            return self.performance(target);
        }
        let ctx = self.frame_ctx.clone().ok_or("Editor is starting")?;
        let name = self.projects.active().and_then(|p| self.projects.name(p)).unwrap_or("Untitled");
        self.engineer.studio.set_destination(Some(target), name);
        self.engineer.studio.editor_access(self.settings.agents, self.agent_asks.len());
        // A provider can briefly raise a sign-in or approval dialog. Keep read-only
        // polling available without advancing the worker or answering the dialog.
        if id == "studio.generationStatus" && params.get("id").is_none() && self.dialog_holds_actions() {
            return Ok(self.engineer.studio.generation_snapshot());
        }
        if id != "studio.state"
            && id != "studio.stop"
            && id != "studio.browser.list"
            && (self.dialog_holds_actions() || self.settings_open)
        {
            return Err("Finish the open editor dialog first".into());
        }
        if matches!(id, "studio.demoOpen" | "studio.demoState" | "studio.demoControl") {
            return self.demo_command(target, id, params);
        }
        if id.starts_with("studio.master") {
            if !self.engineer.mastering_open() {
                return Err("Select Mastering with studio.workspace first".into());
            }
            let session = self.projects.session_mut(None).map_err(|_| "Project closed")?;
            if id == "studio.masterChain" {
                let devices = session.execute("track.devices", &json!({"track":"main"})).map_err(|e| e.to_string())?;
                return Ok(json!({"project":target.0,"devices":devices,"latency":master::latency(session)}));
            }
            let engineer = &mut self.engineer;
            engineer.assistant.poll(session, &mut engineer.master);
            let mut reply = if matches!(
                id,
                "studio.masterContext"
                    | "studio.masterValidate"
                    | "studio.masterValidation"
                    | "studio.masterHistory"
                    | "studio.masterExport"
                    | "studio.masterCapture"
                    | "studio.masterSuggest"
                    | "studio.masterPropose"
                    | "studio.masterAudition"
                    | "studio.masterAccept"
                    | "studio.masterDiscard"
            ) {
                engineer.assistant.command(session, &mut engineer.master, id, params)?
            } else {
                if engineer.assistant.locked()
                    && (matches!(id, "studio.masterLoad" | "studio.masterMeasure") || params["reset"] == true)
                {
                    return Err("Accept or discard the audition first".into());
                }
                engineer.master.request(id, params, master::blocked(session))?
            };
            reply["project"] = json!(target.0);
            ctx.request_repaint();
            return Ok(reply);
        }
        if id == "studio.workspace" {
            let view = match params["view"].as_str() {
                Some("arrangement") => View::Arrangement,
                Some("generation") => View::Generation,
                Some("mastering") => View::Mastering,
                Some("agents") => View::Agents,
                _ => return Err("Choose arrangement, generation, agents or mastering".into()),
            };
            if view != View::Generation {
                self.stop_studio_cue();
            }
            if view == View::Generation {
                self.open_studio_create(&ctx, None);
            } else {
                self.engineer.open_workspace(&ctx, view);
            }
        } else if id == "studio.browser.action" {
            self.engineer.studio.create_from_browser(
                params["id"].as_str().unwrap_or_default(),
                params["title"].as_str().unwrap_or_default(),
                params["action"].as_str().unwrap_or_default(),
            )?;
            self.open_studio_create(&ctx, None);
            return Ok(self.engineer.studio.generation_snapshot());
        } else if id.starts_with("studio.browser.") {
            if id == "studio.browser.open" && self.engineer.full() {
                self.engineer.show_arrangement();
            }
            let reply = self.explorer_command(id, params)?;
            ctx.request_repaint();
            return Ok(reply);
        } else if !matches!(id, "studio.state" | "studio.stop" | "studio.generationStatus") && self.engineer.full() {
            return Err("Select Arrangement or Generation first".into());
        } else if id == "studio.cue" && !self.engineer.creating() && !self.studio_browser_visible() {
            return Err("Open the take browser before previewing".into());
        }
        if matches!(id, "studio.browse" | "studio.collect") {
            return self.engineer.studio.library_command(id, params, &ctx);
        }
        if id.starts_with("studio.generation")
            || matches!(
                id,
                "studio.editDraft"
                    | "studio.saveDraft"
                    | "studio.loadDraft"
                    | "studio.savePreset"
                    | "studio.loadPreset"
            )
        {
            return self.engineer.studio.generation(id, params, &ctx);
        }
        if id == "studio.import" && self.pending_drop.is_some() {
            return Err("Wait for the current import to finish.".into());
        }
        let mut placement = None;
        let resolved;
        let params = if matches!(id, "studio.placement" | "studio.import") {
            let (beat, plan) = self.engineer.studio.placement(self.session().ok_or("Project closed")?, params)?;
            placement = Some(plan);
            resolved = json!({"start":beat,"review":params["review"]});
            &resolved
        } else {
            params
        };
        let mut result = if matches!(id, "studio.workspace" | "studio.placement") {
            self.engineer.studio.take_command("studio.state", &json!({}))?
        } else {
            self.engineer.studio.take_command(id, params)?
        };
        if matches!(id, "studio.take" | "studio.select") {
            self.reflect_studio_selection(&result);
        }
        if id == "studio.import"
            && let Some((items, stamps)) = self.engineer.studio.take_import.take()
        {
            self.stop_studio_cue();
            self.import_pressure_at(&items, stamps, params["start"].as_f64().unwrap_or(0.));
            if self.pending_drop.is_none() {
                return Err(self.engineer.studio.remote_notice());
            }
        }
        if self.engineer.studio.cue.is_some() {
            self.poll_studio_cue(&ctx);
        }
        result["workspace"] = json!(self.workspace_label());
        if let Some(plan) = placement {
            result["placement"] = plan;
            result["destination"]["beat"] = params["start"].clone();
        }
        result["browser_open"] = json!(self.settings.browser_open);
        result["create_open"] = json!(self.engineer.creating() && self.detail_open);
        result["import_pending"] = json!(self.pending_drop.is_some());
        result["notice"] = json!(self.engineer.studio.remote_notice());
        result["project"] = json!(target.0);
        ctx.request_repaint();
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::Context;
    use suhina_session::{Session, blank_project};
    fn app() -> (App, u32) {
        let mut app = App::new();
        app.set_session(Session::new(blank_project()), &[]);
        app.engineer.studio_enabled = true;
        app.settings.agents = true;
        app.frame_ctx = Some(Context::default());
        let target = app.studio_target().unwrap().0;
        (app, target)
    }
    #[test]
    fn studio_placement_is_project_checked_and_does_not_edit() {
        let (mut app, id) = app();
        let p = json!({"bar":2,"beat":1.5});
        let result = app.studio_command(Some(id), "studio.placement", &p).unwrap();
        assert_eq!(result["placement"]["start"], 4.5);
        assert_eq!(result["destination"]["beat"], 4.5);
        assert_eq!(result["placement"]["new_tracks"], json!([]));
        assert!(app.studio_command(None, "studio.placement", &p).is_err());
        assert!(app.studio_command(Some(id), "studio.placement", &json!({"bar":2,"beat":5})).is_err());
        assert!(app.pending_drop.is_none());
        assert!(!app.session().unwrap().can_undo());
    }

    #[test]
    fn performance_samples_follow_the_current_workspace_without_touching_audio() {
        let (mut app, id) = app();
        app.record_studio_work(Duration::from_micros(17000));
        let r = app.studio_command(Some(id), "studio.performance", &json!({})).unwrap();
        assert_eq!(r["ui_frames"], 1);
        assert_eq!(r["ui_frame_p95_us"], 17000);
        assert_eq!(r["ui_over_16ms"], 1);
        assert!(r["output"].is_null());
        app.engineer.workspace.view = View::Mastering;
        let r = app.studio_command(Some(id), "studio.performance", &json!({})).unwrap();
        assert!(r["ui_frame_p95_us"].is_null());
        assert_eq!(r["ui_frames"], 0);
        assert!(!app.session().unwrap().can_undo());
    }

    #[test]
    fn generation_shares_the_arrangement_and_detail_area() {
        let (mut app, id) = app();
        app.detail_open = false;
        app.settings.browser_open = false;
        let r = app.studio_command(Some(id), "studio.workspace", &json!({"view":"generation"})).unwrap();
        assert_eq!(r["create_open"], true);
        assert!(app.settings.browser_open && !app.engineer.full() && app.detail_open);
        let request = json!({"provider":"suno","mode":"custom","suno":{"style":"house","instrumental":true}});
        let edit = app.studio_command(Some(id), "studio.editDraft", &request).unwrap();
        assert_eq!(edit["editor"]["suno"], request["suno"]);
        let r = app.studio_command(Some(id), "studio.workspace", &json!({"view":"arrangement"})).unwrap();
        assert_eq!(r["create_open"], false);
        let same = app.studio_command(Some(id), "studio.generationStatus", &json!({})).unwrap();
        assert_eq!(same["editor"], edit["editor"]);
        assert!(!app.session().unwrap().can_undo());
        assert!(app.studio_command(Some(id + 1), "studio.browser.open", &json!({"source":"closed"})).is_err());
        assert!(app.settings.browser_open);
        app.studio_command(Some(id), "studio.browser.open", &json!({"source":"closed"})).unwrap();
        assert!(!app.settings.browser_open);
    }
}
