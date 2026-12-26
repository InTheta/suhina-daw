// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later
//! Suno options. Only explicit values enter the request, including numeric zero.
use super::super::panel::action;
use super::influence::influences;
use super::media::{optional_flag, options};
use super::*;

pub(super) fn field(ui: &mut Ui, v: &mut Value, key: &str, label: &str, rows: usize) {
    let mut text = v[key].as_str().unwrap_or_default().to_owned();
    ui.small(label);
    let edit = if rows > 1 {
        egui::TextEdit::multiline(&mut text).desired_rows(rows)
    } else {
        egui::TextEdit::singleline(&mut text)
    };
    let hint = match key {
        "lyrics" => "Paste lyrics or write a verse…",
        "style" => "Genre, tempo, instruments, mood…",
        "description" => "Describe the sound or a change to a reference…",
        _ => "",
    };
    let response = text_input(ui, edit.desired_width(ui.available_width()).char_limit(10000).hint_text(hint));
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

fn toggle(ui: &mut Ui, v: &mut Value, key: &str, label: &str) -> Option<egui::Id> {
    let enabled = v.get(key).is_some();
    let checkbox = check_box(ui, label, enabled);
    let clicked = checkbox.clicked();
    if clicked
        && enabled
        && let Some(o) = v.as_object_mut()
    {
        o.remove(key);
    }
    (enabled != clicked).then_some(checkbox.id)
}

pub(super) fn flag(ui: &mut Ui, v: &mut Value, key: &str, label: &str) {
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

pub(super) fn number(ui: &mut Ui, v: &mut Value, key: &str, label: &str, min: f64, max: f64, step: f64) {
    ui.horizontal_wrapped(|ui| {
        if let Some(label_id) = toggle(ui, v, key, label) {
            let mut val = v[key].as_f64().unwrap_or(min);
            if widgets::number_input(ui, None, egui::DragValue::new(&mut val).speed(step).range(min..=max))
                .labelled_by(label_id)
                .changed()
                || v[key].is_null()
            {
                v[key] = if step == 1. { json!(val.round() as u64) } else { json!(val) };
            }
        }
    });
}

fn named_id(ui: &mut Ui, v: &mut Value, names: &BTreeMap<String, (String, String)>, key: &str, label: &str) {
    if let Some((id, name)) = names.get(key)
        && v[key] == id.as_str()
        && !name.is_empty()
    {
        ui.small(format!("{label} · {name}"));
        egui::CollapsingHeader::new(format!("{label} ID")).show(ui, |ui| {
            field(ui, v, key, &format!("{label} ID"), 1);
        });
    } else {
        field(ui, v, key, &format!("{label} ID"), 1);
    }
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
                        self.names.insert(key.into(), (id.into(), title.chars().take(160).collect()));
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
        let op = self.operation.as_str();
        if !self.source_name.is_empty() && (!op.is_empty() || !self.custom) {
            ui.small(format!("From · {}", self.source_name));
        }
        if matches!(op, "cover" | "extend" | "split" | "mashup") {
            egui::CollapsingHeader::new("Source song ID").default_open(self.source_name.is_empty()).show(ui, |ui| {
                let response = text_input(
                    ui,
                    egui::TextEdit::singleline(&mut self.source).desired_width(ui.available_width()).char_limit(128),
                );
                response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::TextInput, ui.is_enabled(), "Source ID"));
                if response.changed() {
                    self.source_name.clear();
                }
            });
        }
        if op == "speech" {
            self.speech(ui);
        } else {
            self.song(ui, account);
        }
        let op = self.operation.as_str();
        let v = &mut self.settings;
        if op != "split" {
            ui.horizontal_wrapped(|ui| {
                if choice_word(ui, "More settings", "More settings", self.advanced).clicked() {
                    self.advanced = !self.advanced;
                }
                let disabled = (account.is_object() && !has(account, "tools", "workspaces-list"))
                    .then_some("Workspace listing unavailable");
                if action(ui, "Workspaces", disabled) {
                    request = Some(json!({"action":"workspaces"}));
                }
            });
            if self.advanced || v["workspace_id"].is_string() {
                named_id(ui, v, &self.names, "workspace_id", "Workspace");
            }
        }
        if !self.advanced || op == "split" {
            return request;
        }
        if op != "speech" {
            field(ui, v, "model", "Model", 1);
            ui.horizontal_wrapped(|ui| {
                for model in
                    account["allowed_models"].as_array().into_iter().flatten().filter_map(Value::as_str).take(30)
                {
                    if choice_word(ui, model, model, v["model"] == model).clicked() {
                        v["model"] = json!(model);
                    }
                }
            });
        }
        number(ui, v, "duration", "Duration (15–360 s)", 15., 360., 1.);
        if op.is_empty() || op == "speech" {
            if v["duration"].is_number() {
                optional_flag(ui, v, "duration_guidance", "Duration guidance");
                optional_flag(ui, v, "duration_strict", "Strict duration");
            } else if let Some(obj) = v.as_object_mut() {
                obj.remove("duration_guidance");
                obj.remove("duration_strict");
            }
            options(ui, v, "vocal_gender", "Vocal gender", &["male", "female"]);
            if op.is_empty() {
                field(ui, v, "midi_upload_id", "MIDI upload ID", 1);
            }
        }
        for (label, key, source, tool) in [
            ("Voice", "voice_id", "voices", "voices-list"),
            ("Custom model", "custom_model_id", "models", "custom-models-list"),
        ] {
            if (op == "speech" && source == "models") || (op == "mashup" && source == "voices") {
                continue;
            }
            named_id(ui, v, &self.names, key, label);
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
        if op != "speech" {
            flag(ui, v, "max_mode", "Max mode · extra credits");
            let mut controls = v["controls"].clone();
            number(ui, &mut controls, "variety", "Variety (0–4)", 0., 4., 1.);
            if controls.as_object().is_some_and(|o| !o.is_empty()) {
                v["controls"] = controls;
            } else if let Some(o) = v.as_object_mut() {
                o.remove("controls");
            }
        }
        request
    }

    fn song(&mut self, ui: &mut Ui, account: &Value) {
        let op = self.operation.as_str();
        let v = &mut self.settings;
        if op == "split" {
            ui.horizontal_wrapped(|ui| {
                for (label, mode) in [("Two parts", "two"), ("Twelve parts", "twelve")] {
                    if choice_word(ui, label, label, v["mode"] == mode).clicked() {
                        v["mode"] = json!(mode);
                    }
                }
            });
            return;
        }
        match op {
            "extend" => {
                number(ui, v, "continue_at", "Continue at (seconds)", 0.4, 86400., 0.1);
                ui.small("Only the continuation is generated.");
            }
            "mashup" => {
                ui.small("Right-click another song in Suno and choose Use as second song.");
                named_id(ui, v, &self.names, "additional_audio_id", "Second song");
            }
            "cover" => {
                ui.small("Add lyrics or choose a voice for vocals.");
            }
            _ => (),
        }
        if op.is_empty() || op == "extend" {
            flag(ui, v, "instrumental", "Instrumental");
        }
        if op.is_empty() && !self.custom {
            field(ui, v, "description", "Description", 3);
            let refs = egui::CollapsingHeader::new("Reference songs")
                .default_open(!self.references.is_empty() && self.source_name.is_empty());
            refs.show(ui, |ui| {
                ui.small("Use Create from this in the Suno browser or paste up to 10 IDs.");
                let reference = text_input(
                    ui,
                    egui::TextEdit::singleline(&mut self.references)
                        .desired_width(ui.available_width())
                        .char_limit(1299),
                );
                reference.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::Role::TextInput, ui.is_enabled(), "Reference song IDs")
                });
                if reference.changed() {
                    self.source_name.clear();
                }
            });
        } else {
            field(ui, v, "title", "Title", 1);
            if v["instrumental"] != true || v["lyrics"].is_string() {
                field(ui, v, "lyrics", "Lyrics", 5);
            }
            field(ui, v, "style", "Style", 2);
            field(ui, v, "negative_style", "Excluded styles", 1);
        }
        influences(ui, v, !account.is_object() || has(account, "features", "controls.advanced"));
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
            "upload" => ("audio-upload-create", ""),
            "video" => ("video-create", ""),
            "speech" => ("speech-create", ""),
            "sounds" => ("sounds-create", ""),
            "mashup" => ("audio-mashups-create", ""),
            "cover" => ("audio-covers-create", "generate.cover"),
            "extend" => ("audio-extensions-create", "generate.extend"),
            "split" => ("audio-stems-create", "generate.stems"),
            _ if e.custom => ("audio-create", "generate.custom"),
            _ => ("audio-create", "generate.simple"),
        };
        if !has(account, "tools", tool) || (!feature.is_empty() && !has(account, "features", feature)) {
            return Some("This Suno account does not offer this operation.");
        }
        let advanced = (e.custom && e.settings.get("negative_style").is_some())
            || e.settings["controls"].as_object().is_some_and(|o| o.keys().any(|name| name != "variety"));
        if advanced && !has(account, "features", "controls.advanced") {
            return Some("Advanced controls unavailable on this account.");
        }
        if e.operation != "video"
            && let Some(model) = e.settings["model"].as_str()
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
        let mut changed = false;

        let remix = matches!(editor.operation.as_str(), "cover" | "extend" | "mashup" | "split");
        let group = if remix { "remix" } else { editor.operation.as_str() };
        let mut pick = None;
        ui.horizontal_wrapped(|ui| {
            for (label, key) in [
                ("Song", ""),
                ("Remix", "remix"),
                ("Upload audio", "upload"),
                ("Speech", "speech"),
                ("Sounds", "sounds"),
                ("Video", "video"),
            ] {
                let tab = choice_word(ui, label, label, group == key);
                show_focus(ui, &tab);
                if tab.clicked() && group != key {
                    pick = Some(if key == "remix" {
                        if editor.references.split(',').filter(|s| !s.trim().is_empty()).count() >= 2 {
                            "mashup"
                        } else {
                            "cover"
                        }
                    } else {
                        key
                    });
                }
            }
        });
        let modes: &[(&str, &str)] = match group {
            "" => &[("Simple", ""), ("Custom", "")],
            "remix" => &[("Cover", "cover"), ("Extend", "extend"), ("Mashup", "mashup"), ("Split stems", "split")],
            _ => &[],
        };
        if !modes.is_empty() {
            ui.horizontal_wrapped(|ui| {
                for &(label, op) in modes {
                    let active = editor.operation == op && (!op.is_empty() || editor.custom == (label == "Custom"));
                    let tab = choice_word(ui, label, label, active);
                    show_focus(ui, &tab);
                    if tab.clicked() && !active {
                        pick = Some(op);
                        if op.is_empty() {
                            editor.custom = label == "Custom";
                        }
                    }
                }
            });
        }
        if let Some(op) = pick {
            editor.switch(op);
            changed = true;
        }
        if changed {
            self.jobs.picker = Value::Null;
        }
        ui.separator();
        let mut request = None;
        ui.push_id((editor.operation.clone(), editor.custom), |ui| match editor.operation.as_str() {
            "upload" => editor.upload(ui, &self.takes),
            "sounds" => editor.sounds(ui),
            "video" => {
                if editor.video(ui, &self.jobs.video_models) {
                    request = Some(json!({"action":"video_models"}));
                }
            }
            _ => request = editor.fields(ui, &self.jobs.account).or_else(|| editor.chooser(ui, &self.jobs.picker)),
        });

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
