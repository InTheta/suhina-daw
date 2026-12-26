// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later
//! Share only numeric review data, fixed headings and native registry labels.
use super::*;

fn heading(outcome: &str) -> Option<&'static str> {
    Some(match outcome {
        "preview" => "Preview only",
        "accepted" => "Accepted",
        "discarded" => "Discarded",
        "stale" => "Stale",
        "undone" => "Undone",
        "redone" => "Redone",
        _ => return None,
    })
}

/// Update an existing report without remeasuring the current project.
pub(super) fn with_outcome(text: &str, outcome: &str) -> String {
    if let Some((_, body)) = text.split_once('\n')
        && let Some(label) = heading(outcome)
    {
        return format!("Pressure Studio · {label}\n{body}");
    }
    text.to_owned()
}

fn measurements(pair: &Value, lines: &mut Vec<String>, preview: bool) -> Option<()> {
    if !pair["pair"].as_bool()? {
        if preview {
            return None;
        }
        lines.push("No rendered comparison".into());
        return Some(());
    }
    lines.push(if pair["matched"].as_bool()? { "Level matched" } else { "Raw levels" }.into());
    for (i, side) in ["A · Current", "B · Proposed"].iter().enumerate() {
        let src = &pair["sources"][i];
        let loudness = src["integrated_lufs"].as_f64();
        let peak = src["true_peak_dbtp"].as_f64();
        if preview && (loudness.is_none() || peak.is_none()) {
            return None;
        }
        let loudness = loudness.map_or_else(|| "LUFS unavailable".into(), |v| format!("{v:.2} LUFS"));
        let peak = peak.map_or_else(|| "Peak unavailable".into(), |v| format!("{v:.2} dBTP"));
        let range = src["lra_lu"].as_f64().map_or(String::new(), |v| format!(" · {v:.1} LU range"));
        lines.push(format!("{side}   {loudness} · {peak}{range}"));
        let gain = pair["gain_db"][i].as_f64()?;
        let trim = pair["trim_db"][i].as_f64().map_or(String::new(), |v| format!(" · includes trim {v:+.2} dB"));
        lines.push(format!("Monitor gain {gain:+.2} dB{trim}"));
    }
    let delay = pair["b_delay_frames"].as_i64()?;
    let rate = pair["sample_rate"].as_u64().filter(|&rate| rate > 0)?;
    lines.push(format!("Measured alignment · B delay {delay:+} frames · {rate} Hz"));
    Some(())
}

fn latency_line(v: &Value) -> Option<String> {
    let pre = v["pre_main_frames"].as_u64()?;
    let main = v["main_frames"].as_u64()?;
    let total = v["total_frames"].as_u64()?;
    let timing = v["sample_rate"]
        .as_u64()
        .filter(|&rate| rate > 0)
        .map_or(String::new(), |rate| format!(" ({:.2} ms at {rate} Hz)", 1000. * total as f64 / rate as f64));
    Some(format!("Live DSP latency at staging · {pre} pre-Main + {main} Main · {total} frames total{timing}"))
}

// Suppress floating point subtraction noise without rounding small changes to zero.
fn number(v: f64) -> String {
    if v != 0. && v.abs() < 0.000001 {
        return format!("{v:.6e}");
    }
    format!("{v:.8}").trim_end_matches('0').trim_end_matches('.').to_owned()
}

fn changes(plan: &Value, lines: &mut Vec<String>) -> Option<()> {
    for (i, change) in plan["changes"].as_array()?.iter().enumerate() {
        let params = change["params"].as_array()?;
        let native = match change["id"].as_str() {
            Some(id @ ("eq" | "utility" | "multiband" | "limiter"))
                if !params.iter().any(|p| p["unit"] == "normalized") =>
            {
                suhina_device_registry::info(id)
            }
            _ => None,
        };
        let action = if change["added"] == true { "Add" } else { "Adjust" };
        let label = native.map_or("Processor", |d| d.name.as_ref());
        let position = change["device"]
            .as_u64()
            .and_then(|n| n.checked_add(1))
            .map_or_else(|| format!("Change {}", i + 1), |n| format!("Main slot {n}"));
        lines.push(format!("{position} · {action} {label}"));
        for (index, param) in params.iter().enumerate() {
            let spec = native.and_then(|d| d.params.iter().find(|p| Some(p.id.as_ref()) == param["id"].as_str()));
            let (key, unit) = match spec {
                Some(p) => {
                    let name =
                        if p.group.is_empty() { p.name.to_string() } else { format!("{} · {}", p.group, p.name) };
                    (name, suhina_device_sdk::builtin::unit(p.unit))
                }
                None => (
                    format!("Control {}", param["position"].as_u64().unwrap_or(index as u64 + 1)),
                    if param["unit"] == "normalized" { "normalized" } else { "" },
                ),
            };
            let scale = if unit == "%" { 100. } else { 1. };
            let before = param["before"].as_f64()? * scale;
            let after = param["after"].as_f64()? * scale;
            let delta = after - before;
            if !delta.is_finite() {
                return None;
            }
            let sign = if delta.is_sign_negative() { "-" } else { "+" };
            let suffix = if unit.is_empty() { String::new() } else { format!(" {unit}") };
            let delta_unit = if unit == "%" { " percentage points" } else { &suffix };
            lines.push(format!(
                "{key}   {} → {}{suffix} (Δ {sign}{}{delta_unit})",
                number(before),
                number(after),
                number(delta.abs())
            ));
        }
    }
    Some(())
}

pub(super) fn report(pair: &Value, plan: &Value, outcome: &str) -> Option<String> {
    if pair["blind"] != false {
        return None;
    }
    let mut lines = vec![format!("Pressure Studio · {}", heading(outcome)?)];
    if measurements(pair, &mut lines, outcome == "preview").is_none() {
        if outcome == "preview" {
            return None;
        }
        lines.truncate(1);
        lines.push("Comparison measurements unavailable".into());
    }
    lines.push(latency_line(&pair["latency"]).unwrap_or_else(|| "Live DSP latency at staging unavailable".into()));
    changes(plan, &mut lines)?;
    Some(lines.join("\n"))
}

fn summary(pair: &Value, plan: &Value) -> Option<String> {
    report(pair, plan, "preview")
}

impl Assistant {
    pub(super) fn review_summary(&self, deck: &Master) -> Option<String> {
        if self.phase != "ready" || self.previous.is_none() || deck.blind {
            return None;
        }
        let mut pair = deck.state();
        pair["latency"] = self.latency.clone();
        summary(&pair, &self.plan.as_ref()?.details())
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
mod tests;
