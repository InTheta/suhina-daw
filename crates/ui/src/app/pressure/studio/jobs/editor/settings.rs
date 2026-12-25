// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later
//! Suno options. Only explicit values enter the request, including numeric zero.
use super::super::panel::action;
use super::*;

fn field(ui: &mut Ui, v: &mut Value, key: &str, label: &str, rows: usize) {
    let mut text = v[key].as_str().unwrap_or_default().to_owned();
    ui.small(label);
    let edit = if rows > 1 {
        egui::TextEdit::multiline(&mut text).desired_rows(rows)
    } else {
        egui::TextEdit::singleline(&mut text)
    };
    let response = text_input(ui, edit.desired_width(ui.available_width()).char_limit(10000));
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::TextInput, ui.is_enabled(), label));
    if response.changed() {
        if text.is_empty() {
            if let Some(o) = v.as_object_mut() {
                o.remove(key);
            }
        } else {
            v[key] = json!(text);
        }
    }
}

fn toggle(ui: &mut Ui, v: &mut Value, key: &str, label: &str) -> bool {
    let enabled = v.get(key).is_some();
    let clicked = check_box(ui, label, enabled).clicked();
    if clicked
        && enabled
        && let Some(o) = v.as_object_mut()
    {
        o.remove(key);
    }
    enabled != clicked
}

fn flag(ui: &mut Ui, v: &mut Value, key: &str, label: &str) {
    let current = v[key] == true;
    if check_box(ui, label, current).clicked() {
        if current {
            if let Some(o) = v.as_object_mut() {
                o.remove(key);
            }
        } else {
            v[key] = json!(true);
        }
    }
}

fn number(ui: &mut Ui, v: &mut Value, key: &str, label: &str, min: f64, max: f64, step: f64) {
    ui.horizontal_wrapped(|ui| {
        if toggle(ui, v, key, label) {
            let mut val = v[key].as_f64().unwrap_or(min);
            if widgets::number_input(ui, None, egui::DragValue::new(&mut val).speed(step).range(min..=max)).changed()
                || v[key].is_null()
            {
                v[key] = if step == 1. { json!(val.round() as u64) } else { json!(val) };
            }
        }
    });
}

fn has(account: &Value, key: &str, name: &str) -> bool {
    account[key].as_array().is_some_and(|list| list.iter().any(|s| s == name))
}

