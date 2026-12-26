// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Read only what the open panel displays. Nothing survives a frame or a project switch.
use super::*;
use std::collections::HashMap;
use suhina_device_api::ParamKind;
use suhina_engine::model::{ChannelRole, DeviceKind, Project, names::shown_with_number};

pub(super) struct TrackRow {
    pub id: TrackId,
    pub name: String,
    pub db: f64,
    pub clips: usize,
    pub mute: bool,
    pub solo: bool,
}

pub(super) fn tracks(project: &Project) -> impl Iterator<Item = TrackRow> + '_ {
    let channels: HashMap<_, _> = project.channels.iter().map(|c| (c.id, c)).collect();
    let mut counts = HashMap::<TrackId, usize>::new();
    for lane in &project.arrangement.lanes {
        if let Some(track) = lane.track {
            *counts.entry(track).or_default() += lane.clips.len();
        }
    }
    // Match shown_track_name in one pass instead of recounting every preceding track.
    let mut number = 0;
    project.tracks.iter().map(move |track| {
        let channel = track.channel.and_then(|id| channels.get(&id));
        let name = if channel.is_some_and(|c| matches!(c.role, ChannelRole::Effect | ChannelRole::Master)) {
            track.name.clone()
        } else {
            number += 1;
            shown_with_number(&track.name, number)
        };
        let db = channel
            .filter(|c| c.volume.is_finite() && c.volume > 0.)
            .map_or(-150., |c| (20. * c.volume.log10() * 100.).round() / 100.);
        TrackRow {
            id: track.id,
            name,
            db,
            clips: counts.get(&track.id).copied().unwrap_or_default(),
            mute: channel.is_some_and(|c| c.mute),
            solo: channel.is_some_and(|c| c.solo),
        }
    })
}

struct Parameter<'a> {
    pub id: &'a str,
    pub name: &'a str,
    pub unit: &'a str,
    pub value: f64,
    pub normalized: f64,
    pub step: f64,
}

enum Parameters<'a> {
    Native(&'a suhina_engine::model::Device, &'static [suhina_device_api::ParamInfo]),
    Graph(Value),
}

impl<'a> Parameters<'a> {
    fn native(device: &'a suhina_engine::model::Device) -> Option<Self> {
        // Hosted editors have numeric IDs without normalized values, which this panel
        // cannot adjust. Avoid polling the host just to discard those entries.
        let DeviceKind::Builtin(id) = &device.kind else { return None };
        Some(Self::Native(device, &suhina_device_registry::info(id)?.params))
    }

    fn len(&self) -> usize {
        match self {
            Self::Native(_, specs) => specs.len(),
            Self::Graph(entry) => entry["params"].as_array().map_or(0, Vec::len),
        }
    }

    fn get(&self, row: usize) -> Option<Parameter<'_>> {
        match self {
            Self::Native(device, specs) => {
                let p = specs.get(row)?;
                // Match device.read even for duplicated IDs and nonlinear scales.
                let value = device.params.iter().rev().find(|v| v.id == p.id).map_or(p.default, |v| p.clamp(v.value));
                Some(Parameter {
                    id: &p.id,
                    name: &p.name,
                    unit: suhina_device_sdk::builtin::unit(p.unit),
                    value,
                    normalized: p.to_normalized(value),
                    step: match p.kind {
                        ParamKind::Toggle => 1.,
                        ParamKind::Integer | ParamKind::Choice(_) => 1. / (p.max - p.min).max(1.),
                        ParamKind::Continuous(_) => 0.01,
                    },
                })
            }
            Self::Graph(entry) => {
                let p = entry["params"].get(row)?;
                let id = p["id"].as_str()?;
                Some(Parameter {
                    id,
                    name: p["name"].as_str().unwrap_or(id),
                    unit: p["unit"].as_str().unwrap_or(""),
                    value: p["value"].as_f64().unwrap_or_default(),
                    normalized: p["normalized"].as_f64()?,
                    step: 0.01,
                })
            }
        }
    }
}

