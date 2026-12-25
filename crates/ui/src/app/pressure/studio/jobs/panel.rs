// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The native generation panel sends the same staged requests as Studio MCP.
use super::*;
use crate::kit::element::{accent_ink, error_ink, hint_ink, warning_ink};

pub(super) fn action(ui: &mut Ui, label: &str, disabled: Option<&str>) -> bool {
    let response = button_if(ui, label, disabled.is_none()).on_disabled_hover_text(disabled.unwrap_or_default());
    show_focus(ui, &response);
    response.clicked()
}

fn stage(job: &Value) -> &str {
    match job["state"].as_str() {
        Some("draft") => "Review draft",
        Some("confirmed") => "Confirmed",
        Some("running") => "Running",
        Some("submitted") => "Submitted",
        Some("unknown") => "Outcome unknown",
        Some("failed") => "Failed",
        Some("cancelled") => "Cancelled",
        Some("complete") => "Ready to preview",
        _ => "Check status",
    }
}

fn provider(job: &Value) -> &str {
    match job["provider"].as_str() {
        Some("lyria") => "Lyria 4 / OpenRouter",
        Some("suno") if job["audio_id"].is_string() && job["paid"] != true => "Suno preparation",
        Some("suno") => "Suno",
        _ => "Unknown provider",
    }
}

impl Studio {
    // Only an approval or a reviewable job can be invalidated by an edit.
    // Avoid serializing the entire editor twice per frame while composing.
    fn reviewed_request(&self) -> Option<Value> {
        let state = self.jobs.current.as_ref().and_then(|j| j["state"].as_str());
        (self.confirmed || matches!(state, Some("draft" | "confirmed"))).then(|| self.editor_request())
    }

    pub(in crate::app) fn job_panel(&mut self, ui: &mut Ui) {
        egui::ScrollArea::vertical().id_salt("generation-jobs").auto_shrink([false, true]).show(ui, |ui| {
            ui.spacing_mut().item_spacing = egui::vec2(6., 5.);
            let busy = self.jobs.busy();
            let state = self.jobs.current.as_ref().and_then(|v| v["state"].as_str());
            let locked = busy || matches!(state, Some("running" | "unknown"));
            let preparing = self.jobs.current.as_ref().is_some_and(|j| j["audio_id"].is_string())
                && matches!(state, Some("draft" | "confirmed" | "running"));
            if !preparing {
                ui.add_enabled_ui(!locked && self.pending.is_none(), |ui| {
                    ui.horizontal_wrapped(|ui| {
                        for (label, suno) in [("Lyria 4", false), ("Suno", true)] {
                            let tab = choice_word(ui, label, label, self.jobs.suno == suno);
                            show_focus(ui, &tab);
                            if tab.clicked() && self.jobs.suno != suno {
                                self.invalidate_job();
                                self.jobs.suno = suno;
                            }
                        }
                    });
                    let before = self.reviewed_request();
                    if self.jobs.suno {
                        self.suno_settings(ui);
                    } else {
                        ui.small("OpenRouter · Text to music");
                        let edit = text_input(
                            ui,
                            egui::TextEdit::multiline(&mut self.prompt)
                                .desired_width(ui.available_width())
                                .desired_rows(3)
                                .char_limit(4000)
                                .hint_text("Describe tempo, instrumentation and arrangement..."),
                        );
                        edit.widget_info(|| {
                            egui::WidgetInfo::labeled(egui::Role::TextInput, ui.is_enabled(), "Music prompt")
                        });
                        ui.horizontal_wrapped(|ui| {
                            if action(ui, "Load latest MCP draft", None) {
                                self.invalidate_job();
                                self.submit(ui, json!({"op":"studio_draft"}));
                            }
                            ui.small(format!("{} / 4000", self.prompt.chars().count()));
                        });
                    }
                    if before.is_some_and(|request| self.editor_request() != request) {
                        self.invalidate_job();
                    }
                    ui.horizontal_wrapped(|ui| {
                        for (label, command) in [
                            ("Save draft", "studio.saveDraft"),
                            ("Load draft", "studio.loadDraft"),
                            ("Save preset", "studio.savePreset"),
                            ("Load preset", "studio.loadPreset"),
                        ] {
                            if command == "studio.savePreset" && !self.jobs.suno {
                                continue;
                            }
                            if action(ui, label, None) {
                                self.job_action(ui, command, json!({}));
                            }
                        }
                    });
                    if !matches!(
                        self.jobs.current.as_ref().and_then(|j| j["state"].as_str()),
                        Some("draft" | "confirmed" | "running" | "unknown")
                    ) {
                        ui.small("Reviewing a draft costs no credits.");
                        if action(
                            ui,
                            "Review draft",
                            self.unsupported().or((!self.jobs.suno && self.prompt.trim().is_empty())
                                .then_some("Describe the music first")),
                        ) {
                            self.confirmed = false;
                            self.job_action(ui, "studio.generationDraft", self.editor_request());
                        }
                    }
                });
            }
            if let Some(job) = self.jobs.current.clone() {
                ui.separator();
                self.job_details(ui, &job);
            }
            if !self.status.is_empty() && !self.jobs.current.as_ref().is_some_and(|j| j["message"] == self.status) {
                ui.small(&self.status);
            }
            ui.separator();
            let blocked = self.jobs.busy()
                || self
                    .jobs
                    .current
                    .as_ref()
                    .is_some_and(|j| matches!(j["state"].as_str(), Some("draft" | "confirmed" | "running")));
            ui.horizontal_wrapped(|ui| {
                ui.strong("Recent jobs");
                if action(ui, "Refresh history", blocked.then_some("Finish or cancel the current job first")) {
                    self.job_action(ui, "studio.generationList", json!({}));
                }
            });
            let mut selected = None;
            for job in self.jobs.history.iter().take(24) {
                let Some(id) = job["id"].as_str() else { continue };
                let label = format!("{} · {} · {id}", provider(job), stage(job));
                ui.push_id(id, |ui| {
                    ui.add_enabled_ui(!blocked, |ui| {
                        let open = choice(ui, &label, self.jobs.current.as_ref().is_some_and(|j| j["id"] == id))
                            .on_hover_text(&label)
                            .on_disabled_hover_text("Finish or cancel the current job first");
                        show_focus(ui, &open);
                        if open.clicked() {
                            selected = Some(id.to_owned());
                        }
                    });
                });
            }
            if let Some(id) = selected {
                self.confirmed = false;
                self.job_action(ui, "studio.generationStatus", json!({"id":id}));
            }
        });
    }

