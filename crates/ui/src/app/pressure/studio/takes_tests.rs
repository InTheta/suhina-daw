// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use egui_kittest::{
    Harness,
    kittest::{NodeT, Queryable},
};

pub(super) fn audio(take: &str, file: &str, full_mix: bool) -> Value {
    json!({"take":take,"path":std::env::temp_dir().join(file),"full_mix":full_mix,
            "source":"Suno","codec":"WAV","duration_seconds":188.5,"sample_rate":48000,
            "bytes":4567,"modified_secs":91,"modified_nanos":500,"missing":false})
}

pub(super) fn staged(files: Vec<Value>) -> Studio {
    let mut s = Studio::default();
    s.set_destination(Some((7, 80)), "Studio project");
    s.receive(&json!({"ok":true,"files":files}));
    s
}

#[test]
fn insert_position_is_local_to_the_target_project() {
    let mut s = Studio::default();
    s.set_destination(Some((1, 1)), "One");
    s.insert_beat = 16.5;
    s.set_destination(Some((1, 1)), "One");
    assert_eq!(s.insert_beat, 16.5);
    s.set_destination(Some((1, 2)), "Two");
    assert_eq!(s.insert_beat, 0.);
}
#[test]
fn preview_stems_fit_and_can_be_cleared_without_fetching_files() {
    let mut studio = Studio::default();
    studio.preview_stems();
    studio.set_destination(Some((1, 1)), "Preview");
    let mut h = Harness::builder()
        .allow_missing_glyphs()
        .with_size(egui::vec2(310., 1120.))
        .build_ui_state(|ui, s: &mut Studio| s.stems(ui), studio);
    h.run();
    assert!(h.state().pending.is_none());
    let rows = &h.state().takes[&h.state().active];
    assert_eq!(rows.len(), 12);
    for row in rows {
        assert!(row.selected);
        assert!(h.get_by_label(&row.name).rect().right() <= 310.);
    }
    assert!(h.get_by_label("Add to arrangement").accesskit_node().is_disabled());
    h.get_by_label("None").click();
    h.run();
    h.get_by_label("0 selected");
    assert!(h.state().take_import.is_none());
}

#[test]
fn add_only_checked_files_from_the_active_take() {
    let take = "Long title ".repeat(20);
    let studio = staged(vec![
        audio(&take, "drums.wav", false),
        audio(&take, "bass.wav", false),
        audio("Z", "bass.wav", false),
        json!({"take":take,"path":null,"name":"Voice","missing":true,
                "full_mix":false,"source":"Suno"}),
    ]);
    let mut h = Harness::builder()
        .allow_missing_glyphs()
        .with_size(egui::vec2(246., 660.))
        .build_ui_state(|ui, s: &mut Studio| s.stems(ui), studio);
    h.run();
    assert!(h.get_by_label("Add to arrangement").rect().right() <= 246.);
    assert!(h.get_by_label("Play Voice").accesskit_node().is_disabled());
    h.get_by_label("Suno · Missing file");
    h.get_by_label("All").click();
    h.run();
    h.get_by_label("2 selected");
    h.get_by_label("bass.wav").click();
    h.run();
    h.get_by_label("Add to arrangement").click();
    h.run();
    let (items, versions) = h.state().take_import.as_ref().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].path(), Some(std::env::temp_dir().join("drums.wav")));
    assert_eq!(versions, &[(4567, SystemTime::UNIX_EPOCH + Duration::new(91, 500))]);
    assert!(h.state().takes[&h.state().active].iter().all(|r| !r.selected));
    assert!(h.state().add.is_none());
}

