// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Keep a reviewed take bound to the same tab, session, source and files through decoding.
use super::*;
use std::time::SystemTime;
use suhina_media::info::{FileKind, kind_of};

// Session::provide_audio retains sixteen freshly decoded files. Exceeding this would evict
// the first sample before clip.addFiles runs, forcing another decode on the window thread.
const LIMIT: usize = 16;

#[derive(Debug, Clone, PartialEq)]
pub(in crate::app) struct Reviewed {
    start: f64,
    identity: u64,
    source: Option<PathBuf>,
    paths: Vec<PathBuf>,
    resolved: Vec<PathBuf>,
    stamps: Vec<(u64, SystemTime)>,
}

fn inspect(paths: &[PathBuf], stamps: &[(u64, SystemTime)]) -> Result<Vec<PathBuf>, &'static str> {
    if !(1..=LIMIT).contains(&paths.len()) || paths.len() != stamps.len() {
        return Err("Review and select between 1 and 16 stems.");
    }
    let mut resolved = Vec::new();
    for (path, expected) in paths.iter().zip(stamps) {
        if !path.is_absolute() || path.to_str().is_none() || kind_of(path) != Some(FileKind::Sample) {
            return Err("Select individual audio files from this take.");
        }
        let file = path.canonicalize().map_err(|_| "A selected stem is missing. Refresh the take.")?;
        let meta = file.metadata().map_err(|_| "A selected stem is unreadable. Refresh the take.")?;
        if !meta.is_file() || meta.len() == 0 || meta.len() != expected.0 || meta.modified().ok() != Some(expected.1) {
            return Err("A selected stem changed. Review the take again.");
        }
        if resolved.contains(&file) {
            return Err("The same file was selected twice. Select each stem only once.");
        }
        resolved.push(file);
    }
    Ok(resolved)
}

impl Reviewed {
    pub(super) fn new(
        app: &App,
        items: &[BrowserItem],
        stamps: Vec<(u64, SystemTime)>,
        start: f64,
    ) -> Result<Self, &'static str> {
        if app.pending_drop.is_some() {
            return Err("Wait for the current import to finish.");
        }
        let session = app.session().ok_or("Open a project before importing stems.")?;
        let paths = items
            .iter()
            .map(BrowserItem::path)
            .collect::<Option<Vec<_>>>()
            .ok_or("Review the selected audio files.")?;
        let resolved = inspect(&paths, &stamps)?;
        if !start.is_finite() || start < 0. {
            return Err("Choose a valid beat");
        }
        let take = Self {
            start,
            identity: session.studio_identity(),
            source: session.source().map(Path::to_owned),
            paths,
            resolved,
            stamps,
        };
        if !take.matches(session) {
            return Err("Return to the current arrangement before importing stems.");
        }
        take.check_pool(session)?;
        Ok(take)
    }

    pub(super) fn matches(&self, session: &Session) -> bool {
        session.studio_identity() == self.identity
            && session.source() == self.source.as_deref()
            && !session.comparing_mix()
            && session.arrangement_versions().1.is_none()
    }

    // decoded_audio checks the project pool before the newly supplied audio. Never silently
    // substitute a previously cached recording for the file that was just reviewed.
    fn check_pool(&self, session: &Session) -> Result<(), &'static str> {
        let loaded = session.loaded_audio_paths();
        if self.resolved.iter().any(|file| loaded.contains(file)) {
            return Err("A selected file is already loaded in this project. Select only new stems.");
        }
        for path in &self.paths {
            let absolute = std::path::absolute(path).map_err(|_| "Invalid stem path.")?;
            if session.audio().files.contains_key(absolute.to_string_lossy().as_ref()) {
                return Err("A selected file is already loaded in this project. Select only new stems.");
            }
        }
        Ok(())
    }

    pub(super) fn start(self, app: &mut App) {
        let paths = self.paths.clone();
        app.decode_then_run_guarded(paths, Vec::new(), vec![DropGuard::Take(self)], None);
        if app.pending_drop.is_some() {
            app.engineer.studio.notice = "Checking and decoding selected stems…".into();
        } else {
            app.take_error("Could not start decoding. No stems were imported.");
        }
    }

    fn validate(&self, session: &Session, decoded: &[DecodedDrop]) -> Result<(), &'static str> {
        if !self.matches(session) {
            return Err("Destination changed. No stems were imported.");
        }
        if self.paths.len() != decoded.len()
            || !self.paths.iter().zip(decoded).all(|(expected, (path, stream, data, _))| {
                path == expected
                    && stream.is_none()
                    && data.frames() >= 2
                    && (1..=32).contains(&data.channels)
                    && (1000..=384000).contains(&data.sample_rate)
            })
        {
            return Err("A selected stem could not be decoded. No stems were imported.");
        }
        self.check_pool(session)?;
        if inspect(&self.paths, &self.stamps)? != self.resolved {
            return Err("A selected path changed. Review the take again.");
        }
        Ok(())
    }

    pub(super) fn commit(&self, app: &mut App, decoded: Vec<DecodedDrop>) {
        let Ok(session) = app.projects.session_mut(None) else {
            app.take_error("Destination closed. No stems were imported.");
            return;
        };
        if let Err(message) = self.validate(session, &decoded) {
            app.take_error(message);
            return;
        }
        for (path, _, data, _) in &decoded {
            session.provide_audio(path, std::sync::Arc::clone(data));
        }
        let count = decoded.len();
        let params = json!({"paths":self.paths,"start":self.start,"separate":true,"warp":"off","requireAll":true});
        let Some(result) = app.run_drop(vec![("clip.addFiles", params)]) else {
            if let Status::Error(message) = &app.status {
                app.engineer.studio.notice = message.clone();
            }
            return;
        };
        if result["clips"].as_array().map(Vec::len) != Some(count)
            || result["tracks"].as_array().map(Vec::len) != Some(count)
            || !result["skipped"].as_array().is_some_and(Vec::is_empty)
        {
            app.take_error("Unexpected import result. Check the arrangement before continuing.");
            return;
        }
        let waveforms = std::sync::Arc::make_mut(&mut app.waveforms);
        for (path, _, _, peaks) in decoded {
            let key = std::path::absolute(&path).unwrap_or(path).display().to_string();
            waveforms.insert(key, std::sync::Arc::new(peaks));
        }
        let message = format!(
            "Imported {count} {} on separate tracks at {} · Warp off · One Undo",
            if count == 1 { "stem" } else { "stems" },
            if self.start == 0. { "bar 1".to_owned() } else { format!("beat offset {}", self.start) }
        );
        app.engineer.studio.notice = message.clone();
        app.status = Status::Done(message);
    }
}

impl App {
    pub(super) fn take_error(&mut self, message: &str) {
        self.engineer.studio.notice = message.into();
        self.status = Status::Error(message.into());
    }
}

#[cfg(test)]
mod tests {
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
    fn stem_group_respects_the_requested_beat() {
        let mut f = Fixture::new(2);
        f.decode_at(12.5);
        f.app.poll_drop(&egui::Context::default());
        let clips: Vec<_> =
            f.app.session().unwrap().project().arrangement.lanes.iter().flat_map(|l| &l.clips).collect();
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
}
