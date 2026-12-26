// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later
//! Build a shareable preview from numeric measurements and known device identifiers only.
use super::*;

fn summary(pair: &Value, plan: &Value) -> Option<String> {
    if pair["blind"] != false || pair["pair"] != true {
        return None;
    }
    let mode = if pair["matched"] == true { "Level matched" } else { "Raw levels" };
    let mut lines = vec![format!("Pressure Studio · {mode} · Preview only")];
    for (i, side) in ["A · Current", "B · Proposed"].iter().enumerate() {
        let src = &pair["sources"][i];
        let loudness = src["integrated_lufs"].as_f64()?;
        let peak = src["true_peak_dbtp"].as_f64()?;
        let gain = pair["gain_db"][i].as_f64()?;
        let range = src["lra_lu"].as_f64().map_or(String::new(), |v| format!(" · {v:.1} LU range"));
        lines.push(format!("{side}   {loudness:.2} LUFS · {peak:.2} dBTP{range}"));
        lines.push(format!("Monitor gain {gain:+.2} dB"));
    }
    lines.push(format!("B delay {} frames · {} Hz", pair["b_delay_frames"].as_i64()?, pair["sample_rate"].as_u64()?));
    for change in plan["changes"].as_array()? {
        let label = match change["id"].as_str() {
            Some("eq") => "EQ",
            Some("utility") => "Utility",
            Some("multiband") => "Multiband",
            Some("limiter") => "Limiter",
            _ => "Processor",
        };
        let action = if change["added"] == true { "Add" } else { "Adjust" };
        lines.push(format!("{action} {label}"));
        for (index, param) in change["params"].as_array()?.iter().enumerate() {
            let key = match param["id"].as_str() {
                Some("a2Gain") if label == "EQ" => "Band 2 gain (dB)".to_owned(),
                Some("a4Gain") if label == "EQ" => "Band 4 gain (dB)".to_owned(),
                Some("bassMonoFrequency") if label == "Utility" => "Bass mono frequency".to_owned(),
                _ => format!("Control {}", index + 1),
            };
            lines.push(format!("{key}   {} → {}", param["before"].as_f64()?, param["after"].as_f64()?));
        }
    }
    Some(lines.join("\n"))
}

impl Assistant {
    pub(super) fn review_summary(&self, deck: &Master) -> Option<String> {
        if self.phase != "ready" || self.previous.is_none() || deck.blind {
            return None;
        }
        summary(&deck.state(), &self.plan.as_ref()?.details())
    }

    pub(super) fn summary_panel(&self, ui: &mut Ui, deck: &Master) {
        ui.collapsing("Share review", |ui| {
            if let Some(text) = self.review_summary(deck) {
                ui.small("Only these measurements and changes will be copied.");
                ui.label(&text);
                if button(ui, "Copy summary").clicked() {
                    ui.ctx().copy_text(text);
                }
            } else {
                ui.small("Waiting for both measurements…");
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn share_only_numeric_results_and_hide_blind_or_incomplete_pairs() {
        let source = json!({"name":"PRIVATE","integrated_lufs":-14.25,"true_peak_dbtp":-1.2,"lra_lu":5.});
        let mut pair = json!({"pair":true,"blind":false,"matched":true,"sources":[source,source],"gain_db":[-0.8,0.],"b_delay_frames":-4,"sample_rate":48000});
        let plan = json!({"changes":[{"id":"PRIVATE","name":"PRIVATE","params":[{"id":"PRIVATE","name":"PRIVATE","before":0.2,"after":0.6}]}],"comment":"PRIVATE"});
        let text = summary(&pair, &plan).unwrap();
        assert!(!text.contains("PRIVATE"));
        for part in ["-14.25 LUFS", "-0.80 dB", "-4 frames", "0.2 → 0.6"] {
            assert!(text.contains(part));
        }
        pair["blind"] = json!(true);
        assert!(summary(&pair, &plan).is_none());
        pair["blind"] = json!(false);
        pair["sources"][0]["integrated_lufs"] = Value::Null;
        assert!(summary(&pair, &plan).is_none());
    }
}
