// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A fixed listening exercise for the local demo project. UI and remote controls share one review.
use super::*;

#[derive(Default)]
pub(super) struct Review {
    ticket: String,
    applied: Option<Applied>,
}

struct Applied {
    revision: (u64, u64),
    history: (usize, u64),
}

const EQ: &str = "200 Hz bell −2 dB   ·   5 kHz shelf +3 dB";

fn empty_main(s: &Session) -> bool {
    s.project().main_channel().is_some_and(|c| c.devices.is_empty())
}

impl Assistant {
    #[cfg(test)]
    pub(in crate::app::pressure) fn demo_wait(&mut self, s: &mut Session, deck: &mut Master) {
        self.poll(s, deck);
        if let Some(rx) = self.pending.take() {
            self.finish(s, deck, rx.recv().unwrap());
        }
    }

    fn demo_undoable(&self, s: &Session) -> bool {
        self.phase == "accepted"
            && self.demo.applied.as_ref().is_some_and(|edit| {
                edit.revision == Self::revision(s) && edit.history == s.undo_steps() && s.can_undo()
            })
    }

    fn demo_review(&self, s: &Session) -> Option<&str> {
        let owned = self.plan.is_some() && self.ticket == self.demo.ticket;
        (owned || self.demo_undoable(s)).then_some(self.demo.ticket.as_str())
    }

    pub(in crate::app::pressure) fn demo_control(
        &mut self,
        s: &mut Session,
        deck: &mut Master,
        p: &Value,
    ) -> Result<Value, String> {
        self.poll(s, deck);
        deck.poll();
        let action = p["action"].as_str().ok_or("Choose a demo action")?;
        if !matches!(action, "status" | "measure" | "prepare") {
            let ticket = self.demo_review(s).ok_or("Start a fresh demo review")?;
            if p["review"].as_str() != Some(ticket) {
                return Err("The demo review has changed".into());
            }
        }
        match action {
            "status" => {}
            "measure" => {
                if !empty_main(s) {
                    return Err("Start with an empty Main chain".into());
                }
                self.command(s, deck, "studio.masterCapture", &json!({}))?;
                self.demo = Review::default();
            }
            "prepare" => {
                if !empty_main(s) || !matches!(self.phase, "measured" | "discarded") || deck.pending.is_some() {
                    return Err("Measure the demo with an empty Main first".into());
                }
                let proposal = json!({"changes":[{"id":"eq","params":{"a2Gain":-2.0,"a4Gain":3.0}}]});
                self.command(s, deck, "studio.masterPropose", &proposal)?;
                self.provider = "Fixed offline EQ".into();
                self.demo.ticket = self.ticket.clone();
                let review = json!({"review":self.ticket});
                self.command(s, deck, "studio.masterAudition", &review)?;
            }
            "discard" => {
                self.command(s, deck, "studio.masterDiscard", p)?;
                self.demo = Review::default();
            }
            "apply" => {
                if deck.blind {
                    return Err("Reveal the comparison before applying the EQ".into());
                }
                self.command(s, deck, "studio.masterAccept", p)?;
                self.demo.applied = Some(Applied { revision: Self::revision(s), history: s.undo_steps() });
            }
            "undo" => {
                if !self.demo_undoable(s) || blocked(s) || s.comparing_mix() {
                    return Err("Undo requires stopped transport and the demo EQ as the last edit".into());
                }
                s.execute("edit.undo", &json!({})).map_err(|e| e.to_string())?;
                self.demo = Review::default();
                self.clear(deck, "undone");
            }
            "play" | "stop" | "a" | "b" | "blind" | "reveal" => {
                if self.phase != "ready" || self.previous.is_none() {
                    return Err("Wait for both renders".into());
                }
                let mut control = json!({"matched":true,"trim_a_db":0,"trim_b_db":0});
                match action {
                    "play" => control["playing"] = json!(true),
                    "stop" => control["playing"] = json!(false),
                    "a" | "b" => control["side"] = json!(action.to_ascii_uppercase()),
                    _ => control["blind"] = json!(action == "blind"),
                }
                deck.control(&control, blocked(s))?;
            }
            _ => return Err("Unknown demo action".into()),
        }
        Ok(json!({
            "state":if self.phase.is_empty() {"idle"} else {self.phase},
            "review":self.demo_review(s), "canUndo":self.demo_undoable(s),
            "pending":self.pending.is_some(), "metrics":self.metrics, "error":self.error,
            "proposal":self.plan.as_ref().map(MasterPlan::details),
            "comparison":self.previous.as_ref().map(|_|deck.state()),
            "review_summary":self.review_summary(deck),"fixedEq":EQ
        }))
    }

