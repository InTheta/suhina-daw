// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! MCP requests address the current native take picker. The caller supplies IDs, never paths.
use super::*;
use std::collections::{HashSet, hash_map::RandomState};
use std::hash::{BuildHasher, Hash};
use std::path::{Component, Path};
use std::sync::OnceLock;

fn opaque(key: impl Hash) -> String {
    static IDS: OnceLock<RandomState> = OnceLock::new();
    format!("{:016x}", IDS.get_or_init(RandomState::new).hash_one(key))
}

fn token() -> Result<String, String> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).map_err(|_| "Could not start a fresh review")?;
    Ok(format!("{:032x}", u128::from_le_bytes(bytes)))
}

// Notices can include decoder or filesystem errors. Never include those paths in MCP replies.
pub(super) fn display(text: &str) -> String {
    let clean = text.replace(" / ", " · ");
    if clean.contains(['/', '\\']) { "See Studio for details".into() } else { clean.chars().take(300).collect() }
}

fn allowed(home: &Path, row: &TakeFile) -> Result<PathBuf, &'static str> {
    let (Some(path), Some(item), Some(stamp), None) = (&row.path, &row.item, row.stamp, &row.unavailable) else {
        return Err("File is unavailable");
    };
    let denied = "File is outside the current Studio library";
    let stale = "File changed or disappeared. Refresh and review the selection.";
    let relative = path.strip_prefix(home).map_err(|_| denied)?;
    let cache = relative.strip_prefix("Music/Pressure").map_err(|_| denied)?;
    if !home.is_absolute()
        || !relative.components().all(|c| matches!(c, Component::Normal(_)))
        || !["Suno", "Lyria", "Local"].iter().any(|dir| cache.starts_with(dir))
        || !path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("wav") || e.eq_ignore_ascii_case("mp3"))
        || item.path().as_ref() != Some(path)
    {
        return Err(denied);
    }
    // Windows canonical paths use the verbatim prefix. Append components individually so
    // mixed separators from the library worker are normalized before the exact comparison.
    let mut expected = home.canonicalize().map_err(|_| denied)?;
    for part in relative.components() {
        expected.push(part);
    }
    if path.canonicalize().map_err(|_| stale)? != expected {
        return Err(denied);
    }
    let meta = path.symlink_metadata().map_err(|_| stale)?;
    if !meta.is_file() || (meta.len(), meta.modified().map_err(|_| stale)?) != stamp {
        return Err(stale);
    }
    Ok(path.clone())
}

fn keys(id: &str, params: &Value) -> Result<(), String> {
    let allowed: &[&str] = match id {
        "studio.state" | "studio.refresh" | "studio.stop" => &[],
        "studio.take" => &["take"],
        "studio.select" => &["files", "all"],
        "studio.cue" => &["file", "seconds"],
        "studio.waveform" => &["file"],
        "studio.import" => &["review", "start"],
        _ => return Err("Unknown Studio command".into()),
    };
    if params.as_object().is_none_or(|p| p.keys().any(|k| !allowed.contains(&k.as_str()))) {
        return Err("Unexpected Studio parameters".into());
    }
    Ok(())
}

type BrowserFile = (String, String, String, bool, String, String, Option<BrowserItem>);
impl Studio {
    pub(in crate::app) fn browser_revision(&self) -> u64 {
        self.revision
    }
    pub(in crate::app) fn browser_files(&self) -> Vec<BrowserFile> {
        self.takes
            .iter()
            .flat_map(|(take, rows)| {
                let id = opaque(take);
                rows.iter().enumerate().map(move |(index, row)| {
                    (
                        id.clone(),
                        opaque((self.destination, take, index, &row.path, row.stamp)),
                        take.label(rows).to_owned(),
                        take.full_mix,
                        row.metadata["source"].as_str().unwrap_or_default().to_owned(),
                        row.name.clone(),
                        if row.unavailable.is_none() { row.item.clone() } else { None },
                    )
                })
            })
            .collect()
    }

