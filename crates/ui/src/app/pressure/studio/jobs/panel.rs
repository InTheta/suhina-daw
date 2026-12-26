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

fn upload_waveform(ui: &mut Ui, peaks: &[Value]) {
    if peaks.is_empty() || peaks.len() > 512 {
        return;
    }
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width().max(1.), 38.), egui::Sense::hover());
    let max = peaks.iter().filter_map(Value::as_f64).fold(0.0001, f64::max);
    let bars = peaks.len().min((rect.width() / 2.).max(1.) as usize);
    let painter = ui.painter_at(rect);
    for i in 0..bars {
        let bin = &peaks[i * peaks.len() / bars..(i + 1) * peaks.len() / bars];
        let peak = bin.iter().filter_map(Value::as_f64).fold(0., f64::max);
        let height = (peak / max) as f32 * rect.height() * 0.48;
        let x = rect.left() + (i as f32 + 0.5) * rect.width() / bars as f32;
        painter.vline(x, rect.center().y - height..=rect.center().y + height, egui::Stroke::new(1.4, accent_ink()));
    }
}

fn stage(job: &Value) -> &str {
    match job["state"].as_str() {
        Some("draft") => "Review draft",
        Some("confirmed") => "Confirmed",
        Some("running") => "Running",
        Some("submitted") => "Submitted",
        Some("ready") => "Ready",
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
            self.connection_summary(ui);
            let busy = self.jobs.busy();
            let state = self.jobs.current.as_ref().and_then(|v| v["state"].as_str());
            let locked = busy || matches!(state, Some("running" | "unknown"));
            let preparing =
                self.jobs.current.as_ref().is_some_and(|j| j["audio_id"].is_string() && !j["suno"].is_object())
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
                        self.writing_panel(ui);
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
                            if (command == "studio.savePreset" && !self.jobs.suno)
                                || (matches!(command, "studio.savePreset" | "studio.saveDraft") && self.uploading())
                            {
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
        if let Some(seconds) = job["duration_seconds"].as_f64() {
            ui.small(format!("{seconds:.2} s · verified audio"));
        }
        if let Some(seconds) = job["duration_s"].as_f64() {
            ui.small(format!("{seconds} s · quoted duration"));
        }
        if let Some(audio) = job["audio_id"].as_str() {
            let name = job["names"]["audio_id"].as_str().unwrap_or(audio);
            ui.label(format!("Source · {name}")).on_hover_text(audio);
        }
        if let Some(path) = job["upload_path"].as_str() {
            if let Some(peaks) = job["waveform"].as_array() {
                upload_waveform(ui, peaks);
            }
            ui.label(format!("File · {path}"));
            if let Some(bytes) = job["upload_bytes"].as_u64() {
                ui.small(format!("{bytes} bytes"));
            }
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
                let label = key.replace('_', " ");
                if let Some(name) = job["names"][key.as_str()].as_str() {
                    ui.small(format!("{} · {name}", label.trim_end_matches(" ids").trim_end_matches(" id")))
                        .on_hover_text(value.to_string());
                } else {
                    ui.small(format!(
                        "{label} · {}",
                        value.as_str().map(str::to_owned).unwrap_or_else(|| value.to_string())
                    ));
                }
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
                if job["operation"] == "video" && !job["video_credits"].is_number() {
                    if action(
                        ui,
                        "Request video quote",
                        approval.or((!same_request).then_some("Review a fresh draft first")),
                    ) {
                        self.confirmed = false;
                        self.job_action(ui, "studio.generationQuote", json!({"id":id}));
                    }
                } else if paid {
                    let accept = check_box(ui, "Accept one paid request", self.confirmed);
                    show_focus(ui, &accept);
                    if accept.clicked() {
                        self.confirmed = !self.confirmed;
                    }
                }
                let reason = approval
                    .or((job["operation"] == "video" && !job["video_credits"].is_number())
                        .then_some("Request the video price first"))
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
                let upload = job["operation"] == "upload";
                ui.small(if upload {
                    "This sends the reviewed audio file to Suno."
                } else if paid {
                    "Submitting sends the prompt and may use credits."
                } else {
                    "Prepare this unlocked file for preview."
                });
                if action(
                    ui,
                    if upload {
                        "Send file to Suno"
                    } else if paid {
                        "Submit paid request"
                    } else {
                        "Prepare audio"
                    },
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
            "submitted" | "ready" => {
                if let Some(video) = job["video_id"].as_str() {
                    ui.label(format!("Video · {video}"));
                    if let Some(asset) = job["asset_id"].as_str() {
                        ui.label(format!("Asset · {asset}"));
                    }
                    if let Some(url) = job["suno_url"].as_str() {
                        ui.label(url);
                        if action(ui, "Copy video link", None) {
                            ui.ctx().copy_text(url.to_owned());
                        }
                    } else {
                        ui.small("Check status for the finished video.");
                    }
                } else if job["group_id"].is_string() && job["audio_id"].is_string() {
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
                        ui.horizontal_wrapped(|ui| {
                            if action(ui, "Copy ID", None) {
                                ui.ctx().copy_text(audio.to_owned());
                            }
                            if action(ui, "Use as reference", wait)
                                && let Err(message) = self.create_from_browser(audio, "", "create")
                            {
                                self.status = message;
                            }
                        });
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
                        for field in ["prompt", "suno", "review", "path", "upload_path", "upload_sha256"] {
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
                let mut params = json!({"id":id});
                if state == "submitted" {
                    params["refresh"] = json!(true);
                }
                self.job_action(ui, "studio.generationStatus", params);
            }
        });
    }
}

#[cfg(test)]
#[path = "panel_tests.rs"]
mod tests;
