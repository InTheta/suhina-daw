// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;

fn reading(v: &Value, key: &str) -> String {
    v[key].as_f64().map_or_else(|| "—".into(), |n| format!("{n:.2}"))
}

impl Master {
    pub(in crate::app::pressure) fn panel(&mut self, ui: &mut Ui, s: &Session, locked: bool) {
        self.poll();
        ui.heading("Master comparison");
        ui.small("WAV renders · System default output");
        ui.horizontal_wrapped(|ui| {
            for (label, pair) in [("Measure WAV…", false), ("Compare A/B…", true)] {
                if button_if(ui, label, self.pending.is_none() && !locked).clicked() {
                    self.stop();
                    self.picker = Some(pair);
                }
            }
            if !locked && self.analysis.is_some() && button(ui, "Clear").clicked() {
                *self = Self::default();
            }
        });
        if self.pending.is_some() {
            ui.small("Measuring loudness and alignment…");
            ui.ctx().request_repaint_after(Duration::from_millis(100));
        }
        if let Some(e) = &self.error {
            ui.colored_label(ui.visuals().warn_fg_color, e);
        }
        if let Some(data) = &self.analysis {
            let pair = data.pair.is_some();
            let mut change = json!({});
            let gains = if pair { self.gains(data) } else { [0.; 2] };
            let seconds = self.cursor();
            for (index, v) in data.sources.iter().enumerate() {
                let side = if index == 0 { "A" } else { "B" };
                ui.separator();
                ui.horizontal_wrapped(|ui| {
                    if pair
                        && choice_word(ui, side, &format!("Listen to {side}"), index == usize::from(self.side_b))
                            .clicked()
                    {
                        change["side"] = json!(side);
                    }
                    let name = if self.blind { "Hidden" } else { v["name"].as_str().unwrap_or("WAV") };
                    ui.add(egui::Label::new(egui::RichText::new(name).strong()).truncate()).on_hover_text(name);
                });
                if !self.blind {
                    ui.label(format!(
                        "{} LUFS   ·   {} dBTP",
                        reading(v, "integrated_lufs"),
                        reading(v, "true_peak_dbtp")
                    ));
                    ui.small(format!(
                        "Short {} LUFS   ·   Range {} LU",
                        data.short_term(index, seconds).map_or_else(|| "—".into(), |v| format!("{v:.2}")),
                        reading(v, "lra_lu")
                    ));
                    if pair {
                        ui.horizontal_wrapped(|ui| {
                            let key = if index == 0 { "trim_a_db" } else { "trim_b_db" };
                            let mut trim = self.trim[index];
                            ui.label("Trim");
                            if ui
                                .add(egui::DragValue::new(&mut trim).speed(0.1).range(-12.0..=12.0).suffix(" dB"))
                                .changed()
                            {
                                change[key] = json!(trim);
                            }
                            ui.small(format!("Net {:+.2} dB", gains[index]));
                        });
                    }
                }
            }
            if pair {
                let playing = self.playing();
                let mut pos = seconds;
                if ui.add(egui::Slider::new(&mut pos, 0.0..=data.seconds).suffix(" s").fixed_decimals(2)).changed() {
                    change["seconds"] = json!(pos);
                }
                ui.horizontal_wrapped(|ui| {
                    if button_if(ui, if playing { "Pause" } else { "Play A/B" }, !blocked(s)).clicked() {
                        change["playing"] = json!(!playing);
                    }
                    if button(ui, "Rewind").clicked() {
                        change["seconds"] = json!(0.);
                    }
                    if choice_word(ui, "Match", "Match loudness", !self.raw).clicked() {
                        change["matched"] = json!(self.raw);
                    }
                    if button(ui, if self.blind { "Reveal" } else { "Blind" }).clicked() {
                        change["blind"] = json!(!self.blind);
                    }
                });
                if !self.blind {
                    ui.small(format!("B delay {:+} frames · {:.1} kHz", data.delay, f64::from(data.rate) / 1000.));
                }
                if blocked(s) {
                    ui.small("Stop the arrangement to audition.");
                }
                if playing {
                    ui.ctx().request_repaint_after(Duration::from_millis(65));
                }
                if change.as_object().is_some_and(|o| !o.is_empty())
                    && let Err(e) = self.control(&change, blocked(s))
                {
                    self.error = Some(e);
                }
            }
        }
        ui.separator();
        let delay = latency(s);
        if let (Some(pre), Some(main)) = (delay["pre_main_frames"].as_u64(), delay["main_frames"].as_u64()) {
            ui.small(format!("Before Main {pre} + Main {main} frames · {} ms", reading(&delay, "ms")));
        }
    }
}
