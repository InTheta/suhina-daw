// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later
//! Leave optional sliders out of a request until the musician enables or moves one.
use super::*;

pub(super) fn influences(ui: &mut Ui, settings: &mut Value, granted: bool) {
    let mut controls = settings["controls"].clone();
    for (key, name, hint) in [
        ("weirdness", "Weirdness", "Conventional to experimental"),
        ("style_influence", "Style Influence", "Loose interpretation to close adherence to your style"),
        ("audio_influence", "Audio Influence", "Free interpretation to close resemblance to the source"),
    ] {
        ui.push_id(key, |ui| {
            let set = controls.get(key).is_some();
            let percent = controls[key].as_f64().map(|value| (value * 100.).round());
            ui.horizontal_wrapped(|ui| {
                ui.add_enabled_ui(granted || set, |ui| {
                    let enable = check_box(ui, name, set).on_hover_text(hint);
                    show_focus(ui, &enable);
                    if enable.clicked() {
                        if set {
                            if let Some(values) = controls.as_object_mut() {
                                values.remove(key);
                            }
                        } else {
                            controls[key] = json!(0.5);
                        }
                    }
                });
                if let Some(percent) = percent {
                    ui.colored_label(crate::kit::element::accent_ink(), format!("{percent:.0}%"));
                } else {
                    ui.small(if granted { "Auto" } else { "Unavailable" });
                }
            });
            ui.add_enabled_ui(granted, |ui| {
                let (id, rect) = ui.allocate_space(egui::vec2(ui.available_width(), 17.));
                if let Some((value, _)) =
                    widgets::percent_slider(ui, ui.painter(), rect, id, name, percent.unwrap_or(50.), set)
                {
                    controls[key] = json!(value / 100.);
                }
            });
        });
    }
    if controls.as_object().is_some_and(|o| !o.is_empty()) {
        settings["controls"] = controls;
    } else if let Some(o) = settings.as_object_mut() {
        o.remove("controls");
    }
}