    pub(in crate::app::pressure) fn demo_panel(&mut self, ui: &mut Ui, s: &mut Session, deck: &mut Master) -> bool {
        self.poll(s, deck);
        deck.poll();
        self.history_panel(ui, s, deck);
        self.validation.show(ui, blocked(s));
        let stopped = !blocked(s);
        let mut next = None;
        let step = if self.demo_undoable(s) {
            4
        } else if self.phase == "ready" {
            3
        } else if self.metrics["integrated_lufs"].is_number() {
            2
        } else {
            1
        };
        let (bar, _) = ui.allocate_exact_size(egui::vec2(ui.available_width().max(8.), 4.), egui::Sense::hover());
        let pitch = bar.width() / 4.;
        for i in 0..4 {
            let rect = egui::Rect::from_min_size(
                bar.min + egui::vec2(i as f32 * pitch, 0.),
                egui::vec2((pitch - 3.).max(1.), 4.),
            );
            ui.painter().rect_filled(
                rect,
                2.,
                if i < step { egui::Color32::from_rgb(111, 223, 184) } else { ui.visuals().faint_bg_color },
            );
        }
        ui.add_space(5.);
        ui.heading("Night Signal");
        ui.small("2-minute listening guide   ·   Offline");
        if !stopped {
            ui.label("Stop the arrangement and recording to continue.");
        }
        if self.pending.is_some() {
            ui.horizontal_wrapped(|ui| {
                ui.spinner();
                ui.label(if self.phase == "rendering" {
                    "2 / 4    Rendering and matching A and B…"
                } else {
                    "1 / 4    Measuring the arrangement…"
                });
            });
            ui.ctx().request_repaint_after(Duration::from_millis(100));
        } else if self.demo_undoable(s) {
            ui.strong("4 / 4    EQ applied to Main");
            ui.small(EQ);
            ui.label("Play the arrangement to hear the edit. Undo removes both bands in one step.");
            if button_if(ui, "Undo EQ", stopped).clicked() {
                next = Some("undo");
            }
        } else if !empty_main(s) {
            ui.label("The guide starts with an empty Main. Your current chain is preserved.");
        } else if self.phase == "ready" && self.demo_review(s).is_some() {
            ui.strong("3 / 4    Compare at matched loudness");
            ui.small("Switch sides as the beat plays. Listen to the weight of the kick and the edge of the hats.");
            let playing = deck.playing();
            let blind = deck.blind;
            ui.horizontal_wrapped(|ui| {
                if button_if(ui, if playing { "Pause" } else { "Play A/B" }, stopped || playing).clicked() {
                    next = Some(if playing { "stop" } else { "play" });
                }
                for (b, label, action) in [(false, "A", "a"), (true, "B", "b")] {
                    if choice_word(ui, label, label, deck.side_b == b).clicked() {
                        next = Some(action);
                    }
                }
                if button(ui, if blind { "Reveal" } else { "Blind test" }).clicked() {
                    next = Some(if blind { "reveal" } else { "blind" });
                }
            });
            if let Some(data) = deck.analysis.as_ref() {
                ui.small(format!("{:.1} / {:.1} s   ·   System default output", deck.cursor(), data.seconds));
                if blind {
                    ui.label("Pick a favorite, then reveal to see which mix you chose.");
                } else {
                    let [a, b] = deck.gains(data);
                    ui.strong(if deck.side_b { "Selected B · EQ" } else { "Selected A · Original" });
                    ui.label(format!("A  Original {a:+.1} dB    B  EQ {b:+.1} dB"));
                    ui.small("Monitor gain only. Main stays unchanged until you apply the EQ.");
                    self.summary_panel(ui, deck);
                    ui.small(EQ);
                }
            }
            if playing {
                ui.ctx().request_repaint_after(Duration::from_millis(80));
            }
            ui.horizontal_wrapped(|ui| {
                if button_if(ui, "Apply EQ to Main", stopped && !blind).clicked() {
                    next = Some("apply");
                }
                if button(ui, "Discard").clicked() {
                    next = Some("discard");
                }
            });
        } else if self.plan.is_some() {
            if self.demo_review(s).is_some() && button(ui, "Discard proposal").clicked() {
                next = Some("discard");
            }
        } else if let Some(lufs) = self.metrics["integrated_lufs"].as_f64() {
            if self.phase == "discarded" {
                ui.label("Discarded. Main is unchanged.");
            }
            ui.strong("2 / 4    Preview a fixed EQ curve");
            if let Some(peak) = self.metrics["true_peak_dbtp"].as_f64() {
                ui.label(format!("Original   {lufs:.1} LUFS   ·   {peak:.1} dBTP"));
            }
            ui.small(EQ);
            ui.label("Cut a little low midrange and lift the highs. Both versions render locally.");
            if button_if(ui, "Prepare matched A/B", stopped).clicked() {
                next = Some("prepare");
            }
        } else {
            if self.phase == "undone" {
                ui.label("Undone. The original Main chain is back.");
            }
            if self.phase == "measured" {
                ui.label("No loudness reading. Check the arrangement for silence.");
            }
            ui.strong("1 / 4    Measure the mix");
            ui.label("Measure all 16 bars, compare a fixed EQ at equal loudness, then keep it or undo it.");
            if button_if(ui, "Measure mix", stopped).clicked() {
                next = Some("measure");
            }
        }
        if let Some(error) = self.error.as_ref().or(deck.error.as_ref()) {
            ui.colored_label(ui.visuals().warn_fg_color, error);
        }
        ui.separator();
        if let Some(action) = next {
            let request = json!({"action":action,"review":self.demo_review(s)});
            ui.ctx().request_repaint();
            match self.demo_control(s, deck, &request) {
                Ok(_) => return matches!(action, "apply" | "undo"),
                Err(e) => self.error = Some(e),
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn demo_rejects_an_unrelated_assistant_review() {
        let mut s = Session::new(suhina_session::blank_project());
        let mut deck = Master::default();
        let mut assistant = Assistant::default();
        assistant.stage(&mut s, &json!([{"id":"utility","params":{}}])).unwrap();
        let request = json!({"action":"discard","review":assistant.ticket});
        assert!(assistant.demo_control(&mut s, &mut deck, &request).is_err());
        assert!(assistant.plan.is_some());
        assert!(empty_main(&s));
    }

    #[test]
    fn demo_undo_cannot_remove_a_later_edit_even_after_native_undo() {
        let mut s = Session::new(suhina_session::blank_project());
        let mut deck = Master::default();
        let mut assistant = Assistant { phase: "accepted", ..Default::default() };
        let add = json!({"track":"main","id":"utility"});
        s.execute("device.add", &add).unwrap();
        assistant.demo.ticket = "accepted".into();
        assistant.demo.applied = Some(Applied { revision: Assistant::revision(&s), history: s.undo_steps() });
        assert!(assistant.demo_undoable(&s));
        let request = json!({"action":"undo","review":"accepted"});
        s.execute("device.add", &add).unwrap();
        assert!(assistant.demo_control(&mut s, &mut deck, &request).is_err());
        assert_eq!(s.project().main_channel().unwrap().devices.len(), 2);
        s.execute("edit.undo", &json!({})).unwrap();
        assert!(assistant.demo_control(&mut s, &mut deck, &request).is_err());
        assert_eq!(s.project().main_channel().unwrap().devices.len(), 1);
    }
}
