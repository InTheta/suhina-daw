// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Keep the UI and attached editor on exactly the same redacted text.
use super::*;

fn content(entry: &suhina_session::MasterReview) -> String {
    summary::with_outcome(&entry.text, entry.outcome)
}

impl Assistant {
    pub(super) fn record_text(&self, deck: &Master, outcome: &str) -> Option<String> {
        let mut pair =
            if self.previous.is_some() && !deck.blind { deck.state() } else { json!({"blind":false,"pair":false}) };
        pair["latency"] = self.latency.clone();
        summary::report(&pair, &self.plan.as_ref()?.details(), outcome)
    }

    pub(super) fn dismiss_record(&self, s: &mut Session, deck: &Master, stale: bool) {
        if self.revision.is_some_and(|r| r.0 == s.studio_identity())
            && let Some(text) = self.record_text(deck, if stale { "stale" } else { "discarded" })
        {
            s.dismiss_master_review(self.record_key, text, stale);
        }
    }

    pub(super) fn history_command(&self, s: &Session, deck: &Master, id: &str, p: &Value) -> Result<Value, String> {
        if deck.blind {
            return Err("Reveal the comparison before opening review history".into());
        }
        if id == "studio.masterHistory" {
            let rows: Vec<_> = s
                .master_reviews()
                .map(|r| json!({"id":r.id,"outcome":r.outcome,"unix_seconds":r.unix_seconds,"text":content(r)}))
                .collect();
            return Ok(json!({"reviews":rows,"scope":"session","limit":32}));
        }
        let entry = s.master_reviews().find(|r| p["id"] == r.id).ok_or("Select a review in this session")?;
        let filename = export::save(&entry.id, &content(entry))?;
        Ok(json!({"id":entry.id,"filename":filename,"saved":true}))
    }

    pub(super) fn history_panel(&mut self, ui: &mut Ui, s: &Session, deck: &Master) {
        let count = s.master_reviews().len();
        if count == 0 || deck.blind {
            return;
        }
        let owner = s.studio_identity();
        egui::CollapsingHeader::new(format!("Review history · {count}")).id_salt(("master-history", owner)).show(
            ui,
            |ui| {
                ui.small("Last 32 outcomes in this session. Export to keep a copy after closing.");
                for r in s.master_reviews() {
                    let label = match r.outcome {
                        "accepted" => "Applied",
                        "discarded" => "Discarded",
                        "undone" => "Undone",
                        "redone" => "Redone",
                        _ => "Stale",
                    };
                    let t = r.unix_seconds % 86400;
                    let title = format!("{label}   {:02}:{:02}:{:02} UTC", t / 3600, t / 60 % 60, t % 60);
                    egui::CollapsingHeader::new(title).id_salt(&r.id).show(ui, |ui| {
                        let text = content(r);
                        ui.label(&text);
                        ui.horizontal_wrapped(|ui| {
                            if button(ui, "Copy text").clicked() {
                                ui.ctx().copy_text(text);
                            }
                            if button(ui, "Export text")
                                .on_hover_text("Save this preview in Music/Pressure/Reviews")
                                .clicked()
                            {
                                let result = self.history_command(s, deck, "studio.masterExport", &json!({"id":r.id}));
                                self.export_notice = Some((
                                    owner,
                                    match result {
                                        Ok(v) => format!(
                                            "Saved in Music/Pressure/Reviews · {}",
                                            v["filename"].as_str().unwrap_or_default()
                                        ),
                                        Err(e) => e,
                                    },
                                ));
                            }
                        });
                    });
                }
                if let Some((key, message)) = &self.export_notice
                    && *key == owner
                {
                    ui.small(message);
                }
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::{Harness, kittest::Queryable};

    #[test]
    fn preview_and_export_fit_a_narrow_panel_and_disappear_when_blind() {
        let mut session = Session::new(suhina_session::blank_project());
        session.dismiss_master_review(42, "Pressure Studio · Discarded\nNo rendered comparison".into(), false);
        let t = session.master_reviews().next().unwrap().unix_seconds % 86400;
        let title = format!("Discarded   {:02}:{:02}:{:02} UTC", t / 3600, t / 60 % 60, t % 60);
        let mut h = Harness::builder().allow_missing_glyphs().with_size(egui::vec2(292., 500.)).build_ui_state(
            |ui, (assistant, deck, session): &mut (Assistant, Master, Session)| {
                assistant.history_panel(ui, session, deck)
            },
            (Assistant::default(), Master::default(), session),
        );
        h.run();
        h.get_by_label("Review history · 1").click();
        h.run();
        assert!(h.query_by_label("Export text").is_none());
        h.get_by_label(&title).click();
        h.run();
        for action in ["Copy text", "Export text"] {
            assert!(h.get_by_label(action).rect().right() <= 292.);
        }
        h.state_mut().1.blind = true;
        h.run();
        assert!(h.query_by_label("Export text").is_none());
    }
}
