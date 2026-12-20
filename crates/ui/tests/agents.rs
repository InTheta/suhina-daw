// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Agents in the window (ADR 0028): the person allows or denies each one that connects, and
//! disconnects one from the control bar.

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use suhina_session::Session;
use suhina_ui::demo::demo_project;
use suhina_ui::{App, kit::theme};

fn window(app: App) -> Harness<'static, App> {
    let mut harness = Harness::builder()
        .allow_missing_glyphs()
        .allow_missing_glyphs()
        .with_size((1280.0, 800.0))
        .with_step_dt(0.25)
        .with_max_steps(4)
        .build_ui_state(|ui, app: &mut App| app.ui(ui), app);
    theme::install(&harness.ctx);
    harness.run();
    harness
}

fn demo_app() -> App {
    let mut app = App::new();
    app.set_browser_open(false);
    app.set_session(Session::new(demo_project()), &[]);
    app
}

#[test]
fn the_person_allows_or_denies_each_agent_that_connects() {
    let mut app = demo_app();
    app.ask_agent(7, "Claude Code".into());
    app.ask_agent(8, "Other agent".into());
    let mut harness = window(app);
    // One question at a time, the first first.
    assert!(harness.query_by_label("Allow Other agent").is_none());
    harness.get_by_label("Allow Claude Code").click();
    harness.run();
    assert_eq!(harness.state_mut().take_agent_answers(), vec![(7, true)]);
    harness.get_by_label("Deny Other agent").click();
    harness.run();
    assert_eq!(harness.state_mut().take_agent_answers(), vec![(8, false)]);
    assert!(harness.query_by_label("Deny Other agent").is_none(), "no question is left");
}

#[test]
fn a_question_goes_away_when_its_agent_leaves() {
    let mut app = demo_app();
    app.ask_agent(3, "Claude Code".into());
    app.agent_gone(3);
    let harness = window(app);
    assert!(harness.query_by_label("Allow Claude Code").is_none());
}

#[test]
fn an_agent_let_in_shows_in_the_control_bar_and_a_click_disconnects_it() {
    let mut app = demo_app();
    app.set_agents(vec![(5, "Claude Code".into())]);
    let mut harness = window(app);
    harness.get_by_label("Disconnect Claude Code").click();
    harness.run();
    assert_eq!(harness.state_mut().take_agent_disconnects(), vec![5]);
}

#[test]
fn session_consent_is_not_persisted_or_shared_with_namesakes() {
    let mut app = demo_app();
    let mut settings = app.settings().clone();
    settings.agents = true;
    app.set_settings(&Default::default(), settings);
    app.ask_verified_codex(1);
    app.ask_agent(3, "Codex".into());
    app.ask_verified_codex(8);
    let mut h = window(app);
    h.get_by_label("Allow for this session").click();
    h.run();
    let mut replies = h.state_mut().take_agent_answers();
    replies.sort();
    assert_eq!(replies, vec![(1, true), (8, true)]);
    assert!(!h.state().settings().trust_local_codex);
    h.state_mut().ask_verified_codex(2);
    h.run();
    assert_eq!(h.state_mut().take_agent_answers(), vec![(2, true)]);
    assert!(h.query_by_label("Always allow Codex").is_none());
    h.get_by_label("Deny Codex").click();
    h.run();
    assert_eq!(h.state_mut().take_agent_answers(), vec![(3, false)]);
}

#[test]
fn only_always_survives_a_settings_round_trip() {
    let mut app = demo_app();
    app.ask_verified_codex(1);
    let mut h = window(app);
    h.get_by_label("Allow Codex").click();
    h.run();
    assert_eq!(h.state_mut().take_agent_answers(), vec![(1, true)]);
    h.state_mut().ask_verified_codex(2);
    h.run();
    h.get_by_label("Always allow Codex").click();
    h.run();
    assert_eq!(h.state_mut().take_agent_answers(), vec![(2, true)]);
    let saved = h.state_mut().take_changed_settings().expect("decision persisted").to_text();
    let (settings, warnings) = suhina_ui::settings::Settings::from_text(&saved);
    assert!(warnings.is_empty());
    let mut next = demo_app();
    next.set_settings(&Default::default(), settings);
    next.ask_verified_codex(3);
    next.ask_agent(4, "Codex".into());
    assert_eq!(next.take_agent_answers(), vec![(3, true)]);
    let mut revoked = next.settings().clone();
    revoked.trust_local_codex = false;
    next.set_settings(&Default::default(), revoked);
    next.ask_verified_codex(5);
    assert!(next.take_agent_answers().is_empty());
}