/// Display the actual EQ slots, including bypassed bands. Horizontal position uses
/// the device's logarithmic frequency mapping. This is a node editor, not a spectrum.
fn eq_nodes(ui: &mut Ui, params: &Parameters<'_>, index: usize, studio: &mut studio::Studio) {
    use crate::kit::{controls::button_named, widgets::number_input};
    use suhina_device_eq::{BANDS, has_gain, param as eq};
    let Parameters::Native(_, specs) = params else { return };
    let key = ui.scope_id().with("selected-band");
    let mut selected = ui.ctx().data(|d| d.get_temp::<usize>(key)).unwrap_or(0);
    let bands: Vec<_> =
        (0..BANDS).filter(|&b| params.get(eq::band(b, eq::IN_USE)).is_some_and(|p| p.value >= 0.5)).collect();
    let Some(&first) = bands.first() else { return };
    if !bands.contains(&selected) {
        selected = first;
    }
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 100.), egui::Sense::hover());
    let plot = rect.shrink(11.);
    if !plot.is_positive() {
        return;
    }
    let painter = ui.painter_at(rect);
    let grid = ui.visuals().widgets.noninteractive.bg_stroke;
    painter.rect_filled(rect, 4., ui.visuals().faint_bg_color);
    painter.hline(plot.x_range(), plot.center().y, grid);
    if let Some(freq) = specs.get(eq::band(first, eq::FREQUENCY)) {
        for hz in [100., 1000., 10000.] {
            let x = egui::lerp(plot.x_range(), freq.to_normalized(hz) as f32);
            painter.vline(x, plot.y_range(), grid);
        }
    }
    let can_gain = |b| params.get(eq::band(b, eq::TYPE)).is_some_and(|p| has_gain(p.value as usize));
    for &b in &bands {
        let Some(f) = params.get(eq::band(b, eq::FREQUENCY)) else { continue };
        let Some(g) = params.get(eq::band(b, eq::GAIN)) else { continue };
        let on = params.get(eq::band(b, eq::ON)).is_some_and(|p| p.value >= 0.5);
        let x = egui::lerp(plot.x_range(), f.normalized as f32);
        let y = if can_gain(b) { egui::lerp(plot.y_range(), 1. - g.normalized as f32) } else { plot.center().y };
        let pt = egui::pos2(x, y);
        let hit = ui.interact(
            egui::Rect::from_center_size(pt, egui::vec2(20., 20.)),
            key.with(b),
            egui::Sense::click_and_drag(),
        );
        let number = b + 1;
        if hit.clicked() || hit.dragged() {
            selected = b;
        }
        let fill = if on { ui.visuals().selection.bg_fill } else { ui.visuals().widgets.inactive.bg_fill };
        let ink = ui.visuals().strong_text_color();
        painter.circle_filled(pt, 9., fill);
        if selected == b || hit.hovered() {
            painter.circle_stroke(pt, 10., egui::Stroke::new(1.5, ink));
        }
        painter.text(
            pt,
            egui::Align2::CENTER_CENTER,
            number.to_string(),
            crate::kit::theme::ui_font(crate::kit::theme::TEXT_SMALL),
            ink,
        );
        if hit.dragged()
            && let Some(pointer) = hit.interact_pointer_pos()
        {
            let x = ((pointer.x - plot.left()) / plot.width()).clamp(0., 1.);
            let y = ((plot.bottom() - pointer.y) / plot.height()).clamp(0., 1.);
            let gesture = key.with("gesture");
            if hit.drag_started() {
                let stamp = ui.ctx().cumulative_pass_nr();
                ui.ctx().data_mut(|d| d.insert_temp(gesture, stamp));
            }
            let stamp = ui.ctx().data(|d| d.get_temp::<u64>(gesture)).unwrap_or_default();
            if let Some(edit) = eq_edit(specs, b, index, f64::from(x), can_gain(b).then_some(f64::from(y)), stamp) {
                studio.insert = Some(("device.setParams", edit));
            }
        }
        hit.on_hover_text(format!("Band {number} · {:.1} Hz · {}", f.value, if on { "On" } else { "Off" }));
    }
    ui.horizontal_wrapped(|ui| {
        let pos = bands.iter().position(|&b| b == selected).unwrap_or(0);
        if button_named(ui, "<", "Previous EQ band").clicked() {
            selected = bands.get(pos.checked_sub(1).unwrap_or(bands.len() - 1)).copied().unwrap_or(first);
        }
        ui.small(format!("Band {}", selected + 1));
        if button_named(ui, ">", "Next EQ band").clicked() {
            selected = bands.get(pos + 1).copied().unwrap_or(first);
        }
        if let Some(on) = params.get(eq::band(selected, eq::ON))
            && check_box(ui, "On", on.value >= 0.5).clicked()
        {
            studio.insert = Some((
                "device.setParam",
                json!({"track":"main","device":index,"param":on.id,"normalized":if on.value>=0.5 {0.} else {1.}}),
            ));
        }
    });
    ui.ctx().data_mut(|d| d.insert_temp(key, selected));
    ui.push_id(selected, |ui| {
        ui.horizontal_wrapped(|ui| {
            for (field, label, speed) in [(eq::FREQUENCY, "Hz", 1.), (eq::GAIN, "dB", 0.1), (eq::Q, "Q", 0.01)] {
                if field == eq::GAIN && !can_gain(selected) {
                    continue;
                }
                let row = eq::band(selected, field);
                let (Some(p), Some(spec)) = (params.get(row), specs.get(row)) else { continue };
                let mut value = p.value;
                let name = ui.small(label);
                let edit =
                    number_input(ui, None, egui::DragValue::new(&mut value).speed(speed).range(spec.min..=spec.max))
                        .labelled_by(name.id)
                        .on_hover_text(p.name);
                if edit.changed() && value.is_finite() {
                    let mut args =
                        json!({"track":"main","device":index,"param":p.id,"normalized":spec.to_normalized(value)});
                    if edit.dragged() {
                        args["gesture"] = json!(format!("eq-field-{index}-{}", p.id));
                    }
                    studio.insert = Some(("device.setParam", args));
                }
            }
        })
    });
}

