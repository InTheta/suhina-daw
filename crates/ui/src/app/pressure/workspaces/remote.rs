// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The attached bridge runs these commands on the same editor thread as the picker.
use super::*;
use crate::App;

impl App {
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
        let ctx = self.frame_ctx.clone().ok_or("Editor is starting")?;
        let name = self.projects.active().and_then(|p| self.projects.name(p)).unwrap_or("Untitled");
        self.engineer.studio.set_destination(Some(target), name);
        // A provider can briefly raise a sign-in or approval dialog. Keep read-only
        // polling available without advancing the worker or answering the dialog.
        if id == "studio.generationStatus" && params.get("id").is_none() && self.dialog_holds_actions() {
            return Ok(self.engineer.studio.generation_snapshot());
        }
        if id != "studio.state" && id != "studio.stop" && (self.dialog_holds_actions() || self.settings_open) {
            return Err("Finish the open editor dialog first".into());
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
            self.engineer.open_workspace(&ctx, view);
        } else if id != "studio.state" && id != "studio.stop" && !self.engineer.workspace.generation() {
            return Err("Select Generation with studio.workspace first".into());
        }
        if matches!(id, "studio.browse" | "studio.collect") {
            return self.engineer.studio.library_command(id, params, &ctx);
        }
        if id.starts_with("studio.generation") {
            return self.engineer.studio.generation(id, params, &ctx);
        }
        if id == "studio.import" && self.pending_drop.is_some() {
            return Err("Wait for the current import to finish.".into());
        }
        let mut result = if id == "studio.workspace" {
            self.engineer.studio.take_command("studio.state", &json!({}))?
        } else {
            self.engineer.studio.take_command(id, params)?
        };
        if let Some((items, stamps)) = self.engineer.studio.take_import.take() {
            self.stop_studio_cue();
            self.import_pressure_take(&items, stamps);
            if self.pending_drop.is_none() {
                return Err(self.engineer.studio.remote_notice());
            }
        }
        if self.engineer.studio.cue.is_some() {
            self.poll_studio_cue(&ctx);
        }
        result["workspace"] = json!(match self.engineer.workspace.view {
            View::Generation => "generation",
            View::Agents => "agents",
            View::Mastering => "mastering",
            View::Arrangement => "arrangement",
        });
        result["import_pending"] = json!(self.pending_drop.is_some());
        result["notice"] = json!(self.engineer.studio.remote_notice());
        result["project"] = json!(target.0);
        ctx.request_repaint();
        Ok(result)
    }
}
