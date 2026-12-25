// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Transport and Main output shared by the full Studio workspaces.
use super::super::studio::show_focus;
use super::{Session, Ui, Workspace, json};
use crate::kit::{
    element, meter,
    widgets::{self, Action},
};
use egui::{Id, Rect, Shape, Stroke, vec2};

const BUTTON: egui::Vec2 = egui::Vec2::new(30., 26.);

fn icon(ui: &mut Ui, kind: &'static str, label: &str, tip: &str, disabled: Option<&str>) -> bool {
    let running = kind == "pause";
    let id = ui.scope_id().with(("studio-transport", if running { "play" } else { kind }));
    let (_, rect) = ui.allocate_space(BUTTON);
    let cell = widgets::cell(ui, rect, disabled.is_none());
    let ui = &cell;
    let response = widgets::button_area(ui, rect, id, label)
        .on_hover_text(tip)
        .on_disabled_hover_text(disabled.unwrap_or_default());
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
    drop(style);
    show_focus(ui, &response);
    response.clicked()
}

fn main_peak(ui: &mut Ui, session: &Session, preview: Option<f32>, actions: &mut Vec<Action>) {
    let mut level = session.player().map(|player| player.meter_monitor().main()).unwrap_or_default();
    if let Some(peak) = preview.filter(|v| v.is_finite()) {
        let peak = peak.max(0.);
        level.peak = [peak, peak * 0.92];
        level.rms = [peak * 0.55, peak * 0.49];
        level.clipped = peak > 1.;
    }
    let db = 20. * f64::from(level.peak[0].max(level.peak[1])).log10();
    let value = if db.is_finite() { format!("{db:.1}") } else { "−∞".into() };
    ui.label(format!("Main peak  {value} dBFS"));
    let width = ui.available_width().min(360.);
    if width >= 32. {
        let (rect, _) = ui.allocate_exact_size(vec2(width, meter::WIDTH), egui::Sense::hover());
        meter::show(ui, ui.painter(), rect, "Main", meter::Source::Main, &level, actions);
        if let Some(response) = ui.ctx().read_response(Id::unique(("meter", meter::Source::Main))) {
            show_focus(ui, &response);
        }
    }
}

pub(super) fn strip(ui: &mut Ui, s: &mut Session, workspace: &mut Workspace) -> bool {
    let mut actions = Vec::new();
    // Full workspaces return before the editor's playhead repaint loop.
    // Refresh only during playback, without depending on pointer activity.
    if s.player().is_some_and(|player| player.monitor().running()) {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(33));
    }
    let recording = s.records_arrangement();
    let stacked = ui.available_width() < if recording { 490. } else { 390. };
    let offline = s.player().is_none().then_some("Connect an audio output to use the transport");
    let comparing = s.comparing_mix() || s.arrangement_versions().1.is_some();
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 5.;
        if s.player().is_some_and(|player| player.monitor().running()) {
            if icon(ui, "pause", "Pause", "Pause here and end any recording", None) {
                actions.push(Action::new("transport.stop", json!({"return": "here"})));
            }
        } else if icon(ui, "play", "Play", "Play from the start marker", offline) {
            actions.push(Action::new("transport.play", json!({})));
        }
        if icon(ui, "stop", "Stop", "Stop and return to the start marker", offline) {
            actions.push(Action::new("transport.stop", json!({})));
        }
        let (_, rect) = ui.allocate_space(BUTTON);
        let record_disabled = if recording {
            None
        } else if comparing {
            Some("Return to the current version before recording")
        } else if offline.is_some() {
            offline
        } else if s.armed().is_empty() {
            Some("Arm an audio or note track in Arrangement first")
        } else {
            None
        };
        let cell = widgets::cell(ui, rect, record_disabled.is_none());
        crate::session::record_controls::record_button(&cell, cell.painter(), rect, recording, &mut actions);
        if let Some(response) = ui.ctx().read_response(Id::unique("record")) {
            show_focus(ui, &response);
            response.on_disabled_hover_text(record_disabled.unwrap_or_default()).on_hover_text(if recording {
                "Stop recording"
            } else {
                "Record armed tracks into the arrangement"
            });
        }
        let undo_disabled = if comparing {
            Some("Return to the current version before editing")
        } else if s.is_recording() || recording {
            Some("Finish the take before undoing an edit")
        } else {
            (!s.can_undo()).then_some("No edits to undo")
        };
        if icon(ui, "undo", "Undo", "Undo the last edit", undo_disabled) {
            actions.push(Action::new("edit.undo", json!({})));
        }
        if recording {
            ui.strong("Recording");
        }
        if !stacked {
            ui.add_space(10.);
            main_peak(ui, s, workspace.preview_peak, &mut actions);
        }
    });
    if stacked {
        ui.horizontal(|ui| main_peak(ui, s, workspace.preview_peak, &mut actions));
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
    if changed {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(33));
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
    use egui_kittest::{
        Harness,
        kittest::{NodeT, Queryable},
    };

    #[test]
    fn keyboard_recording_keeps_stop_available_and_disables_undo() {
        use suhina_engine::{AudioPool, Renderer};
        let project = crate::demo::demo_project();
        let mut renderer = Renderer::stopped(&project, &AudioPool::new(), 48_000, suhina_session::devices()).unwrap();
        let mut session = Session::new(project);
        session.attach_player(suhina_session::Player::new(renderer.controller(), None));
        let mut h = Harness::builder().allow_missing_glyphs().with_size(vec2(310., 160.)).build_ui_state(
            |ui, (session, workspace): &mut (Session, Workspace)| {
                strip(ui, session, workspace);
            },
            (session, Workspace::default()),
        );
        h.run();
        assert!(h.get_by_label("Record into the arrangement").accesskit_node().is_disabled());
        h.state_mut().0.execute("track.setArm", &json!({"track":3,"armed":true})).unwrap();
        h.run();
        h.get_by_label("Stop").focus();
        h.run();
        h.key_press(egui::Key::Tab);
        h.run();
        assert!(h.get_by_label("Record into the arrangement").is_focused());
        h.key_press(egui::Key::Enter);
        h.run_steps(3);
        assert!(h.state().0.records_arrangement());
        assert!(h.get_by_label("Stop recording").is_focused());
        assert!(h.get_by_label("Undo").accesskit_node().is_disabled());
        assert!(h.get_by_label("Recording").rect().right() <= 310.);
        renderer.process(&mut [0.0f32; 128]);
        h.key_press(egui::Key::Enter);
        h.run_steps(3);
        assert!(!h.state().0.records_arrangement());
    }

    #[test]
    fn transport_targets_and_peak_do_not_overlap() {
        for width in [310., 480., 739., 740., 741., 777., 1109., 1110., 1111., 1440., 1600.] {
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