#[test]
fn local_picker_and_track_filters_are_reachable_in_a_narrow_panel() {
    let studio = staged(vec![audio("A", "kick.wav", false), audio("B", "song.wav", true)]);
    let mut h = Harness::builder()
        .allow_missing_glyphs()
        .with_size(egui::vec2(260., 700.))
        .build_ui_state(|ui, s: &mut Studio| s.stems(ui), studio);
    h.run();
    h.get_by_label("Load stems…").click();
    h.run();
    assert_eq!(h.state_mut().library.picker.take(), Some(true));
    h.get_by_label("Load tracks…").click();
    h.run();
    assert_eq!(h.state_mut().library.picker.take(), Some(false));
    h.get_by_label("Full tracks").click();
    h.run();
    assert!(h.query_by_label("Play kick.wav").is_none());
    h.get_by_label("Suno · Track   B").click();
    h.run();
    assert!(h.state().active.full_mix);
    assert!(h.state().take_import.is_none());
    assert!(h.get_by_label("Play song.wav").rect().right() <= 260.);
}

#[test]
fn play_and_stop_only_request_a_cue_and_never_import() {
    let studio = staged(vec![audio("A", "drums.wav", false)]);
    let mut h = Harness::builder()
        .allow_missing_glyphs()
        .with_size(egui::vec2(310., 560.))
        .build_ui_state(|ui, s: &mut Studio| s.stems(ui), studio);
    h.run();
    h.get_by_label("Suno · WAV · 48000 Hz · 188.50 s");
    h.get_by_label("Tab 7 · Studio project");
    h.get_by_label("Play drums.wav").click();
    h.run();
    let path = std::env::temp_dir().join("drums.wav");
    assert_eq!(h.state_mut().cue.take(), Some(Some(path.clone())));
    h.state_mut().cueing = Some(path);
    h.run();
    h.get_by_label("Stop drums.wav").click();
    h.run();
    assert_eq!(h.state().cue, Some(None));
    assert!(h.state().take_import.is_none());
}

#[test]
fn full_mix_is_exclusive_and_shares_no_selection_with_the_stems() {
    let mut s = staged(vec![audio("A", "mix.wav", true), audio("A", "mix2.wav", true), audio("A", "bass.wav", false)]);
    assert_eq!(s.takes.len(), 2);
    assert!(!s.active.full_mix);
    s.cueing = Some(std::env::temp_dir().join("bass.wav"));
    s.select_take(Take { name: "A".into(), full_mix: true });
    assert_eq!(s.cue.take(), Some(None));
    let rows = s.takes.get_mut(&s.active).unwrap();
    toggle(rows, 0, true);
    toggle(rows, 1, true);
    assert!(!rows[0].selected && rows[1].selected);
    s.take_import = Some(import(rows, true).unwrap());
    rows[0].selected = true;
    assert!(import(rows, true).is_err());
    s.set_destination(Some((7, 81)), "Studio project");
    assert!(s.take_import.is_none());
    assert!(s.takes.values().flatten().all(|r| !r.selected));
    assert_eq!(s.cue, Some(None));
}

#[test]
fn malformed_versions_and_excess_files_block_an_entire_batch() {
    let mut s = staged((0..17).map(|i| audio("A", &format!("file{i}.wav"), false)).collect());
    let rows = s.takes.get_mut(&s.active).unwrap();
    for r in rows.iter_mut() {
        r.selected = true;
    }
    assert!(import(rows, false).is_err());
    rows.pop();
    assert!(import(rows, false).is_ok());
    rows[0].stamp = None;
    assert!(import(rows, false).is_err());
    let mut invalid = audio("A", "file.wav", false);
    invalid["modified_nanos"] = json!(1_000_000_000);
    assert!(stamp(&invalid).is_none());
}

#[test]
fn separate_takes_and_filter_effects() {
    let mut st = staged(vec![
        audio("a", "drums.wav", false),
        audio("b", "drums.wav", false),
        json!({"take":"a","path":"bad.wav"}),
    ]);
    assert_eq!(st.takes.len(), 2);
    assert!(st.takes.values().all(|rows| rows.len() == 1 && !rows[0].selected));
    st.plugins(Some(json!({"plugins":[{"enabled":false,"type":"effect","name":"x","spec":"a"},{"enabled":true,"type":"effect","name":"y","spec":"b"},{"enabled":true,"type":"instrument","name":"z","spec":"c"}]})));
    assert_eq!(st.effects, vec![("y".to_string(), "b".to_string())]);
}
