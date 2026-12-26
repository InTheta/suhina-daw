// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Exercise the editor, local review and approval boundary without starting a provider worker.
use super::*;

const FIRST: &str = "12345678-1234-4321-8abc-0123456789ab";
const SECOND: &str = "12345678-1234-4321-8abc-0123456789cd";

fn project() -> Studio {
    let mut studio = Studio::default();
    studio.set_destination(Some((1, 1)), "Project");
    studio
}

fn edit(studio: &mut Studio, request: &Value) -> Value {
    let snapshot = studio.generation("studio.editDraft", request, &egui::Context::default()).unwrap();
    assert_eq!(snapshot["pending"], false);
    assert!(snapshot["job"].is_null());
    snapshot["editor"].clone()
}

fn review(studio: &mut Studio, request: &Value) -> Value {
    studio.jobs.validating = Some(request.clone());
    studio.finish_job("generation_validate", json!({"ok":true})).unwrap();
    let job = studio.generation_snapshot()["job"].clone();
    assert_eq!(job["state"], "draft");
    assert_eq!(job["paid"], true);
    assert!(studio.matches_editor(&job));
    assert!(!studio.jobs.busy());
    job
}

#[test]
fn reference_order_and_explicit_zero_are_bound_to_the_review() {
    let mut studio = project();
    let mut request = json!({
        "provider":"suno","mode":"simple",
        "suno":{"description":"Rework the ending","reference_audio_ids":[FIRST,SECOND],
            "controls":{"audio_influence":0.0,"style_influence":1.0,"weirdness":0.37,"variety":0}}
    });
    assert_eq!(edit(&mut studio, &request), request);
    let job = review(&mut studio, &request);
    let approval = json!({"id":job["id"],"review":job["review"],"accept_cost":true});
    studio.change_job("studio.generationConfirm", &approval).unwrap();
    request["suno"]["reference_audio_ids"] = json!([SECOND, FIRST]);
    assert_eq!(edit(&mut studio, &request), request);
    assert!(!studio.matches_editor(&job));
    assert!(studio.change_job("studio.generationConfirm", &approval).is_err());
    studio.jobs.validating = Some(request.clone());
    request["suno"]["controls"].as_object_mut().unwrap().remove("audio_influence");
    assert_eq!(edit(&mut studio, &request), request);
    assert!(studio.finish_job("generation_validate", json!({"ok":true})).is_err());
    assert!(studio.jobs.current.is_none());
    assert!(!studio.jobs.busy());
}

#[test]
fn moving_the_native_slider_changes_only_its_fraction_and_invalidates_review() {
    use egui_kittest::{
        Harness,
        kittest::{NodeT, Queryable},
    };
    let mut studio = project();
    let request = edit(
        &mut studio,
        &json!({
            "provider":"suno","suno":{"description":"Rework this section","reference_audio_ids":[FIRST],
                "controls":{"weirdness":0.0,"style_influence":0.33,"audio_influence":1.0,"variety":4}}
        }),
    );
    review(&mut studio, &request);
    let mut h = Harness::builder()
        .allow_missing_glyphs()
        .with_size(egui::vec2(320., 1600.))
        .build_ui_state(|ui, studio: &mut Studio| studio.job_panel(ui), studio);
    h.run();
    assert!(h.state().jobs.current.is_some());
    let slider = h.get_by_role_and_label(egui::accesskit::Role::Slider, "Weirdness: 0 %");
    assert!(slider.rect().right() <= 320.);
    assert!(!slider.accesskit_node().is_disabled());
    slider.click();
    h.run();
    let mut expected = request;
    expected["suno"]["controls"]["weirdness"] = json!(0.5);
    assert_eq!(h.state().editor_request(), expected);
    assert!(h.state().jobs.current.is_none());
    assert!(!h.state().jobs.busy());
}

#[test]
fn named_mashup_review_keeps_ids_in_payload_and_names_out_of_provider_data() {
    let mut studio = project();
    studio.create_from_browser(FIRST, "First take", "mashup").unwrap();
    studio.create_from_browser(SECOND, "Second take", "mashup_second").unwrap();
    let request = studio.editor_request();
    assert!(!request.to_string().contains("take"));
    let job = review(&mut studio, &request);
    assert_eq!(job["names"], json!({"audio_id":"First take","additional_audio_id":"Second take"}));
    assert_eq!(job["suno"]["additional_audio_id"], SECOND);
    assert!(studio.create_from_browser(FIRST, "First take", "mashup_second").is_err());
}

#[test]
fn changing_the_second_mashup_parent_discards_the_previous_approval() {
    let mut studio = project();
    let mut request = json!({
        "provider":"suno","operation":"mashup","audio_id":FIRST,
        "suno":{"additional_audio_id":SECOND,"controls":{"audio_influence":0.75}}
    });
    let draft = edit(&mut studio, &request);
    assert_eq!(draft["audio_id"], FIRST);
    assert_eq!(draft["suno"], request["suno"]);
    let job = review(&mut studio, &draft);
    studio
        .change_job("studio.generationConfirm", &json!({"id":job["id"],"review":job["review"],"accept_cost":true}))
        .unwrap();
    request["suno"]["additional_audio_id"] = json!("12345678-1234-4321-8abc-0123456789ef");
    let changed = edit(&mut studio, &request);
    assert_eq!(changed["suno"], request["suno"]);
    assert!(!studio.matches_editor(&job));
}

