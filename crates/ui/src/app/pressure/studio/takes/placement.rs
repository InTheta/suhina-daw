// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Browser and the editor bridge use the same project meter and transport.
use super::*;
use suhina_engine::model::Meter;

const MAX: f64 = 10_000_000.;

fn playhead(s: &Session) -> Option<f64> {
    let m = s.player()?.monitor();
    let beat = if m.running() { m.beat() } else { m.start_beat() };
    (0.0..=MAX).contains(&beat).then_some(beat)
}

fn offset(meter: &Meter, bar: u32, pulse: f64) -> Option<f64> {
    let start = meter.bar_start(bar.checked_sub(1)?);
    let ts = meter.position(start).time_signature;
    if !ts.is_valid() || !(1.0..1. + f64::from(ts.numerator)).contains(&pulse) {
        return None;
    }
    let beat = start + (pulse - 1.) * 4. / f64::from(ts.denominator);
    (beat <= MAX && meter.position(beat).bar.checked_add(1) == Some(bar)).then_some(beat)
}

fn coordinates(meter: &Meter, start: f64) -> (u32, f64) {
    let pos = meter.position(start);
    (pos.bar.saturating_add(1), 1. + (start - pos.bar_start) * f64::from(pos.time_signature.denominator) / 4.)
}

fn resolve(meter: &Meter, head: Option<f64>, p: &Value) -> Result<f64, &'static str> {
    let bad = "Use start in quarter notes, playhead true, or a valid one-based bar and beat";
    let fields = p.as_object().ok_or(bad)?;
    if fields.keys().any(|key| !matches!(key.as_str(), "start" | "bar" | "beat" | "playhead" | "review")) {
        return Err(bad);
    }
    match (p.get("start"), p.get("bar"), p.get("beat"), p.get("playhead")) {
        (None, None, None, None) => Ok(0.),
        (Some(n), None, None, None) => n.as_f64().filter(|b| (0.0..=MAX).contains(b)).ok_or(bad),
        (None, None, None, Some(Value::Bool(true))) => head.ok_or("Playhead unavailable"),
        (None, Some(b), Some(n), None) => {
            let bar = b.as_u64().and_then(|v| u32::try_from(v).ok()).ok_or(bad)?;
            offset(meter, bar, n.as_f64().ok_or(bad)?).ok_or(bad)
        }
        _ => Err(bad),
    }
}

impl Studio {
    pub(in crate::app) fn matches_selection(&self, items: &[BrowserItem]) -> bool {
        if items.is_empty() || items.len() > MAX_STEMS || self.browser_pending() || self.take_import.is_some() {
            return false;
        }
        let Some(rows) = self.takes.get(&self.active) else { return false };
        check_selection(rows, self.active.full_mix) == Ok(items.len())
            && rows
                .iter()
                .filter(|r| r.selected)
                .all(|r| r.item.as_ref().is_some_and(|item| items.iter().any(|other| other.key == item.key)))
    }

    pub(in crate::app) fn place_selection(&mut self, ui: &mut Ui, s: &Session, ready: bool) -> bool {
        let Some(rows) = self.takes.get(&self.active) else { return false };
        let meter = s.project().transport.meter();
        let tempo = s.project().transport.tempo_map(1.);
        let head = playhead(s);
        ui.horizontal_wrapped(|ui| {
            let label = ui.small("Start");
            widgets::number_input(ui, None, egui::DragValue::new(&mut self.insert_beat).speed(0.25).range(0.0..=MAX))
                .labelled_by(label.id)
                .on_hover_text("Quarter notes from the start, counting from zero");
            if button_if(ui, "Playhead", head.is_some()).on_hover_text("Copy the current transport position").clicked()
                && let Some(beat) = head
            {
                self.insert_beat = beat;
            }
            if button_if(ui, "Reset", self.insert_beat != 0.).clicked() {
                self.insert_beat = 0.;
            }
        });
        ui.horizontal_wrapped(|ui| {
            let (mut bar, mut pulse) = coordinates(&meter, self.insert_beat);
            let label = ui.small("Bar");
            let max_bar = coordinates(&meter, MAX).0;
            let changed = widgets::number_input(ui, None, egui::DragValue::new(&mut bar).range(1..=max_bar))
                .labelled_by(label.id)
                .changed();
            let ts = meter.position(meter.bar_start(bar.saturating_sub(1))).time_signature;
            let label = ui.small("Beat");
            let max_pulse = f64::from(ts.numerator.max(1)) + 0.99999;
            if changed && pulse >= max_pulse {
                pulse = 1.;
            }
            let edited =
                widgets::number_input(ui, None, egui::DragValue::new(&mut pulse).speed(0.125).range(1.0..=max_pulse))
                    .labelled_by(label.id)
                    .on_hover_text("Count the notes in the time signature from one")
                    .changed();
            if changed || edited {
                self.insert_beat = offset(&meter, bar, pulse).unwrap_or(MAX);
            }
            ui.small(format!("{}/{}", ts.numerator, ts.denominator));
        });
        let lanes = rows
            .iter()
            .filter(|r| r.selected)
            .enumerate()
            .map(|(i, r)| format!("{}  {}  {:.2} s", i + 1, r.name, r.seconds))
            .collect::<Vec<_>>();
        let mut add = false;
        ui.horizontal_wrapped(|ui| {
            add = button_if(ui, "Add to arrangement", ready).clicked();
            ui.small(format!("{:.3} s", tempo.time_at(self.insert_beat)));
        });
        let names = rows.iter().filter(|r| r.selected).map(|r| r.name.as_str()).collect::<Vec<_>>().join(", ");
        ui.add(
            egui::Label::new(
                egui::RichText::new(format!(
                    "{} · Warp off · {names}",
                    if lanes.len() == 1 { "1 new track".to_owned() } else { format!("{} new tracks", lanes.len()) }
                ))
                .small(),
            )
            .truncate(),
        )
        .on_hover_text(lanes.join("\n"));
        add
    }