fn eq_edit(
    specs: &[suhina_device_api::ParamInfo],
    b: usize,
    index: usize,
    x: f64,
    y: Option<f64>,
    stamp: u64,
) -> Option<Value> {
    use suhina_device_eq::param as eq;
    let f = specs.get(eq::band(b, eq::FREQUENCY))?;
    let mut ids = vec![&f.id];
    let mut values = vec![f.from_normalized(x)];
    if let Some(y) = y {
        let gain = specs.get(eq::band(b, eq::GAIN))?;
        ids.push(&gain.id);
        values.push(gain.from_normalized(y));
    }
    Some(
        json!({"track":"main","device":index,"ids":ids,"values":values,"gesture":format!("eq-node-{index}-{b}-{stamp}")}),
    )
}

pub(super) fn show_parameters(ui: &mut Ui, s: &mut Session, index: usize, studio: &mut studio::Studio) -> usize {
    use crate::kit::controls::{HEIGHT, button_named};
    let Some(device) = s.project().main_channel().and_then(|main| main.devices.get(index)) else {
        ui.small("Select a Main device.");
        return 0;
    };
    ui.strong(&device.name);
    let identity = (s.studio_identity(), device.id, index);
    let rows = if matches!(device.kind, DeviceKind::Sd) {
        // Embedded graphs use the session's graph-specific normalization.
        s.execute("device.read", &json!({"track":"main","device":index})).ok().map(Parameters::Graph)
    } else {
        Parameters::native(device)
    };
    let Some(params) = rows.filter(|p| p.len() > 0) else {
        ui.label("Use the device editor in Arrangement for hosted controls.");
        return 0;
    };
    if let Parameters::Native(d, _) = &params
        && matches!(&d.kind,DeviceKind::Builtin(id) if id == "eq")
        && ui.available_height() >= 215.
    {
        ui.push_id(identity, |ui| eq_nodes(ui, &params, index, studio));
    }
    let height = ui.text_style_height(&egui::TextStyle::Body)
        + ui.spacing().item_spacing.y
        + HEIGHT.max(ui.spacing().interact_size.y);
    egui::ScrollArea::vertical().id_salt(("parameters", identity)).show_rows(ui, height, params.len(), |ui, range| {
        let count = range.len();
        for row in range {
            let Some(p) = params.get(row) else { continue };
            let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), height), egui::Sense::hover());
            let mut row_ui = ui.new_child(egui::UiBuilder::new().id_salt((identity, p.id)).max_rect(rect));
            row_ui.shrink_clip_rect(rect);
            let label = format!("{}   {:.3} {}", p.name, p.value, p.unit);
            row_ui.add(egui::Label::new(label.as_str()).truncate()).on_hover_text(label);
            row_ui.horizontal(|ui| {
                for (label, action, delta) in [("−", "Decrease", -p.step), ("+", "Increase", p.step)] {
                    if button_named(ui, label, &format!("{action} {}", p.name)).clicked() {
                        studio.insert = Some((
                            "device.setParam",
                            json!({"track":"main","device":index,"param":p.id,"normalized":(p.normalized+delta).clamp(0.,1.)}),
                        ));
                    }
                }
                meter(ui, p.normalized as f32);
            });
        }
        count
    }).inner
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::Harness;

    #[test]
    fn agent_rows_match_the_track_command_for_each_project() {
        let mut blank = suhina_session::blank_project();
        blank.channels[0].volume = 0.;
        blank.channels[0].mute = true;
        blank.channels[1].volume = 0.4321;
        blank.channels[1].solo = true;
        for project in [blank, suhina_session::demo_project()] {
            let mut s = Session::new(project);
            let response = s.execute("project.tracks", &json!({})).unwrap();
            let expected = response.as_array().unwrap();
            assert_eq!(tracks(s.project()).count(), expected.len());
            for (row, entry) in tracks(s.project()).zip(expected) {
                assert_eq!(entry["id"], row.id.0);
                assert_eq!(entry["name"], row.name);
                assert_eq!(entry["volume_db"].as_f64().unwrap_or(-150.), row.db);
                assert_eq!(entry["arrangement_clips"], row.clips);
                assert_eq!(entry["mute"] == true, row.mute);
                assert_eq!(entry["solo"] == true, row.solo);
            }
        }
    }

    fn eq() -> Session {
        let mut s = Session::new(suhina_session::blank_project());
        s.execute("device.add", &json!({"track":"main","id":"eq"})).unwrap();
        s
    }

    #[test]
    fn main_rows_follow_edits_undo_and_project_switches() {
        let mut first = eq();
        let mut second = eq();
        first
            .execute("device.setParam", &json!({"track":"main","device":0,"param":"a2Gain","normalized":0.25}))
            .unwrap();
        fn gain(s: &mut Session) -> f64 {
            let response = s.execute("device.read", &json!({"track":"main","device":0})).unwrap();
            let expected = response["params"].as_array().unwrap();
            let rows = Parameters::native(&s.project().main_channel().unwrap().devices[0]).unwrap();
            assert!(matches!(&rows, Parameters::Native(..)));
            assert_eq!(rows.len(), expected.len());
            let mut gain = None;
            for (i, entry) in expected.iter().enumerate() {
                let row = rows.get(i).unwrap();
                assert_eq!(entry["id"], row.id);
                assert_eq!(entry["name"], row.name);
                assert_eq!(entry["unit"], row.unit);
                assert_eq!(entry["value"], row.value);
                assert_eq!(entry["normalized"], row.normalized);
                if row.id == "a2Gain" {
                    gain = Some(row.value);
                }
            }
            gain.unwrap()
        }
        let changed = gain(&mut first);
        let original = gain(&mut second);
        assert_ne!(changed, original);
        assert_eq!(gain(&mut first), changed);
        first.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(gain(&mut first), original);
    }

    #[test]
    fn eq_node_drags_use_device_scaling_and_undo_together() {
        use suhina_device_eq::param as eq;
        let mut s = eq();
        let specs = &suhina_device_eq::INFO.params;
        let before = s.execute("device.read", &json!({"track":"main","device":0})).unwrap();
        for (x, y) in [(0.3, 0.45), (0.8, 0.75)] {
            let cmd = eq_edit(specs, 1, 0, x, Some(y), 45).unwrap();
            s.execute("device.setParams", &cmd).unwrap();
        }
        let changed = s.execute("device.read", &json!({"track":"main","device":0})).unwrap();
        for (field, value) in [(eq::FREQUENCY, 0.8), (eq::GAIN, 0.75)] {
            let actual = changed["params"][eq::band(1, field)]["normalized"].as_f64().unwrap();
            assert!((actual - value).abs() < 1e-6);
        }
        assert_eq!(eq_edit(specs, 7, 0, 0.5, None, 97).unwrap()["ids"], json!(["a8Frequency"]));
        s.execute("edit.undo", &json!({})).unwrap();
        let after = s.execute("device.read", &json!({"track":"main","device":0})).unwrap();
        assert_eq!(after["params"], before["params"]);
    }

    #[test]
    fn eq_widget_work_is_bounded_by_the_viewport() {
        let mut session = eq();
        let response = session.execute("device.read", &json!({"track":"main","device":0})).unwrap();
        let total = response["params"].as_array().unwrap().len();
        let mut h = Harness::builder().allow_missing_glyphs().with_size(egui::vec2(400., 320.)).build_ui_state(
            |ui, state: &mut (Session, studio::Studio, usize)| {
                state.2 = show_parameters(ui, &mut state.0, 0, &mut state.1);
            },
            (session, studio::Studio::default(), 0),
        );
        h.run();
        let drawn = h.state().2;
        eprintln!("400x320 EQ parameter rows per frame: {total} before, {drawn} after");
        assert!((1..=16).contains(&drawn) && drawn < total);
    }
}