    pub(in crate::app) fn remote_notice(&self) -> String {
        display(&self.notice)
    }

    fn file_id(&self, index: usize, row: &TakeFile) -> String {
        opaque((self.destination, &self.active, index, &row.path, row.stamp))
    }

    fn review_binding(&self) -> Option<Value> {
        let target = self.destination?;
        let rows = self.takes.get(&self.active)?;
        if !self.loaded || self.pending.is_some() || self.take_import.is_some() || self.add.is_some() {
            return None;
        }
        check_selection(rows, self.active.full_mix).ok()?;
        let files: Vec<_> =
            rows.iter().enumerate().filter(|(_, r)| r.selected).map(|(i, r)| self.file_id(i, r)).collect();
        Some(json!({"target":target,"take":self.active.name,"full_mix":self.active.full_mix,"files":files}))
    }

    fn take_state(&mut self) -> Result<Value, String> {
        match self.review_binding() {
            Some(binding) => {
                if self.take_review.as_ref().is_none_or(|(_, prior)| *prior != binding) {
                    self.take_review = Some((token()?, binding));
                }
            }
            None => self.take_review = None,
        }
        let mut selected = Vec::new();
        let mut cueing = None;
        let mut files = Vec::new();
        for (i, row) in self.takes.get(&self.active).into_iter().flatten().enumerate() {
            let id = self.file_id(i, row);
            if row.selected {
                selected.push(id.clone());
            }
            if self.cueing.is_some() && self.cueing == row.path {
                cueing = Some(id.clone());
            }
            let m = &row.metadata;
            files.push(json!({
                "id":id,"name":display(&row.name),"selected":row.selected,"available":row.unavailable.is_none(),
                "source":m["source"].as_str().map(display),"codec":m["codec"].as_str().map(display),
                "sample_rate":m["sample_rate"].as_u64(),"duration_seconds":row.seconds,
                "duration_estimated":m["duration_estimated"]==true,"missing":m["missing"]==true,
                "error":row.unavailable.as_deref().map(display),"full_mix":self.active.full_mix
            }));
        }
        let takes: Vec<_> = self
            .takes
            .iter()
            .map(|(t, rows)| {
                json!({
                    "take":opaque(t),"name":display(t.label(rows)),"full_mix":t.full_mix,"count":rows.len(),
                    "source":rows.first().and_then(|r|r.metadata["source"].as_str()).map(display),
                    "matches":self.library.matches(t,rows)
                })
            })
            .collect();
        let name = self.active.label(self.takes.get(&self.active).map_or(&[], Vec::as_slice));
        let active = self.takes.get_key_value(&self.active).map(|(take, _)| opaque(take));
        Ok(json!({
            "filters":self.library.filters(),"matches":takes.iter().filter(|t|t["matches"]==true).collect::<Vec<_>>(),
            "takes":takes,"take":active,"name":display(name),"files":files,
            "selected":selected,"selected_count":selected.len(),"selection_limit":if self.active.full_mix {1} else {MAX_STEMS},
            "review":self.take_review.as_ref().map(|(id,_)|id),
            "destination":self.destination.map(|(tab,identity)|json!({"project":tab,"identity":identity,"name":display(&self.destination_name),"beat":0,"warp":"off","separate":true})),
            "cueing":cueing,"cue_seconds":self.cue_seconds,"cue_pending":self.cue.is_some(),
            "notice":self.remote_notice(),"status":display(&self.status),"loaded":self.loaded,
            "pending":!self.loaded || self.pending.is_some(),"import_pending":self.take_import.is_some()
        }))
    }