#[test]
fn upload_review_requires_confirmation_and_cannot_follow_a_changed_path() {
    let mut studio = project();
    let folder = std::env::temp_dir();
    let mut request = json!({
        "provider":"suno","operation":"upload","upload_path":folder.join("fixture-one.wav"),
        "suno":{"title":"Local recording"}
    });
    edit(&mut studio, &request);
    let draft = studio.editor_request();
    let validation = with_op(&draft, "generation_validate").unwrap();
    assert_eq!(validation["upload_path"], request["upload_path"]);
    assert_eq!(validation["suno"], request["suno"]);
    assert!(validation.get("upload_sha256").is_none());
    studio.jobs.validating = Some(draft);
    let hash = "a".repeat(64);
    studio
        .finish_job(
            "generation_validate",
            json!({
                "ok":true,"upload_sha256":hash,"upload_bytes":96044,"duration_seconds":1.0
            }),
        )
        .unwrap();
    let job = studio.jobs.current.clone().unwrap();
    assert_eq!(job["state"], "draft");
    assert_eq!(job["paid"], false);
    assert_eq!(job["upload_sha256"], hash);
    let mut consent = json!({"id":job["id"],"review":job["review"],"accept_cost":true});
    assert!(studio.change_job("studio.generationConfirm", &consent).is_err());
    consent["accept_cost"] = json!(false);
    studio.change_job("studio.generationConfirm", &consent).unwrap();
    request["upload_path"] = json!(folder.join("fixture-two.mp3"));
    edit(&mut studio, &request);
    assert!(!studio.matches_editor(&job));
    assert!(!studio.jobs.busy());
}

#[test]
fn speech_and_video_replace_song_fields_and_keep_their_own_prompt_and_flags() {
    let mut studio = project();
    studio.create_from_browser(FIRST, "Original", "extend").unwrap();
    for (operation, settings) in [
        ("speech", json!({"script":"Welcome.","style":"warm","backing_music":false,"duration":15})),
        ("speech", json!({"prompt":"Introduce the speaker","backing_music":true})),
        (
            "video",
            json!({"prompt":"A quiet garden","song_id":SECOND,"song_start_s":0.0,
            "duration_s":5,"aspect":"9:16","lip_sync":false,"speed":"standard"}),
        ),
    ] {
        let request = edit(&mut studio, &json!({"provider":"suno","operation":operation,"suno":settings}));
        assert_eq!(request["operation"], operation);
        assert_eq!(request["suno"], settings);
        assert!(request.get("audio_id").is_none());
        assert!(request.get("prompt").is_none());
        let validation = with_op(&request, "generation_validate").unwrap();
        assert_eq!(validation["suno"], settings);
        assert!(validation.get("confirmed").is_none());
        let job = review(&mut studio, &request);
        assert_eq!(job["suno"], settings);
        assert_eq!(job["operation"], operation);
        let decline = json!({"id":job["id"],"review":job["review"],"accept_cost":false});
        assert!(studio.change_job("studio.generationConfirm", &decline).is_err());
        assert!(!studio.jobs.busy());
    }
}

#[test]
fn video_price_invalidates_pre_quote_consent_and_second_song_preserves_the_first() {
    let mut studio = project();
    studio.create_from_browser(FIRST, "One", "mashup").unwrap();
    assert!(studio.create_from_browser(FIRST, "One", "mashup_second").is_err());
    studio.create_from_browser(SECOND, "Two", "mashup_second").unwrap();
    assert_eq!(studio.editor_request()["audio_id"], FIRST);
    assert_eq!(studio.editor_request()["suno"]["additional_audio_id"], SECOND);
    let request = edit(&mut studio, &json!({"provider":"suno","operation":"video","suno":{"prompt":"Rain"}}));
    let before = review(&mut studio, &request);
    let mut approval = json!({"id":before["id"],"review":before["review"],"accept_cost":true});
    assert!(studio.change_job("studio.generationConfirm", &approval).is_err());
    studio.jobs.quoting = Some(before["id"].clone());
    studio
        .finish_job("generation_quote", json!({"ok":true,"credits":75,"model_label":"Example","duration_s":5}))
        .unwrap();
    assert!(studio.change_job("studio.generationConfirm", &approval).is_err());
    let after = studio.generation_snapshot();
    assert_eq!(after["job"]["video_credits"], 75);
    approval["review"] = after["job"]["review"].clone();
    studio.change_job("studio.generationConfirm", &approval).unwrap();
    assert!(!studio.jobs.busy());
}