impl Editor {
    fn chooser(&mut self, ui: &mut Ui, picker: &Value) -> Option<Value> {
        let action_name = picker["request"]["action"].as_str()?;
        let key = match action_name {
            "workspaces" => "workspace_id",
            "voices" => "voice_id",
            "models" => "custom_model_id",
            _ => return None,
        };
        ui.small(format!("Choose from {action_name}"));
        let mut close = false;
        for row in picker["songs"].as_array()?.iter().take(512) {
            let Some(id) = row["id"].as_str() else { continue };
            let title = row["title"].as_str().unwrap_or("Untitled");
            ui.push_id(id, |ui| {
                let width = ui.available_width().max(30.);
                let (short, _) = middle_cut(ui.painter(), title, &theme::ui_font(theme::TEXT_SMALL), width - 20.);
                ui.add_enabled_ui(row["can_use"] != false, |ui| {
                    if choice(ui, &short, self.settings[key] == id)
                        .on_hover_text(format!("{title}\n{id}"))
                        .on_disabled_hover_text("Unavailable for this account")
                        .clicked()
                    {
                        self.settings[key] = json!(id);
                        close = true;
                    }
                });
            });
        }
        if action(ui, "Close list", None) || close {
            return Some(Value::Null);
        }
        if let Some(cursor) = picker["next_cursor"].as_str().filter(|c| !c.is_empty())
            && action(ui, "Next page", None)
        {
            let mut request = picker["request"].clone();
            request["cursor"] = json!(cursor);
            return Some(request);
        }
        None
    }
    fn fields(&mut self, ui: &mut Ui, account: &Value) -> Option<Value> {
        let mut request = None;
        if !self.source_name.is_empty() {
            ui.small(format!("From · {}", self.source_name));
        }
        if !self.operation.is_empty() {
            ui.horizontal_wrapped(|ui| {
                ui.strong(match self.operation.as_str() {
                    "cover" => "Cover",
                    "extend" => "Extend",
                    _ => "Split stems",
                });
                ui.small(&self.source);
                if action(ui, "New song", None) {
                    *self = Editor::default();
                }
            });
        }
        let op = self.operation.as_str();
        let v = &mut self.settings;
        if op == "split" && action(ui, "Check account", None) {
            request = Some(json!({"action":"status"}));
        }
        if op == "split" {
            ui.horizontal_wrapped(|ui| {
                for (label, mode) in [("Two parts", "two"), ("Twelve parts", "twelve")] {
                    if choice_word(ui, label, label, v["mode"] == mode).clicked() {
                        v["mode"] = json!(mode);
                    }
                }
            });
            return request;
        }
        if op.is_empty() {
            ui.horizontal_wrapped(|ui| {
                for (label, custom) in [("Simple", false), ("Custom", true)] {
                    if choice_word(ui, label, label, self.custom == custom).clicked() {
                        self.custom = custom;
                    }
                }
            });
        }
        if op == "extend" {
            number(ui, v, "continue_at", "Continue at (seconds)", 0.4, 86400., 0.1);
        }
        if op.is_empty() && !self.custom {
            field(ui, v, "description", "Description", 3);
            ui.small("Reference audio IDs · up to 10, comma separated");
            let reference = text_input(
                ui,
                egui::TextEdit::singleline(&mut self.references).desired_width(ui.available_width()).char_limit(1024),
            );
            reference.widget_info(|| {
                egui::WidgetInfo::labeled(egui::Role::TextInput, ui.is_enabled(), "Reference song IDs")
            });
            if reference.changed() {
                self.source_name.clear();
            }
        } else {
            field(ui, v, "title", "Title", 1);
            field(ui, v, "lyrics", "Lyrics", 4);
            field(ui, v, "style", "Style", 1);
            field(ui, v, "negative_style", "Excluded styles", 1);
        }
        ui.horizontal_wrapped(|ui| {
            if op != "cover" {
                flag(ui, v, "instrumental", "Instrumental");
            }
            if choice_word(ui, "More settings", "More settings", self.advanced).clicked() {
                self.advanced = !self.advanced;
            }
        });
        field(ui, v, "workspace_id", "Workspace ID · blank uses the account default", 1);
        ui.horizontal_wrapped(|ui| {
            if action(ui, "Check account", None) {
                request = Some(json!({"action":"status"}));
            }
            let disabled = (account.is_object() && !has(account, "tools", "workspaces-list"))
                .then_some("Workspace listing unavailable");
            if action(ui, "Workspaces", disabled) {
                request = Some(json!({"action":"workspaces"}));
            }
        });
        if !self.advanced {
            return request;
        }
        field(ui, v, "model", "Model", 1);
        ui.horizontal_wrapped(|ui| {
            for model in account["allowed_models"].as_array().into_iter().flatten().filter_map(Value::as_str).take(30) {
                if choice_word(ui, model, model, v["model"] == model).clicked() {
                    v["model"] = json!(model);
                }
            }
        });
        number(ui, v, "duration", "Duration (15–360 s)", 15., 360., 1.);
        if op.is_empty() {
            ui.horizontal_wrapped(|ui| {
                flag(ui, v, "duration_guidance", "Duration guidance");
                flag(ui, v, "duration_strict", "Strict duration");
            });
            ui.horizontal_wrapped(|ui| {
                ui.small("Vocal gender");
                for gender in ["Default", "male", "female"] {
                    if choice_word(ui, gender, gender, v["vocal_gender"].as_str().unwrap_or("Default") == gender)
                        .clicked()
                    {
                        if gender == "Default" {
                            if let Some(o) = v.as_object_mut() {
                                o.remove("vocal_gender");
                            }
                        } else {
                            v["vocal_gender"] = json!(gender);
                        }
                    }
                }
            });
            field(ui, v, "midi_upload_id", "MIDI upload ID", 1);
        }
        for (label, key, source, tool) in [
            ("Voice", "voice_id", "voices", "voices-list"),
            ("Custom model", "custom_model_id", "models", "custom-models-list"),
        ] {
            field(ui, v, key, &format!("{label} ID"), 1);
            ui.horizontal_wrapped(|ui| {
                for collection in ["own", if source == "voices" { "loved" } else { "shared" }] {
                    if action(
                        ui,
                        &format!("{label} · {collection}"),
                        (account.is_object() && !has(account, "tools", tool))
                            .then_some("Listing unavailable for this account"),
                    ) {
                        request = Some(json!({"action":source,"collection":collection}));
                    }
                }
            });
        }
        flag(ui, v, "max_mode", "Max mode");
        let mut controls = v["controls"].clone();
        for (key, label, max) in [
            ("audio_influence", "Audio influence", 1.),
            ("style_influence", "Style influence", 1.),
            ("weirdness", "Weirdness", 1.),
            ("variety", "Variety", 4.),
        ] {
            number(ui, &mut controls, key, label, 0., max, if key == "variety" { 1. } else { 0.01 });
        }
        if controls.as_object().is_some_and(|o| !o.is_empty()) {
            v["controls"] = controls;
        } else if let Some(o) = v.as_object_mut() {
            o.remove("controls");
        }
        request
    }
}

