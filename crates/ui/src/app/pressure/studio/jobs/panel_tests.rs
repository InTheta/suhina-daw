// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use egui_kittest::{
    Harness,
    kittest::{NodeT, Queryable},
};

fn panel(job: Value) -> Harness<'static, Studio> {
    let mut s = Studio { prompt: "Quiet piano".into(), ..Studio::default() };
    s.jobs.current = Some(job);
    Harness::builder()
        .allow_missing_glyphs()
        .with_size(egui::vec2(246., 730.))
        .build_ui_state(|ui, studio: &mut Studio| studio.job_panel(ui), s)
}

#[test]
fn composing_skips_request_snapshots_but_edits_still_invalidate_review() {
    let mut studio = Studio::default();
    assert!(studio.reviewed_request().is_none());
    for state in ["complete", "running", "unknown", "cancelled"] {
        studio.jobs.current = Some(json!({"state":state}));
        assert!(studio.reviewed_request().is_none());
    }
    for state in ["draft", "confirmed"] {
        let mut h = panel(json!({"id":"job","state":state,"provider":"lyria","prompt":"Quiet piano"}));
        h.run();
        assert!(h.state().reviewed_request().is_some());
        h.get_by_label("Music prompt").click();
        h.get_by_label("Music prompt").type_text("x");
        h.run();
        assert!(h.state().jobs.current.is_none());
    }
    studio.jobs.current = None;
    studio.confirmed = true;
    assert!(studio.reviewed_request().is_some());
}

#[test]
fn narrow_create_panel_uses_native_controls_and_stages_without_a_worker() {
    let mut h = panel(Value::Null);
    assert!(matches!(h.state().page, Page::Agents));
    h.state_mut().jobs.current = None;
    h.state_mut().set_destination(Some((1, 1)), "Project");
    h.state_mut().create_from_browser("song-1", "Same title", "create").unwrap();
    h.run();
    for label in ["Simple", "Custom", "Workspaces", "Save draft", "Save preset", "Review draft"] {
        assert!(h.get_by_label(label).rect().right() <= 246., "{label}");
    }
    h.get_by_label("Custom").click();
    h.run();
    assert_eq!(h.state().editor_request()["mode"], "custom");
    assert!(h.state().editor_request()["suno"].get("reference_audio_ids").is_none());
    h.get_by_label("Simple").click();
    h.run();
    assert_eq!(h.state().editor_request()["suno"]["reference_audio_ids"], json!(["song-1"]));
    assert!(!h.state().jobs.busy());
}
#[test]
fn remix_forms_share_the_reference_but_keep_lyrics_and_media_separate() {
    let mut h = panel(Value::Null);
    h.state_mut()
        .edit_draft(
            &json!({
                "provider":"suno","suno":{"description":"Change the ending","reference_audio_ids":["first","second"]}
            }),
            false,
        )
        .unwrap();
    h.run();
    let simple = h.state().editor_request();
    assert!(h.query_by_label("Mashup").is_none());
    h.get_by_label("Remix").click();
    h.run();
    for (name, op) in [
        ("Mashup", "mashup"),
        ("Cover", "cover"),
        ("Extend", "extend"),
        ("Split stems", "split"),
        ("Speech", "speech"),
        ("Video", "video"),
        ("Sounds", "sounds"),
        ("Upload audio", "upload"),
    ] {
        let tab = h.get_by_label(name);
        assert!(tab.rect().right() <= 246.);
        tab.click();
        h.run();
        let p = h.state().editor_request();
        assert_eq!(p["operation"], op);
        match op {
            "mashup" => assert_eq!(p["suno"]["additional_audio_id"], "second"),
            "cover" => assert_eq!(p["audio_id"], "first"),
            "extend" => assert_eq!(p["suno"]["continue_at"], 0.4),
            "split" => assert_eq!(p["suno"]["mode"], "two"),
            _ => {
                assert!(p.get("audio_id").is_none());
                assert_eq!(p["suno"], json!({}));
            }
        }
    }
    assert!(h.query_by_label("Save draft").is_none());
    h.get_by_label("Song").click();
    h.run();
    h.get_by_label("Simple").click();
    h.run();
    assert_eq!(h.state().editor_request(), simple);
    assert!(!h.state().jobs.busy());
}

