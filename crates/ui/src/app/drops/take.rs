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

pub(super) fn cached_audio<'a>(
    session: &'a Session,
    path: &Path,
) -> Option<&'a std::sync::Arc<suhina_engine::AudioData>> {
    let absolute = std::path::absolute(path).ok()?;
    session.audio().files.get(absolute.to_string_lossy().as_ref())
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
            if loaded.contains(&absolute) {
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
        for (path, _, data, _) in decoded {
            if cached_audio(session, path).is_some_and(|prior| !std::sync::Arc::ptr_eq(prior, data)) {
                return Err("The recording changed after it was cached. Reopen the project before importing.");
            }
        }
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
#[path = "take_tests.rs"]
mod tests;