    fn job_details(&mut self, ui: &mut Ui, job: &Value) {
        let state = job["state"].as_str().unwrap_or_default();
        let color = match state {
            "failed" => error_ink(),
            "unknown" => warning_ink(),
            "cancelled" => hint_ink(),
            _ => accent_ink(),
        };
        ui.horizontal_wrapped(|ui| {
            ui.strong(provider(job));
            ui.colored_label(color, stage(job));
        });
        if let Some(model) = job["model"].as_str() {
            ui.small(model);
        }
        if let Some(audio) = job["audio_id"].as_str() {
            ui.label(format!("Source · {audio}"));
        }
        if let Some(format) = job["format"].as_str() {
            ui.small(format!("Format · {format}"));
        }
        if let Some(operation) = job["operation"].as_str() {
            ui.label(format!("Operation · {operation}"));
        }
        if matches!(state, "draft" | "confirmed")
            && let Some(settings) = job["suno"].as_object()
        {
            for (key, value) in settings {
                ui.small(format!(
                    "{} · {}",
                    key.replace('_', " "),
                    value.as_str().map(str::to_owned).unwrap_or_else(|| value.to_string())
                ));
            }
        }
        if let Some(destination) = job["destination"].as_str() {
            ui.small(format!("Destination · {destination}"));
        }
        if let Some(impact) = job["credit_impact"].as_str() {
            ui.label(impact);
        } else if job["paid"] == true {
            ui.label("Paid request · exact cost unavailable");
        }
        if let Some(message) = job["message"].as_str().filter(|s| !s.is_empty()) {
            ui.small(message);
        }
        let Some(id) = job["id"].as_str() else { return };
        ui.small(format!("Job · {id}"));
        let busy = self.jobs.busy();
        let wait = busy.then_some("A request is in progress");
        let paid = job["paid"].as_bool().unwrap_or(true);
        let same_request = matches!(state, "draft" | "confirmed") && self.matches_editor(job);
        let approval = wait.or_else(|| if job["suno"].is_object() { self.unsupported() } else { None });
        if !same_request && matches!(state, "draft" | "confirmed") {
            ui.colored_label(warning_ink(), "The prompt or provider changed. Cancel and review a new draft.");
        }
        match state {
            "draft" => {
                if paid {
                    let accept = check_box(ui, "Accept one paid request", self.confirmed);
                    show_focus(ui, &accept);
                    if accept.clicked() {
                        self.confirmed = !self.confirmed;
                    }
                }
                let reason = approval
                    .or((!same_request || !job["review"].is_string()).then_some("Review a fresh draft first"))
                    .or((paid && !self.confirmed).then_some("Accept the cost for this request first"));
                if action(ui, "Confirm draft", reason) {
                    self.confirmed = false;
                    self.job_action(
                        ui,
                        "studio.generationConfirm",
                        json!({"id":id,"review":job["review"],"accept_cost":paid}),
                    );
                }
            }
            "confirmed" => {
                ui.small(if paid {
                    "Submitting sends the prompt and may use credits."
                } else {
                    "Prepare this unlocked file for preview."
                });
                if action(
                    ui,
                    if paid { "Submit paid request" } else { "Prepare audio" },
                    approval.or((!same_request).then_some("Review the new prompt first")),
                ) {
                    self.job_action(ui, "studio.generationSubmit", json!({"id":id}));
                }
            }
            "complete" => {
                ui.small("Preview the result before adding it to the arrangement.");
                if action(
                    ui,
                    "Preview result",
                    wait.or(self.pending.is_some().then_some("Wait for the local take library")),
                ) {
                    self.job_action(ui, "studio.generationPreview", json!({"id":id}));
                }
            }
            "submitted" => {
                if job["group_id"].is_string() && job["audio_id"].is_string() {
                    if action(ui, "Find split stems", wait) {
                        self.jobs.reveal = Some("suno");
                        self.job_action(
                            ui,
                            "studio.generationLibrary",
                            json!({"action":"stems","audio_id":job["audio_id"],"group_id":job["group_id"]}),
                        );
                    }
                } else {
                    ui.small("Choose an unlocked result to prepare for preview.");
                }
                for audio in job["audio_ids"].as_array().into_iter().flatten().filter_map(Value::as_str) {
                    ui.push_id(audio, |ui| {
                        ui.label(audio);
                        if action(ui, "Prepare draft", wait) {
                            self.confirmed = false;
                            self.job_action(ui, "studio.generationDraft", json!({"provider":"suno","audio_id":audio}));
                        }
                    });
                }
            }
            "unknown" => {
                ui.colored_label(warning_ink(), "Check provider usage and status before starting another job.");
                if action(ui, "Leave in history", wait) {
                    self.jobs.history.retain(|entry| entry["id"] != id);
                    let mut receipt = job.clone();
                    if let Some(record) = receipt.as_object_mut() {
                        for field in ["prompt", "suno", "review", "path"] {
                            record.remove(field);
                        }
                    }
                    self.jobs.history.insert(0, receipt);
                    self.jobs.history.truncate(100);
                    self.jobs.current = None;
                    self.prompt.clear();
                    self.confirmed = false;
                    self.status = "Outcome unknown. Check the provider before making another request.".into();
                    return;
                }
            }
            "running" if paid => {
                ui.small("Cancelling cannot reverse provider charges.");
            }
            _ => {}
        }
        ui.horizontal_wrapped(|ui| {
            let submitting = self.jobs.request.as_ref().is_some_and(|(op, _)| op == "generation_submit");
            if matches!(state, "draft" | "confirmed" | "running" | "unknown")
                && action(ui, "Cancel job", if state == "running" && submitting { None } else { wait })
            {
                self.confirmed = false;
                self.job_action(ui, "studio.generationCancel", json!({"id":id}));
            }
            if !matches!(state, "draft" | "confirmed") && action(ui, "Check status", wait) {
                self.job_action(ui, "studio.generationStatus", json!({"id":id}));
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::{
        Harness,
        kittest::{NodeT, Queryable},
    };

    fn panel(job: Value) -> Harness<'static, Studio> {
        let mut s = Studio { prompt: "Quiet piano".into(), ..Studio::default() };
        s.jobs.current = Some(job);
        Harness::builder()
            .allow_missing_glyphs()
            .with_size(egui::vec2(246., 730.))
            .build_ui_state(|ui, studio: &mut Studio| studio.job_panel(ui), s)
    }

    #[test]
    fn composing_skips_request_snapshots_but_edits_still_invalidate_review() {
        let mut studio = Studio::default();
        assert!(studio.reviewed_request().is_none());
        for state in ["complete", "running", "unknown", "cancelled"] {
            studio.jobs.current = Some(json!({"state":state}));
            assert!(studio.reviewed_request().is_none());
        }
        for state in ["draft", "confirmed"] {
            let mut h = panel(json!({"id":"job","state":state,"provider":"lyria","prompt":"Quiet piano"}));
            h.run();
            assert!(h.state().reviewed_request().is_some());
            h.get_by_label("Music prompt").click();
            h.get_by_label("Music prompt").type_text("x");
            h.run();
            assert!(h.state().jobs.current.is_none());
        }
        studio.jobs.current = None;
        studio.confirmed = true;
        assert!(studio.reviewed_request().is_some());
    }

    #[test]
    fn narrow_create_panel_uses_native_controls_and_stages_without_a_worker() {
        let mut h = panel(Value::Null);
        assert!(matches!(h.state().page, Page::Agents));
        h.state_mut().jobs.current = None;
        h.state_mut().set_destination(Some((1, 1)), "Project");
        h.state_mut().create_from_browser("song-1", "Same title", "create").unwrap();
        h.run();
        for label in ["Simple", "Custom", "Workspaces", "Save draft", "Save preset", "Review draft"] {
            assert!(h.get_by_label(label).rect().right() <= 246., "{label}");
        }
        h.get_by_label("Custom").click();
        h.run();
        assert_eq!(h.state().editor_request()["mode"], "custom");
        assert!(h.state().editor_request()["suno"].get("reference_audio_ids").is_none());
        h.get_by_label("Simple").click();
        h.run();
        assert_eq!(h.state().editor_request()["suno"]["reference_audio_ids"], json!(["song-1"]));
        assert!(!h.state().jobs.busy());
    }
    #[test]
    fn accepting_cost_unlocks_only_confirmation() {
        let mut h = panel(json!({"id":"test","state":"draft","prompt":"Quiet piano","provider":"lyria",
            "review":"ab1234","paid":true,"credit_impact":"Paid request","destination":"Local takes"}));
        h.run();
        assert!(h.get_by_label("Confirm draft").accesskit_node().is_disabled());
        h.get_by_label("Accept one paid request").click();
        h.run();
        assert!(!h.get_by_label("Confirm draft").accesskit_node().is_disabled());
        assert!(h.query_by_label("Submit paid request").is_none());
        assert!(h.get_by_label("Load latest MCP draft").rect().right() <= 246.);
        assert!(!h.state().jobs.busy());
    }

    #[test]
    fn uncertain_requests_never_offer_resubmission() {
        let mut h = panel(json!({"id":"test","state":"unknown","provider":"suno","paid":true}));
        h.run();
        h.get_by_label("Check status");
        assert!(h.query_by_label("Review draft").is_none());
        assert!(h.query_by_label("Submit paid request").is_none());
        h.state_mut().jobs.history.push(json!({"id":"test","state":"running"}));
        h.get_by_label("Leave in history").click();
        h.run();
        assert!(h.state().jobs.current.is_none());
        assert!(h.state().prompt.is_empty());
        assert!(!h.state().confirmed);
        assert_eq!(h.state().jobs.history.len(), 1);
        assert_eq!(h.state().jobs.history[0]["state"], "unknown");
        assert!(!h.state().jobs.busy());
    }

    #[test]
    fn preparation_shows_the_source_without_paid_consent() {
        let mut h = panel(
            json!({"id":"test","state":"draft","provider":"suno","paid":false,"audio_id":"song-1","review":"ab1234"}),
        );
        h.run();
        h.get_by_label("Source · song-1");
        assert!(h.query_by_label("Accept one paid request").is_none());
        assert!(!h.get_by_label("Confirm draft").accesskit_node().is_disabled());
    }
}
