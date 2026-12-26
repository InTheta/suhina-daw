// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use crate::kit::widgets::text_input;

impl Assistant {
    pub(in crate::app::pressure) fn panel(&mut self, ui: &mut Ui, s: &mut Session, deck: &mut Master) -> bool {
        self.poll(s, deck);
        ui.heading("Mastering assistant");
        self.history_panel(ui, s, deck);
        self.validation.show(ui, blocked(s));
        ui.small("Measure the current arrangement. Review every change before applying it.");
        let mut action = None;
        if self.pending.is_some() {
            ui.spinner();
            ui.small(match self.phase {
                "advising" => "Waiting for measured advice…",
                "rendering" => "Rendering current and proposed chains…",
                _ => "Measuring the full arrangement…",
            });
            ui.ctx().request_repaint_after(Duration::from_millis(150));
        }
        if self.plan.is_none() && self.pending.is_none() {
            if button_if(ui, "Measure project", !blocked(s)).clicked() {
                action = Some(("studio.masterCapture", json!({})));
            }
            if blocked(s) {
                ui.small("Stop playback and recording first.");
            }
        }
        if let Some(i) = self.metrics["integrated_lufs"].as_f64() {
            let fmt = |k: &str| self.metrics[k].as_f64().map_or_else(|| "—".to_owned(), |v| format!("{v:.2}"));
            ui.label(format!("{i:.2} LUFS   ·   {} dBTP", fmt("true_peak_dbtp")));
            ui.small(format!("Headroom {} dB   ·   Range {} LU", fmt("headroom_db"), fmt("lra_lu")));
            ui.small(format!("Correlation {}   ·   Side / mid {} dB", fmt("correlation"), fmt("side_mid_db")));
            if self.plan.is_none() && self.pending.is_none() {
                ui.horizontal_wrapped(|ui| {
                    for (claude, name) in [(false, "Codex"), (true, "Claude Code")] {
                        if choice_word(ui, name, &format!("Master with {name}"), self.claude == claude).clicked() {
                            self.claude = claude;
                        }
                    }
                });
                text_input(
                    ui,
                    egui::TextEdit::multiline(&mut self.goal)
                        .desired_width(ui.available_width())
                        .desired_rows(2)
                        .char_limit(500)
                        .hint_text("Describe the change you want"),
                );
                ui.small("Shares your goal, meter readings and processor settings. No audio.");
                if button_if(ui, "Ask for a proposal", !self.goal.trim().is_empty() && !blocked(s)).clicked() {
                    action = Some((
                        "studio.masterSuggest",
                        json!({"provider":if self.claude{"Claude Code"}else{"Codex"},"goal":self.goal.trim()}),
                    ));
                }
                if button_if(ui, "Stage native chain", !blocked(s))
                    .on_hover_text("Review a starting point with EQ, mono bass, multiband dynamics and a limiter")
                    .clicked()
                {
                    action = Some((
                        "studio.masterPropose",
                        json!({"changes":[
                            {"id":"eq","params":{"a2Gain":-0.5}},
                            {"id":"utility","params":{"bassMono":1,"bassMonoFrequency":100}},
                            {"id":"multiband","params":{"lowCrossover":115}},
                            {"id":"limiter","params":{"release":0.08}}
                        ]}),
                    ));
                }
                ui.collapsing("Existing hosted processor", |ui| {
                    // master_context also describes every native parameter. Only a
                    // hosted Main processor can supply controls to this picker.
                    let chain = if s.project().main_channel().is_some_and(|main| {
                        main.devices.iter().any(|d| !matches!(d.kind, suhina_engine::model::DeviceKind::Builtin(_)))
                    }) {
                        s.master_context()
                    } else {
                        Value::Null
                    };
                    let mut found = false;
                    for d in chain["devices"].as_array().into_iter().flatten() {
                        if d["kind"] == "builtin" || d["available"] != true {
                            continue;
                        }
                        let Some(index) = d["index"].as_u64() else { continue };
                        ui.label(d["name"].as_str().unwrap_or("Plug-in"));
                        egui::ScrollArea::vertical().id_salt(("hosted-parameters", index)).max_height(130.).show(
                            ui,
                            |ui| {
                                for param in d["params"].as_array().into_iter().flatten() {
                                    let (Some(id), Some(current)) = (param["id"].as_str(), param["value"].as_f64())
                                    else {
                                        continue;
                                    };
                                    found = true;
                                    let label = param["name"].as_str().unwrap_or(id);
                                    if ui
                                        .selectable_label(
                                            self.hosted
                                                .as_ref()
                                                .is_some_and(|(i, k, _)| *i == index as usize && k == id),
                                            label,
                                        )
                                        .clicked()
                                    {
                                        self.hosted = Some((index as usize, id.to_owned(), current));
                                    }
                                }
                            },
                        );
                    }
                    if !found {
                        ui.small(
                            "No verified plug-in controls. Add an installed effect to Main or use the native chain.",
                        );
                    } else if let Some((index, id, value)) = &mut self.hosted {
                        ui.add(egui::Slider::new(value, 0.0..=1.).text("Normalized"));
                        if button(ui, "Stage parameter").clicked() {
                            action = Some((
                                "studio.masterPropose",
                                json!({"changes":[{"device":*index,"params":{(id.clone()):*value}}]}),
                            ));
                        }
                    }
                });
            }
        } else if !self.metrics.is_null() {
            ui.small("Loudness unavailable. Check silence and duration.");
        }
        if let Some(plan) = &self.plan {
            ui.separator();
            ui.strong(format!("{} proposal", self.provider));
            if !self.comment.is_empty() {
                ui.label(&self.comment);
            }
            let details = plan.details();
            for edit in details["changes"].as_array().into_iter().flatten() {
                let name = edit["name"].as_str().unwrap_or("Device");
                ui.strong(if edit["added"] == true { format!("+ {name}") } else { name.into() });
                for p in edit["params"].as_array().into_iter().flatten() {
                    ui.small(format!(
                        "{}   {} → {} {}",
                        p["name"].as_str().unwrap_or("?"),
                        p["before"],
                        p["after"],
                        p["unit"].as_str().unwrap_or_default()
                    ));
                }
            }
            for w in details["warnings"].as_array().into_iter().flatten() {
                if let Some(msg) = w.as_str() {
                    ui.label(msg);
                }
            }
            if self.phase == "ready" {
                if deck.blind {
                    ui.small("Reveal the comparison to see the review summary.");
                } else {
                    ui.label("A is current. B is proposed. Use Play A/B to compare.");
                    self.summary_panel(ui, deck);
                }
            }
            ui.horizontal_wrapped(|ui| {
                let params = json!({"review":self.ticket});
                if self.phase == "staged" && button_if(ui, "Prepare A/B", !blocked(s)).clicked() {
                    action = Some(("studio.masterAudition", params.clone()));
                }
                if self.phase == "ready" && button_if(ui, "Apply to Main", !blocked(s) && !deck.blind).clicked() {
                    action = Some(("studio.masterAccept", params.clone()));
                }
                if button(ui, "Discard").clicked() {
                    action = Some(("studio.masterDiscard", params));
                }
            });
        }
        if self.phase == "accepted" {
            ui.label("Applied to Main · Undo restores the previous chain");
        }
        if self.phase == "discarded" {
            ui.label("Discarded · Main unchanged");
        }
        if let Some(e) = &self.error {
            ui.colored_label(ui.visuals().warn_fg_color, e);
        }
        ui.separator();
        if let Some((id, p)) = action {
            match self.command(s, deck, id, &p) {
                Ok(_) => {
                    ui.ctx().request_repaint();
                    return id == "studio.masterAccept";
                }
                Err(e) => self.error = Some(e),
            }
        }
        false
    }
}
