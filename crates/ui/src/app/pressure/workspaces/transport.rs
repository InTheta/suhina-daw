// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Transport and Main output shared by the full Studio workspaces.
use super::{Session, Ui, Workspace, json};
use crate::kit::{
    element, meter,
    widgets::{self, Action},
};
use egui::{Id, Rect, Shape, Stroke, vec2};

const BUTTON: egui::Vec2 = egui::Vec2::new(30., 26.);

fn icon(ui: &mut Ui, kind: &'static str, label: &str, tip: &str) -> bool {
    let (id, rect) = ui.allocate_space(BUTTON);
    let response = widgets::button_area(ui, rect, id, label).on_hover_text(tip);
    let running = kind == "pause";
    let style = element::BUTTON
        .id(if running { "play" } else { kind })
        .attribute("kind", if running { "play" } else { kind })
        .response(&response)
        .attr(element::Playing, running)
        .attr(element::Checked, running)
        .enter();
    let painter = ui.painter();
    let ink = widgets::hover_face(ui, painter, rect, &style, &response, running, 3.);
    let at = |x, y| rect.center() + vec2(x, y);
    match kind {
        "play" => {
            painter.add(Shape::convex_polygon(vec![at(-4., -6.), at(6., 0.), at(-4., 6.)], ink, Stroke::NONE));
        }
        "pause" => {
            for x in [-3., 3.] {
                painter.rect_filled(Rect::from_center_size(at(x, 0.), vec2(3., 11.)), 0.5, ink);
            }
        }
        "stop" => {
            painter.rect_filled(Rect::from_center_size(rect.center(), vec2(10., 10.)), 1., ink);
        }
        _ => {
            let stroke = Stroke::new(1.6, ink);
            painter.add(Shape::line(vec![at(-2., -6.), at(-6., -2.), at(-2., 2.)], stroke));
            painter.add(Shape::line(
                vec![at(-6., -2.), at(2., -2.), at(4., -1.), at(5., 1.), at(5., 3.), at(3., 5.), at(-2., 5.)],
                stroke,
            ));
        }
    }
    response.clicked()
}

fn main_peak(ui: &mut Ui, session: &Session, actions: &mut Vec<Action>) {
    let level = session.player().map(|player| player.meter_monitor().main()).unwrap_or_default();
    let db = 20. * f64::from(level.peak[0].max(level.peak[1])).log10();
    let value = if db.is_finite() { format!("{db:.1}") } else { "−∞".into() };
    ui.label(format!("Main peak  {value} dBFS"));
    let width = ui.available_width().min(360.);
    if width >= 32. {
        let (rect, _) = ui.allocate_exact_size(vec2(width, meter::WIDTH), egui::Sense::hover());
        meter::show(ui, ui.painter(), rect, "Main", meter::Source::Main, &level, actions);
    }
}

pub(super) fn strip(ui: &mut Ui, s: &mut Session, workspace: &mut Workspace) -> bool {
    let mut actions = Vec::new();
    let stacked = ui.available_width() < 390.;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 5.;
        if s.player().is_some_and(|player| player.monitor().running()) {
            if icon(ui, "pause", "Pause", "Pause here and end any recording") {
                actions.push(Action::new("transport.stop", json!({"return": "here"})));
            }
        } else if icon(ui, "play", "Play", "Play from the start marker") {
            actions.push(Action::new("transport.play", json!({})));
        }
        if icon(ui, "stop", "Stop", "Stop and return to the start marker") {
            actions.push(Action::new("transport.stop", json!({})));
        }
        let (_, rect) = ui.allocate_space(BUTTON);
        let recording = s.records_arrangement();
        crate::session::record_controls::record_button(ui, ui.painter(), rect, recording, &mut actions);
        if let Some(response) = ui.ctx().read_response(Id::unique("record")) {
            response.on_hover_text(if recording {
                "Stop recording"
            } else {
                "Record armed tracks into the arrangement"
            });
        }
        if icon(ui, "undo", "Undo", "Undo the last edit") {
            actions.push(Action::new("edit.undo", json!({})));
        }
        if !stacked {
            ui.add_space(10.);
            main_peak(ui, s, &mut actions);
        }
    });
    if stacked {
        ui.horizontal(|ui| main_peak(ui, s, &mut actions));
    }
    let mut changed = false;
    for action in actions {
        match s.execute(action.id, &action.params) {
            Ok(_) => {
                workspace.notice.clear();
                changed = true;
            }
            Err(error) => workspace.notice = error.to_string(),
        }
    }
    if !workspace.notice.is_empty() {
        ui.label(&workspace.notice);
    }
    ui.separator();
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::{Harness, kittest::Queryable};

    #[test]
    fn transport_targets_and_peak_do_not_overlap() {
        for width in [310., 777., 1600.] {
            let mut h = Harness::builder().allow_missing_glyphs().with_size(vec2(width, 160.)).build_ui_state(
                |ui, (session, workspace): &mut (Session, Workspace)| {
                    strip(ui, session, workspace);
                },
                (Session::new(suhina_session::blank_project()), Workspace::default()),
            );
            h.run();
            let targets = ["Play", "Stop", "Record into the arrangement", "Undo", "Main level: silent"]
                .map(|name| h.get_by_label(name).rect());
            for (index, rect) in targets.iter().enumerate() {
                assert!(rect.is_positive() && rect.left() >= 0. && rect.right() <= width, "{width}: {targets:?}");
                assert!(targets.iter().take(index).all(|other| !rect.intersects(*other)), "{width}: {targets:?}");
            }
        }
    }
}
