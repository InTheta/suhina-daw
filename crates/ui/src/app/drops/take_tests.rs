// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use std::fs;
use suhina_test_support::{WavFormat, write_wav};

struct Fixture {
    dir: PathBuf,
    app: App,
    items: Vec<BrowserItem>,
    stamps: Vec<(u64, SystemTime)>,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

impl Fixture {
    fn new(count: usize) -> Self {
        let mut id = [0; 16];
        getrandom::fill(&mut id).unwrap();
        let dir = std::env::temp_dir().join(format!("studio-take-{:032x}", u128::from_le_bytes(id)));
        fs::create_dir(&dir).unwrap();
        let mut app = App::new();
        app.set_session(Session::new(suhina_session::blank_project()), &[]);
        let mut items = Vec::new();
        let mut stamps = Vec::new();
        for index in 0..count {
            let path = dir.join(index.to_string()).join("Stem.wav");
            let rate = if index % 2 == 0 { 44100 } else { 48000 };
            write_wav(&path, rate, 1, WavFormat::Int16, &vec![0.2; rate as usize / 10]);
            let meta = path.metadata().unwrap();
            items.push(drop::system_file(&path).unwrap());
            stamps.push((meta.len(), meta.modified().unwrap()));
        }
        Self { dir, app, items, stamps }
    }

    // Synchronize on the actual decoder, without sleeps or timing-dependent polling.
    fn decode(&mut self) {
        self.decode_at(0.);
    }
    fn decode_at(&mut self, start: f64) {
        self.app.import_pressure_at(&self.items, self.stamps.clone(), start);
        let pending = self.app.pending_drop.as_mut().unwrap();
        let decoded = pending.decoded.recv().unwrap();
        let (send, rx) = std::sync::mpsc::channel();
        send.send(decoded).unwrap();
        pending.decoded = rx;
    }
}

#[test]
fn undo_allows_a_new_offset_but_never_stale_audio_or_duplicate_clips() {
    let mut f = Fixture::new(2);
    f.decode_at(8.);
    f.app.poll_drop(&egui::Context::default());
    f.app.import_pressure_take(&f.items, f.stamps.clone());
    assert!(f.app.pending_drop.is_none());
    f.app.projects.execute("edit.undo", &json!({})).unwrap();
    f.decode();
    f.app.poll_drop(&egui::Context::default());
    assert!(matches!(f.app.status, Status::Done(_)), "{:?}", f.app.status);
    f.app.projects.execute("edit.undo", &json!({})).unwrap();
    let path = f.items[0].path().unwrap();
    write_wav(&path, 44100, 1, WavFormat::Int16, &vec![0.41; 4410]);
    let meta = path.metadata().unwrap();
    f.stamps[0] = (meta.len(), meta.modified().unwrap());
    f.decode();
    f.app.poll_drop(&egui::Context::default());
    assert!(f.app.engineer.studio.notice.contains("changed after it was cached"));
}

#[test]
fn stem_group_respects_the_requested_beat() {
    let mut f = Fixture::new(2);
    f.decode_at(12.5);
    f.app.poll_drop(&egui::Context::default());
    let clips: Vec<_> = f.app.session().unwrap().project().arrangement.lanes.iter().flat_map(|l| &l.clips).collect();
    assert_eq!(clips.len(), 2);
    assert!(f.app.engineer.studio.notice.contains("beat offset 12.5"));
    assert!(clips.iter().all(|c| c.start == 12.5 && !c.audio.warped));
}

#[test]
fn mixed_rate_take_with_repeated_names_is_aligned_and_undoes_together() {
    let mut f = Fixture::new(12);
    let before = f.app.session().unwrap().project().tracks.len();
    f.decode();
    f.app.poll_drop(&egui::Context::default());
    assert!(matches!(f.app.status, Status::Done(_)), "{:?}", f.app.status);
    let project = f.app.session().unwrap().project();
    assert_eq!(project.tracks.len(), before + 12);
    let clips: Vec<_> = project.arrangement.lanes.iter().flat_map(|lane| &lane.clips).collect();
    assert_eq!(clips.len(), 12);
    let beats = project.transport.tempo_bpm / 600.;
    assert!(clips.iter().all(|clip| clip.start == 0. && !clip.audio.warped && (clip.length - beats).abs() < 1e-7));
    assert_eq!(project.arrangement.lanes.iter().filter(|lane| lane.clips.len() == 1).count(), 12);
    f.app.projects.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(f.app.session().unwrap().project().tracks.len(), before);
    f.app.projects.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(f.app.session().unwrap().project().tracks.len(), before + 12);
}

#[test]
fn duplicate_missing_changed_and_undecodable_files_reject_the_whole_take() {
    let mut f = Fixture::new(2);
    let before = f.app.session().unwrap().project().clone();
    let path = f.items[1].path().unwrap();
    f.app.import_pressure_take(&[f.items[0].clone(), f.items[0].clone()], vec![f.stamps[0]; 2]);
    assert!(f.app.pending_drop.is_none());
    f.decode();
    fs::write(&path, b"changed").unwrap();
    f.app.poll_drop(&egui::Context::default());
    assert!(matches!(f.app.status, Status::Error(_)));
    let meta = path.metadata().unwrap();
    f.stamps[1] = (meta.len(), meta.modified().unwrap());
    f.decode();
    f.app.poll_drop(&egui::Context::default());
    assert!(matches!(f.app.status, Status::Error(_)));
    fs::remove_file(path).unwrap();
    f.app.import_pressure_take(&f.items, f.stamps.clone());
    assert!(f.app.pending_drop.is_none());
    assert_eq!(f.app.session().unwrap().project(), &before);
    assert!(f.app.session().unwrap().audio().files.is_empty());
}

#[test]
fn replacing_the_session_in_the_same_tab_during_decode_cancels_the_import() {
    let mut f = Fixture::new(2);
    f.decode();
    let id = f.app.projects.active();
    *f.app.projects.session_mut(None).unwrap() = Session::new(suhina_session::blank_project());
    assert_eq!(id, f.app.projects.active());
    let before = f.app.session().unwrap().project().clone();
    f.app.poll_drop(&egui::Context::default());
    assert!(matches!(f.app.status, Status::Error(_)));
    assert_eq!(f.app.session().unwrap().project(), &before);
    assert!(f.app.pending_drop.is_none());
}

#[test]
fn save_as_during_decode_invalidates_the_reviewed_destination() {
    let mut f = Fixture::new(1);
    f.decode();
    f.app.projects.execute("project.save", &json!({"path":f.dir.join("moved.suhina")})).unwrap();
    let before = f.app.session().unwrap().project().clone();
    f.app.poll_drop(&egui::Context::default());
    assert!(matches!(f.app.status, Status::Error(_)));
    assert_eq!(f.app.session().unwrap().project(), &before);
}