impl Studio {
    pub(in crate::app::pressure::studio::jobs) fn unsupported(&self) -> Option<&'static str> {
        let account = &self.jobs.account;
        if !self.jobs.suno || !account.is_object() {
            return None;
        }
        let e = &self.jobs.editor;
        let (tool, feature) = match e.operation.as_str() {
            "cover" => ("audio-covers-create", "generate.cover"),
            "extend" => ("audio-extensions-create", "generate.extend"),
            "split" => ("audio-stems-create", "generate.stems"),
            _ if e.custom => ("audio-create", "generate.custom"),
            _ => ("audio-create", "generate.simple"),
        };
        if !has(account, "tools", tool) || !has(account, "features", feature) {
            return Some("This Suno account does not offer this operation.");
        }
        let advanced = (e.custom && e.settings.get("negative_style").is_some())
            || e.settings["controls"].as_object().is_some_and(|o| o.keys().any(|name| name != "variety"));
        if advanced && !has(account, "features", "controls.advanced") {
            return Some("Advanced controls unavailable on this account.");
        }
        if let Some(model) = e.settings["model"].as_str()
            && account["allowed_models"].is_array()
            && !has(account, "allowed_models", model)
        {
            return Some("Choose a model available on this account.");
        }
        for (key, feature, reason) in [
            ("midi_upload_id", "audio.midi", "MIDI input unavailable on this account."),
            ("voice_id", "voices", "Voice selection unavailable on this account."),
        ] {
            if e.settings.get(key).is_some() && !has(account, "features", feature) {
                return Some(reason);
            }
        }
        None
    }

    pub(in crate::app::pressure::studio::jobs) fn suno_settings(&mut self, ui: &mut Ui) {
        let editor = &mut self.jobs.editor;
        let request = editor.fields(ui, &self.jobs.account).or_else(|| editor.chooser(ui, &self.jobs.picker));
        if let Some(reason) = self.unsupported() {
            ui.colored_label(crate::kit::element::warning_ink(), reason);
        }
        if let Some(p) = request {
            self.jobs.picker = Value::Null;
            if !p.is_null() {
                self.job_action(ui, "studio.generationLibrary", p);
            }
        }
    }
}