#[test]
fn sliders_preserve_zero_until_reset_and_respect_the_cached_grant() {
    let mut h = panel(Value::Null);
    h.state_mut()
        .edit_draft(
            &json!({
                "provider":"suno","suno":{"description":"Verse","controls":{"style_influence":0}}
            }),
            false,
        )
        .unwrap();
    h.run();
    assert_eq!(h.state().editor_request()["suno"]["controls"], json!({"style_influence":0}));
    h.get_by_label("Style Influence").click();
    h.run();
    assert!(h.state().editor_request()["suno"].get("controls").is_none());
    h.get_by_label("Weirdness").click();
    h.run();
    assert_eq!(h.state().editor_request()["suno"]["controls"], json!({"weirdness":0.5}));
    h.state_mut().jobs.account = json!({"features":["generate.simple"],"tools":["audio-create"]});
    h.run();
    assert!(h.get_by_label("Audio Influence").accesskit_node().is_disabled());
    assert!(h.state().unsupported().is_some());
    h.get_by_label("Weirdness").click();
    h.run();
    assert!(h.state().unsupported().is_none());
}

#[test]
fn video_draft_requires_a_quote_before_showing_cost_consent() {
    let mut h = panel(Value::Null);
    h.state_mut()
        .draft_job(&json!({
            "provider":"suno","operation":"video","mode":"custom","suno":{"prompt":"Rain on glass"}
        }))
        .unwrap();
    h.run();
    assert!(h.query_by_label("Request video quote").is_some());
    assert!(h.query_by_label("Accept one paid request").is_none());
    assert!(h.get_by_label("Confirm draft").accesskit_node().is_disabled());
    assert!(!h.state().jobs.busy());
}

#[test]
fn accepting_cost_unlocks_only_confirmation() {
    let mut h = panel(json!({"id":"test","state":"draft","prompt":"Quiet piano","provider":"lyria",
            "review":"ab1234","paid":true,"credit_impact":"Paid request","destination":"Local takes"}));
    h.run();
    assert!(h.get_by_label("Confirm draft").accesskit_node().is_disabled());
    h.get_by_label("Accept one paid request").click();
    h.run();
    assert!(!h.get_by_label("Confirm draft").accesskit_node().is_disabled());
    assert!(h.query_by_label("Submit paid request").is_none());
    assert!(h.get_by_label("Load latest MCP draft").rect().right() <= 246.);
    assert!(!h.state().jobs.busy());
}

#[test]
fn uncertain_requests_never_offer_resubmission() {
    let mut h = panel(json!({"id":"test","state":"unknown","provider":"suno","paid":true}));
    h.run();
    h.get_by_label("Check status");
    assert!(h.query_by_label("Review draft").is_none());
    assert!(h.query_by_label("Submit paid request").is_none());
    h.state_mut().jobs.history.push(json!({"id":"test","state":"running"}));
    h.get_by_label("Leave in history").click();
    h.run();
    assert!(h.state().jobs.current.is_none());
    assert!(h.state().prompt.is_empty());
    assert!(!h.state().confirmed);
    assert_eq!(h.state().jobs.history.len(), 1);
    assert_eq!(h.state().jobs.history[0]["state"], "unknown");
    assert!(!h.state().jobs.busy());
}

#[test]
fn preparation_shows_the_source_without_paid_consent() {
    let mut h = panel(
        json!({"id":"test","state":"draft","provider":"suno","paid":false,"audio_id":"song-1","review":"ab1234"}),
    );
    h.run();
    h.get_by_label("Source · song-1");
    assert!(h.query_by_label("Accept one paid request").is_none());
    assert!(!h.get_by_label("Confirm draft").accesskit_node().is_disabled());
}
