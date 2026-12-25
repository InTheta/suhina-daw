// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later
//! Non-song requests and the local upload source selector.
use super::super::panel::action;
use super::settings::{field, flag, number};
use super::*;

pub(super) fn options(ui: &mut Ui, v: &mut Value, key: &str, label: &str, choices: &[&str]) {
    ui.push_id(key, |ui| {
        ui.small(label);
        ui.horizontal_wrapped(|ui| {
            for &item in std::iter::once(&"Auto").chain(choices) {
                let selected = v[key].as_str().unwrap_or("Auto") == item;
                let button = choice_word(ui, item, &format!("{label} · {item}"), selected);
                show_focus(ui, &button);
                if button.clicked() {
                    if item == "Auto" {
                        if let Some(obj) = v.as_object_mut() {
                            obj.remove(key);
                        }
                    } else {
                        v[key] = json!(item);
                    }
                }
            }
        });
    });
}

pub(super) fn optional_flag(ui: &mut Ui, v: &mut Value, key: &str, label: &str) {
    ui.push_id(key, |ui| {
        ui.small(label);
        let current = v[key].as_bool();
        if let Some(selected) = crate::kit::controls::options(
            ui,
            label,
            &[("Auto", None), ("On", Some(true)), ("Off", Some(false))],
            current,
        ) {
            if let Some(value) = selected {
                v[key] = json!(value);
            } else if let Some(obj) = v.as_object_mut() {
                obj.remove(key);
            }
        }
    });
}

impl Editor {
    pub(super) fn upload(&mut self, ui: &mut Ui, takes: &BTreeMap<Take, Vec<TakeFile>>) {
        ui.small("Local WAV or MP3 · paste a full path");
        let edit = text_input(
            ui,
            egui::TextEdit::singleline(&mut self.source).desired_width(ui.available_width()).char_limit(4096),
        );
        edit.widget_info(|| egui::WidgetInfo::labeled(egui::Role::TextInput, ui.is_enabled(), "Upload path"));
        if action(ui, if self.show_takes { "Hide takes" } else { "Choose local take" }, None) {
            self.show_takes = !self.show_takes;
        }
        if self.show_takes {
            let mut count = 0;
            egui::ScrollArea::vertical().id_salt("upload-takes").max_height(145.).show(ui, |ui| {
                for take in takes.values().flatten().filter(|take| take.unavailable.is_none()) {
                    let Some(path) = take.path.as_ref() else { continue };
                    let Some(ext) = path.extension().and_then(|s| s.to_str()) else { continue };
                    if !(ext.eq_ignore_ascii_case("wav") || ext.eq_ignore_ascii_case("mp3")) {
                        continue;
                    }
                    let Some(path) = path.to_str() else { continue };
                    count += 1;
                    ui.push_id(count, |ui| {
                        let (short, _) = middle_cut(
                            ui.painter(),
                            &take.name,
                            &theme::ui_font(theme::TEXT_SMALL),
                            (ui.available_width() - 20.).max(10.),
                        );
                        let pick = choice(ui, &short, self.source == path).on_hover_text(path);
                        show_focus(ui, &pick);
                        if pick.clicked() {
                            self.source = path.into();
                            self.show_takes = false;
                        }
                    });
                }
                if count == 0 {
                    ui.small("No WAV or MP3 takes loaded.");
                }
            });
        }
        field(ui, &mut self.settings, "title", "Title", 1);
        ui.small("Submit only audio you have permission to share with Suno.");
    }

    pub(super) fn speech(&mut self, ui: &mut Ui) {
        let v = &mut self.settings;
        ui.horizontal_wrapped(|ui| {
            for (label, generated) in [("Script", false), ("Prompt", true)] {
                let tab = choice_word(ui, label, label, self.spoken_prompt == generated);
                show_focus(ui, &tab);
                if tab.clicked() && self.spoken_prompt != generated {
                    self.spoken_prompt = generated;
                    std::mem::swap(v, &mut self.alternate_speech);
                }
            }
        });
        if self.spoken_prompt {
            field(ui, v, "prompt", "Describe what the speaker should say", 4);
        } else {
            field(ui, v, "script", "Read verbatim", 6);
            field(ui, v, "style", "Delivery and tone", 2);
            field(ui, v, "negative_style", "Excluded styles", 1);
        }
        field(ui, v, "title", "Title", 1);
        flag(ui, v, "backing_music", "Backing music");
    }

    pub(super) fn sounds(&mut self, ui: &mut Ui) {
        let v = &mut self.settings;
        field(ui, v, "description", "Sound effect or loop", 3);
        field(ui, v, "title", "Title", 1);
        flag(ui, v, "loop", "Seamless loop");
        number(ui, v, "tempo", "Tempo (BPM)", 1., 300., 1.);
        options(
            ui,
            v,
            "key",
            "Key",
            &[
                "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B", "Cm", "C#m", "Dm", "D#m", "Em", "Fm",
                "F#m", "Gm", "G#m", "Am", "A#m", "Bm",
            ],
        );
    }

    pub(super) fn video(&mut self, ui: &mut Ui, models: &Value) -> bool {
        let v = &mut self.settings;
        field(ui, v, "prompt", "Scene, movement and camera", 4);
        field(ui, v, "song_id", "Song ID · optional soundtrack", 1);
        if v["song_id"].is_string() || v.get("song_start_s").is_some() {
            number(ui, v, "song_start_s", "Song start (s)", 0., 86400., 0.1);
        }
        number(ui, v, "duration_s", "Duration (s)", 1., 360., 0.1);
        options(ui, v, "aspect", "Aspect ratio", &["21:9", "16:9", "4:3", "1:1", "3:4", "9:16"]);
        if v["song_id"].is_string() || v.get("lip_sync").is_some() {
            optional_flag(ui, v, "lip_sync", "Lip sync");
        }
        let refresh = action(ui, if models.is_array() { "Refresh models" } else { "Browse video models" }, None);
        let rows = models.as_array().map_or(&[][..], Vec::as_slice);
        ui.horizontal_wrapped(|ui| {
            for model in rows {
                if let (Some(label), Some(id)) = (model["label"].as_str(), model["id"].as_str())
                    && choice_word(ui, label, label, v["model"] == id).clicked()
                    && let Some(o) = v.as_object_mut()
                {
                    o.remove("resolution");
                    if o.get("model").is_some_and(|m| m == id) {
                        o.remove("model");
                    } else {
                        o.insert("model".into(), json!(id));
                    }
                }
            }
        });
        if let Some(row) = rows.iter().find(|row| row["id"] == v["model"]) {
            let sizes: Vec<_> = row["resolutions"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
            options(ui, v, "resolution", "Resolution", &sizes);
        } else {
            field(ui, v, "model", "Video model · blank uses Suno default", 1);
            field(ui, v, "resolution", "Resolution", 1);
        }
        options(ui, v, "speed", "Speed", &["standard", "turbo"]);
        refresh
    }
}
