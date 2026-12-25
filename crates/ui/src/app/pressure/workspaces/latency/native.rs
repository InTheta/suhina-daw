// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A local picker prepares the same review as a proposal. Only Apply reopens audio.
use super::*;

#[derive(Clone, Default)]
struct Picker {
    target: Target,
    inventory: Value,
    selected: Value,
    name: String,
}

fn key() -> egui::Id {
    egui::Id::unique("audio-profile-picker")
}

pub(in crate::app::pressure::workspaces) fn open_profiles(ctx: &Context) {
    ctx.data_mut(|d| d.insert_temp(key(), true));
    ctx.request_repaint();
}

impl Picker {
    fn show(&mut self, ui: &mut Ui) -> Option<Value> {
        ui.set_width(440.);
        ui.heading("Audio profiles");
        let mut request = None;
        let catalog = &self.inventory;
        ui.label(format!(
            "{} · {}",
            catalog["host"].as_str().unwrap_or_default(),
            catalog["device"].as_str().unwrap_or_default()
        ));
        if let Some(rows) = catalog["profiles"].as_array().filter(|rows| !rows.is_empty()) {
            egui::ScrollArea::vertical().id_salt("stored-profiles").max_height(145.).show(ui, |ui| {
                for row in rows {
                    let name = row["name"].as_str().unwrap_or_default();
                    ui.push_id(name, |ui| {
                        ui.label(format!(
                            "{} · {} Hz · {} frames",
                            row["device"].as_str().unwrap_or_default(),
                            row["sampleRate"],
                            row["bufferFrames"]
                        ));
                        if button_if(ui, name, row["available"] == true)
                            .on_disabled_hover_text("Unavailable on this route")
                            .clicked()
                        {
                            request = Some(json!({"profile":name}));
                        }
                    });
                }
            });
        }
        ui.separator();
        ui.label("Choose a compatible output");
        let selected = &mut self.selected;
        egui::ScrollArea::vertical().id_salt("compatible-outputs").max_height(100.).show(ui, |ui| {
            for d in catalog["devices"].as_array().into_iter().flatten() {
                let name = d["device"].as_str().unwrap_or_default();
                if choice_word(ui, name, name, d["device"] == selected["device"]).clicked() {
                    selected["device"] = d["device"].clone();
                }
            }
        });
        let mut valid = false;
        if let Some(device) =
            catalog["devices"].as_array().and_then(|rows| rows.iter().find(|row| row["device"] == selected["device"]))
        {
            valid = true;
            for (label, options, field) in
                [("Rate (Hz)", "sampleRates", "sampleRate"), ("Block (frames)", "bufferFrames", "bufferFrames")]
            {
                ui.horizontal_wrapped(|ui| {
                    ui.label(label);
                    for item in device[options].as_array().into_iter().flatten() {
                        let text = item.to_string();
                        if choice_word(ui, &text, &format!("{label} {text}"), selected[field] == *item).clicked() {
                            selected[field] = item.clone();
                        }
                    }
                });
                valid &= device[options].as_array().is_some_and(|values| values.contains(&selected[field]));
            }
        }
        text_input(ui, egui::TextEdit::singleline(&mut self.name).char_limit(48).hint_text("Save as (optional)"));
        ui.horizontal(|ui| {
            if button_if(ui, "Close", true).clicked() {
                request = Some(Value::Null)
            }
            if button_if(ui, "Review", valid).clicked() {
                let mut params = selected.clone();
                if !self.name.is_empty() {
                    params["saveAs"] = json!(self.name)
                }
                request = Some(params)
            }
        });
        request
    }
}

impl App {
    pub(super) fn profile_picker(&mut self) {
        let Some(ctx) = self.frame_ctx.clone() else { return };
        let id = key().with("selection");
        let mut picker = ctx.data_mut(|d| d.remove_temp::<Picker>(id));
        let open = ctx.data_mut(|d| d.remove_temp::<bool>(key()).unwrap_or_default())
            || (!ctx.text_edit_focused()
                && ctx.input_mut(|i| i.consume_key(egui::Modifiers::CTRL | egui::Modifiers::ALT, egui::Key::P)));
        if (!open && picker.is_none()) || self.engineer.workspace.latency.as_ref().is_some_and(Proposal::review_pending)
        {
            return;
        }
        let Some(target) = self.studio_target() else { return };
        if let Err(e) = self.review_output() {
            self.status = Status::Error(e);
            return;
        }
        if open {
            match self.latency_profiles(target) {
                Ok(inventory) => {
                    let selected = json!({"device":inventory["device"],"sampleRate":inventory["sampleRate"],"bufferFrames":inventory["bufferFrames"]});
                    picker = Some(Picker { target, inventory, selected, name: String::new() });
                }
                Err(e) => {
                    self.status = Status::Error(e);
                    return;
                }
            }
        }
        let Some(mut picker) = picker.filter(|p| p.target == target) else { return };
        let modal = crate::kit::floating::modal(&ctx, key()).show(&ctx, |ui| picker.show(ui));
        if let Some(params) = &modal.inner {
            if !params.is_null()
                && let Err(e) = self.begin_latency(target, params, true)
            {
                self.status = Status::Error(e)
            }
        } else if !modal.should_close() {
            ctx.data_mut(|d| d.insert_temp(id, picker));
        }
    }
}