    pub(in crate::app) fn placement(&self, s: &Session, p: &Value) -> Result<(f64, Value), String> {
        let meter = s.project().transport.meter();
        let tempo = s.project().transport.tempo_map(1.);
        let start = resolve(&meter, playhead(s), p)?;
        let seconds = tempo.time_at(start);
        let (bar, beat) = coordinates(&meter, start);
        let ts = meter.position(start).time_signature;
        let lanes = self
            .takes
            .get(&self.active)
            .into_iter()
            .flatten()
            .filter(|r| r.selected)
            .take(MAX_STEMS)
            .enumerate()
            .map(|(i, r)| {
                json!({"lane":i+1,"name":super::remote::display(&r.name),"duration_seconds":r.seconds,
                "estimated":r.metadata["duration_estimated"] == true})
            })
            .collect::<Vec<_>>();
        Ok((
            start,
            json!({"start":start,"bar":bar,"beat":beat,"seconds":seconds,"meter":[ts.numerator,ts.denominator],
            "bpm":tempo.bpm_at(start),"new_tracks":lanes,"warp":"off"}),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use suhina_engine::model::{TempoPoint, TimeSignature, TimeSignatureChange};

    #[test]
    fn browser_preview_matches_only_the_selected_files_and_resets_position() {
        use super::super::tests::{audio, staged};
        use egui_kittest::{Harness, kittest::Queryable};
        let mut short = audio("A", "kick.wav", false);
        short["duration_seconds"] = json!(0.7);
        let mut studio = staged(vec![short, audio("A", "bass.wav", false)]);
        studio.insert_beat = 5.;
        let rows = studio.takes.get_mut(&studio.active).unwrap();
        toggle(rows, 0, false);
        toggle(rows, 1, false);
        let (items, _) = import(rows, false).unwrap();
        assert!(studio.matches_selection(&items));
        assert!(!studio.matches_selection(&items[..1]));
        let session = Session::new(suhina_session::blank_project());
        let (_, plan) = studio.placement(&session, &json!({"start":5.})).unwrap();
        assert_eq!(plan["new_tracks"][0]["duration_seconds"], 0.7);
        assert_eq!(plan["new_tracks"][1]["name"], "bass.wav");
        let mut harness = Harness::builder().allow_missing_glyphs().with_size(egui::vec2(250., 180.)).build_ui_state(
            |ui, state: &mut (Studio, Session)| {
                state.0.place_selection(ui, &state.1, true);
            },
            (studio, session),
        );
        harness.run();
        assert!(harness.get_by_label("Add to arrangement").rect().right() <= 250.);
        harness.get_by_label("Reset").click();
        harness.run();
        assert_eq!(harness.state().0.insert_beat, 0.);
    }

    #[test]
    fn placement_counts_meter_pulses_and_tempo_changes() {
        let mut project = suhina_session::blank_project();
        project.transport.tempo_bpm = 120.;
        project.transport.time_signature = TimeSignature { numerator: 4, denominator: 4 };
        project
            .transport
            .time_signature_changes
            .push(TimeSignatureChange { bar: 1, time_signature: TimeSignature { numerator: 6, denominator: 8 } });
        project.transport.tempo_changes.push(TempoPoint { beat: 4., bpm: 60., ramp: false });
        let s = Session::new(project);
        let studio = Studio::default();
        let (start, plan) = studio.placement(&s, &json!({"bar":2,"beat":3.5})).unwrap();
        assert_eq!(start, 5.25);
        assert_eq!(plan["seconds"], 3.25);
        assert_eq!(plan["beat"], 3.5);
        assert_eq!(studio.placement(&s, &json!({"start":5.25})).unwrap().1, plan);
        assert_eq!(studio.placement(&s, &json!({})).unwrap().0, 0.);
        let meter = s.project().transport.meter();
        assert_eq!(resolve(&meter, Some(3.75), &json!({"playhead":true})), Ok(3.75));
        for bad in [
            json!({"bar":2,"beat":7}),
            json!({"bar":0,"beat":1}),
            json!({"start":-1}),
            json!({"start":2,"playhead":true}),
            json!({"bar":1}),
            json!({"playhead":true}),
        ] {
            assert!(resolve(&meter, None, &bad).is_err());
        }
    }
}