    fn remote_select(&mut self, params: &Value, home: &Path) -> Result<(), String> {
        let rows = self.takes.get(&self.active).ok_or("Choose a take first")?;
        let chosen = match (params.get("all"), params.get("files")) {
            (Some(Value::Bool(all)), None) => {
                if *all && self.active.full_mix {
                    return Err("Choose one full mix by file ID".into());
                }
                rows.iter()
                    .enumerate()
                    .filter_map(|(i, r)| (*all && r.unavailable.is_none()).then_some(i))
                    .collect::<Vec<_>>()
            }
            (None, Some(Value::Array(files))) if files.len() <= MAX_STEMS => {
                let mut ids = HashSet::new();
                for value in files {
                    if !ids.insert(value.as_str().ok_or("Expected a file ID")?) {
                        return Err("Duplicate file ID".into());
                    }
                }
                let indexes: Vec<_> = rows
                    .iter()
                    .enumerate()
                    .filter_map(|(i, r)| ids.contains(self.file_id(i, r).as_str()).then_some(i))
                    .collect();
                if indexes.len() != ids.len() {
                    return Err("File ID is not in the current take".into());
                }
                indexes
            }
            _ => return Err("Specify only files (up to 16 IDs) or all (boolean)".into()),
        };
        if chosen.len() > MAX_STEMS || (self.active.full_mix && chosen.len() > 1) {
            return Err("Select up to 16 stems or one full mix".into());
        }
        for &index in &chosen {
            allowed(home, rows.get(index).ok_or("Unknown selection")?)?;
        }
        if let Some(rows) = self.takes.get_mut(&self.active) {
            for (i, row) in rows.iter_mut().enumerate() {
                row.selected = chosen.contains(&i);
            }
        }
        self.take_review = None;
        Ok(())
    }

    pub(in crate::app) fn take_command(&mut self, id: &str, params: &Value) -> Result<Value, String> {
        let home =
            std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).map(PathBuf::from).unwrap_or_default();
        self.take_command_at(id, params, &home)
    }

    fn take_command_at(&mut self, id: &str, params: &Value, home: &Path) -> Result<Value, String> {
        keys(id, params)?;
        if self.take_preview {
            return Err("Preview fixtures do not accept Studio commands".into());
        }
        if id == "studio.state" {
            return self.take_state();
        }
        if id == "studio.stop" {
            self.cue = Some(None);
            self.seek_from = 0.;
            return self.take_state();
        }
        if self.destination.is_none() {
            return Err("No active destination project".into());
        }
        if self.pending.is_some() || self.take_import.is_some() || self.add.is_some() {
            return Err("A Studio request is pending".into());
        }
        if id == "studio.refresh" {
            self.stop_cue();
            self.waves = Default::default();
            self.takes.clear();
            self.take_review = None;
            self.loaded = false;
            return self.take_state();
        }
        if !self.loaded {
            return Err("Wait for the local take inventory".into());
        }
        match id {
            "studio.take" => {
                let wanted = params["take"].as_str().ok_or("Expected a take ID")?;
                let mut candidates = self.takes.keys().filter(|t| opaque(*t) == wanted || display(&t.name) == wanted);
                let take = candidates.next().ok_or("Unknown take")?.clone();
                if candidates.next().is_some() {
                    return Err("Ambiguous name. Use the take ID.".into());
                }
                self.library.reset_filters();
                self.select_take(take);
            }
            "studio.select" => self.remote_select(params, home)?,
            "studio.cue" | "studio.waveform" => {
                let file = params["file"].as_str().ok_or("Expected a file ID")?;
                let rows = self.takes.get(&self.active).ok_or("Choose a take first")?;
                let (index, row) = rows
                    .iter()
                    .enumerate()
                    .find(|(i, row)| self.file_id(*i, row) == file)
                    .ok_or("File ID is not in the current take")?;
                let path = allowed(home, row)?;
                if id == "studio.waveform" {
                    // Match the bounded background reader in studio/waves.rs.
                    if rows.iter().take(index).filter(|r| r.unavailable.is_none() && r.path.is_some()).count() >= 128 {
                        return Err("Waveforms are limited to the first 128 available files per take".into());
                    }
                    // The native browser owns its preview. Harvest the MCP envelope
                    // here even if the old take drawer has never been drawn.
                    self.waves
                        .update(None, rows.iter().filter(|r| r.unavailable.is_none()).filter_map(|r| r.path.as_ref()));
                    let peaks = self.waves.get(&path);
                    if peaks.is_some_and(|points| points.is_empty()) {
                        return Err("Waveform unavailable for this file".into());
                    }
                    return Ok(
                        json!({"file":file,"duration_seconds":row.seconds,"waveform":peaks,"waveform_pending":peaks.is_none()}),
                    );
                }
                let seconds = params
                    .get("seconds")
                    .map_or(Some(0.), Value::as_f64)
                    .filter(|s| (0.0..row.seconds).contains(s))
                    .ok_or("Cue position must be inside the file")?;
                self.seek_from = seconds;
                self.cue = Some(Some(path));
            }
            "studio.import" => {
                if params.get("start").is_some_and(|s| s.as_f64().is_none_or(|b| !(0.0..=10_000_000.).contains(&b))) {
                    return Err("Choose a valid import beat".into());
                }
                let provided = params["review"].as_str().ok_or("Review the selected files before importing")?;
                let binding = self.review_binding().ok_or("No reviewed selection")?;
                if !self.take_review.as_ref().is_some_and(|(key, prior)| key == provided && *prior == binding) {
                    return Err("Selection changed. Review the current take again.".into());
                }
                self.take_review = None;
                let rows = self.takes.get_mut(&self.active).ok_or("Unknown take")?;
                for row in rows.iter().filter(|r| r.selected) {
                    allowed(home, row)?;
                }
                self.take_import = Some(import(rows, self.active.full_mix)?);
                self.cue = Some(None);
                for row in rows {
                    row.selected = false;
                }
            }
            _ => return Err("Unknown Studio command".into()),
        }
        self.take_state()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    struct Fixture {
        home: PathBuf,
        studio: Studio,
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.home);
        }
    }

    impl Fixture {
        fn new() -> Self {
            let home = std::env::temp_dir().join(format!("studio-remote-{}", token().unwrap()));
            fs::create_dir(&home).unwrap();
            let folder = home.join("Music/Pressure/Local");
            fs::create_dir_all(&folder).unwrap();
            let mut files = Vec::new();
            for (take, file, full) in
                [("A", "bass.wav", false), ("A", "drums.wav", false), ("B", "song.wav", true), ("B", "other.wav", true)]
            {
                let path = folder.join(file);
                suhina_test_support::write_wav(&path, 48000, 1, suhina_test_support::WavFormat::Int16, &[0.25; 1024]);
                let meta = path.metadata().unwrap();
                let modified = meta.modified().unwrap().duration_since(SystemTime::UNIX_EPOCH).unwrap();
                files.push(json!({"take":take,"path":path,"full_mix":full,"source":"Local","codec":"WAV",
                    "sample_rate":48000,"duration_seconds":3.5,"missing":false,"bytes":meta.len(),
                    "modified_secs":modified.as_secs(),"modified_nanos":modified.subsec_nanos()}));
            }
            let mut studio = Studio::default();
            studio.set_destination(Some((7, 99)), "Test project");
            studio.receive(&json!({"ok":true,"files":files}));
            Self { home, studio }
        }

        fn run(&mut self, id: &str, params: Value) -> Result<Value, String> {
            self.studio.take_command_at(id, &params, &self.home)
        }
    }

    #[test]
    fn opaque_selection_seek_stop_and_single_use_import() {
        let mut f = Fixture::new();
        f.studio.notice = format!("Could not decode {}", f.home.display());
        let state = f.run("studio.state", json!({})).unwrap();
        assert!(!state.to_string().contains("studio-remote-"));
        assert_eq!(state["files"][0]["sample_rate"], 48000);
        let file = &state["files"][0]["id"];
        assert!(f.run("studio.cue", json!({"file":file,"seconds":3.5})).is_err());
        assert!(f.run("studio.cue", json!({"file":file,"seconds":-0.1})).is_err());
        assert!(f.run("studio.cue", json!({"file":file,"path":f.home})).is_err());
        f.run("studio.cue", json!({"file":file,"seconds":1.25})).unwrap();
        assert_eq!(f.studio.seek_from, 1.25);
        assert_eq!(f.studio.cue.take(), Some(Some(f.home.join("Music/Pressure/Local/bass.wav"))));
        f.run("studio.stop", json!({})).unwrap();
        assert_eq!(f.studio.cue.take(), Some(None));
        f.run("studio.waveform", json!({"file":file})).unwrap();
        f.studio.waves.drain_test();
        let wave = f.run("studio.waveform", json!({"file":file})).unwrap();
        assert_eq!(wave["waveform_pending"], false);
        assert_eq!(wave["waveform"].as_array().unwrap().len(), 768);
        let selection = f.run("studio.select", json!({"files":[file]})).unwrap();
        assert_eq!(selection["selected_count"], 1);
        let params = json!({"review":selection["review"]});
        f.run("studio.import", params.clone()).unwrap();
        assert_eq!(f.studio.take_import.take().unwrap().0.len(), 1);
        assert!(f.run("studio.import", params).is_err());
    }

    #[test]
    fn stale_review_cannot_follow_a_selection_take_tab_or_file_change() {
        let mut f = Fixture::new();
        let state = f.run("studio.select", json!({"all":true})).unwrap();
        let old = json!({"review":state["review"]});
        let id = &state["selected"][0];
        assert!(f.run("studio.select", json!({"files":[id,id]})).is_err());
        assert_eq!(f.run("studio.state", json!({})).unwrap()["selected_count"], 2);
        f.run("studio.select", json!({"all":false})).unwrap();
        f.run("studio.select", json!({"all":true})).unwrap();
        assert!(f.run("studio.import", old.clone()).is_err());
        let mix = f.run("studio.take", json!({"take":"B"})).unwrap();
        assert!(f.run("studio.cue", json!({"file":id})).is_err());
        assert!(f.run("studio.select", json!({"all":true})).is_err());
        assert!(f.run("studio.select", json!({"files":[mix["files"][0]["id"],mix["files"][1]["id"]]})).is_err());
        f.run("studio.take", json!({"take":state["take"]})).unwrap();
        let review = f.run("studio.select", json!({"all":true})).unwrap()["review"].clone();
        f.studio.set_destination(Some((7, 100)), "New session");
        f.run("studio.select", json!({"all":true})).unwrap();
        assert!(f.run("studio.import", json!({"review":review})).is_err());
        let selected = f.run("studio.state", json!({})).unwrap();
        fs::write(f.home.join("Music/Pressure/Local/bass.wav"), b"changed").unwrap();
        assert!(f.run("studio.import", json!({"review":selected["review"]})).is_err());
        assert!(f.studio.take_import.is_none());
        let refresh = f.run("studio.refresh", json!({})).unwrap();
        assert_eq!(refresh["pending"], true);
        assert_eq!(refresh["files"], json!([]));
    }

    #[test]
    fn disallows_external_files_and_preview_scenes() {
        let mut f = Fixture::new();
        let state = f.run("studio.state", json!({})).unwrap();
        let id = &state["files"][0]["id"];
        let outside = f.home.join("another-user");
        for command in ["studio.cue", "studio.waveform"] {
            assert!(f.studio.take_command_at(command, &json!({"file":id}), &outside).is_err());
        }
        assert!(f.studio.take_command_at("studio.select", &json!({"all":true}), &outside).is_err());
        f.studio.preview_stems();
        assert!(f.run("studio.refresh", json!({})).is_err());
        assert!(f.run("studio.state", json!({})).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_cache_root_is_rejected_even_with_unchanged_stamps() {
        let mut f = Fixture::new();
        let folder = f.home.join("Music/Pressure/Local");
        let other = f.home.join("elsewhere");
        fs::rename(&folder, &other).unwrap();
        std::os::unix::fs::symlink(other, folder).unwrap();
        assert!(f.run("studio.select", json!({"all":true})).is_err());
    }
}
