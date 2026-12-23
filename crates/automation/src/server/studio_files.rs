// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Studio-only tab operations, called in the same editor job as the target check.
//! Stock attached project_open and project.close retain their existing policy.
use super::{Files, ProjectId, Projects, Value, json};
use std::path::Path;

pub(super) fn commands() -> Vec<Value> {
    [
        ("studio.open", "Open an existing .suhina file in a new active tab", "path", "Absolute path within the editor's permitted roots"),
        ("studio.close", "Close the active saved, stopped, clean tab with no undo or redo history", "source", "Exact source from the active project.info"),
    ].into_iter().map(|(id,label,key,description)|json!({
        "id":id,"label":label,"target":"projects","effect":"change",
        "params":{"type":"object","properties":{(key):{"type":"string","description":description},
            "expected_target":{"type":"object","description":"Required whenever a tab is active. Use the latest active project.list ID and project.info values.",
            "properties":{"project":{"type":"integer"},"identity":{"type":"integer","description":"project_id"},
                "source":{"type":["string","null"]},"editor":{"type":"string","description":"editor_instance"}},
            "required":["project","identity","source","editor"],"additionalProperties":false}},
            "required":if id=="studio.close" {vec![key,"expected_target"]}else{vec![key]},"additionalProperties":false}
    })).collect()
}

// Agent-opened sessions do not inherit desktop-wide disk access. Resolve only
// referenced audio under the same three local roots as the Studio take picker.
fn studio_library(home: &Path) -> suhina_media::Trusted {
    let mut library = suhina_media::Trusted::default();
    if !suhina_media::on_local_disk(home) {
        return library;
    }
    let Ok(base) = home.canonicalize() else { return library };
    for kind in ["Suno", "Lyria", "Local"] {
        let relative = Path::new("Music").join("Pressure").join(kind);
        let folder = home.join(&relative);
        if let Ok(real) = folder.canonicalize()
            && real == base.join(relative)
        {
            library.folders.extend([folder, real]);
        }
    }
    library
}

pub(super) fn run(
    projects: &mut Projects,
    project: Option<ProjectId>,
    id: &str,
    params: &Value,
) -> Result<Value, String> {
    if projects.active() != project || (project.is_none() && !projects.is_empty()) {
        return Err("Active project changed. Read project.list again.".into());
    }
    if let Some(active) = project {
        let session = projects.get(active).ok_or("Project closed")?;
        if session.is_recording()
            || session.records_arrangement()
            || session.player().is_some_and(|p| p.monitor().running())
        {
            return Err("Stop playback and finish recording before changing tabs.".into());
        }
    }
    let args = params.as_object().filter(|p| p.len() == 1).ok_or("Expected one project path")?;
    match id {
        "studio.open" => {
            let raw = args.get("path").and_then(Value::as_str).ok_or("Missing path")?;
            if !Path::new(raw).is_absolute() {
                return Err("Use an absolute project path".into());
            }
            let workspace = Files::PerProject.workspace(projects, project);
            let path = workspace.readable(raw)?;
            if !path.extension().is_some_and(|e| e.eq_ignore_ascii_case("suhina")) {
                return Err("Only native .suhina projects can be opened here".into());
            }
            // The new tab's parent becomes an attached write root when project
            // writes are enabled. A library read grant alone must not add one.
            if projects.mcp_write_folders().0 {
                workspace.writable_folder(path.parent().ok_or("Missing project folder")?)?;
            }
            if projects
                .ids()
                .into_iter()
                .filter_map(|id| projects.get(id)?.source())
                .any(|source| source.canonicalize().is_ok_and(|p| p == path))
            {
                return Err("Already open. Use project.switch with its existing tab.".into());
            }
            // Desktop Projects::open_path grants local disk audio for files
            // opened by the person. Agent opens inherit only the checked folder
            // and visible library roots, even for absolute paths in the project.
            let folder = path.parent().ok_or("Missing project folder")?;
            let mut folders: Vec<_> = projects.file_library_mut().folders().into_iter().map(|f| f.path).collect();
            folders.push(folder.to_path_buf());
            let mut trusted = suhina_media::Trusted { folders, ..Default::default() };
            let (mut session, mut warnings) = suhina_session::Session::open_with_base(&path, projects.library_base())?;
            if let Some(home) = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")) {
                let library = studio_library(Path::new(&home));
                for missing in suhina_media::missing_audio_trusted(session.project(), folder, &trusted) {
                    if let Some(audio) =
                        suhina_media::locate(&missing.file, missing.last_path.to_str(), folder, &library)
                        && audio
                            .extension()
                            .and_then(|e| e.to_str())
                            .is_some_and(|e| e.eq_ignore_ascii_case("wav") || e.eq_ignore_ascii_case("mp3"))
                    {
                        trusted.files.insert(audio);
                    }
                }
            }
            session.set_trusted(trusted);
            let decoded = suhina_media::decode_project_audio_found(session.project(), folder, session.trusted());
            warnings.extend(decoded.warnings);
            session.set_audio_found(decoded.pool, decoded.found);
            let opened = projects.add(session, None)?;
            Ok(json!({"opened":opened.0,"active":opened.0,"source":path,"warnings":warnings}))
        }
        "studio.close" => {
            let active = project.ok_or("No active tab")?;
            if projects.len() <= 1 {
                return Err("Leave at least one tab open.".into());
            }
            let session = projects.get(active).ok_or("Project closed")?;
            let source = session.source().ok_or("An unsaved tab must be closed in the editor.")?;
            let expected = args.get("source").and_then(Value::as_str).ok_or("Confirm the current project source")?;
            if source.to_str() != Some(expected)
                || !source.is_file()
                || !source.extension().is_some_and(|e| e.eq_ignore_ascii_case("suhina"))
            {
                return Err("Confirm an existing saved native project using project.info.source.".into());
            }
            if session.has_unsaved_changes() || session.can_undo() || session.can_redo() {
                return Err("Close this project in the editor to review edits and undo history.".into());
            }
            // An editor inside a running plug-in can have changes that have not
            // yet reached the session. Only the window can do its async leave check.
            if !session.loaded_plugins().is_empty() || !session.ara_tracks().is_empty() {
                return Err("Close this project in the editor to verify hosted plug-in changes.".into());
            }
            projects.execute("project.close", &json!({"project":active.0})).map_err(String::from)
        }
        _ => Err("Unknown Studio project action".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, path::PathBuf};
    use suhina_session::{Session, blank_project};

    #[test]
    fn studio_audio_resolves_from_a_saved_relative_reference_without_granting_other_music() {
        let root = std::env::temp_dir().join(format!("studio-library-{}", std::process::id()));
        let folder = root.join("Projects");
        let cache = root.join("Music/Pressure/Suno");
        fs::create_dir_all(&folder).unwrap();
        fs::create_dir_all(&cache).unwrap();
        fs::write(cache.join("bass.wav"), []).unwrap();
        fs::write(root.join("Music/other.wav"), []).unwrap();
        let library = studio_library(&root);
        let dir = folder.canonicalize().unwrap();
        assert!(suhina_media::locate("../Music/Pressure/Suno/bass.wav", None, &dir, &library).is_some());
        assert!(suhina_media::locate("../Music/other.wav", None, &dir, &library).is_none());
        assert!(!library.local);
        fs::remove_dir_all(root).unwrap();
    }

    fn fixture(name: &str) -> (Projects, ProjectId, PathBuf) {
        let root = std::env::temp_dir().join(format!("suhina-studio-tabs-{name}-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let mut first = Session::new(blank_project());
        first.save(&root.join("first.suhina"), false).unwrap();
        let mut projects = Projects::new();
        let id = projects.add(first, None).unwrap();
        (projects, id, root)
    }

    #[test]
    fn only_active_saved_tabs_without_history_can_close() {
        let (mut projects, first, root) = fixture("close");
        let first_args = json!({"source":root.join("first.suhina")});
        assert!(run(&mut projects, Some(first), "studio.close", &first_args).is_err());
        let second = projects.add(Session::new(blank_project()), None).unwrap();
        assert!(run(&mut projects, Some(first), "studio.close", &first_args).is_err());
        assert!(run(&mut projects, Some(second), "studio.close", &first_args).is_err());
        let path = root.join("second.suhina");
        let args = json!({"source":path});
        let save = |projects: &mut Projects| {
            projects.get_mut(second).unwrap().save(&path, false).unwrap();
        };
        save(&mut projects);
        assert!(run(&mut projects, Some(second), "studio.close", &first_args).is_err());
        projects.execute("track.add", &json!({"kind":"audio"})).unwrap();
        assert!(run(&mut projects, Some(second), "studio.close", &args).is_err());
        save(&mut projects);
        assert!(projects.get(second).unwrap().can_undo());
        assert!(run(&mut projects, Some(second), "studio.close", &args).is_err());
        assert_eq!(projects.len(), 2);
        drop(projects);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn confined_open_and_close_preserve_the_original_tab() {
        let (mut projects, first, root) = fixture("open");
        let path = root.join("second.suhina");
        Session::new(blank_project()).save(&path, false).unwrap();
        let args = json!({"path":path});
        projects.read_local_audio(true);
        let reply = run(&mut projects, Some(first), "studio.open", &args).unwrap();
        let second = projects.active().unwrap();
        assert_ne!(first, second);
        assert!(!projects.get(second).unwrap().trusted().local);
        assert!(run(&mut projects, Some(second), "studio.open", &args).is_err());
        let close = json!({"source":reply["source"]});
        run(&mut projects, Some(second), "studio.close", &close).unwrap();
        assert_eq!(projects.ids(), vec![first]);
        assert_eq!(projects.active(), Some(first));
        drop(projects);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn opening_a_library_file_must_not_create_a_new_write_grant() {
        let (mut projects, first, root) = fixture("grant");
        let library = root.with_extension("library");
        fs::create_dir(&library).unwrap();
        let path = library.join("song.suhina");
        Session::new(blank_project()).save(&path, false).unwrap();
        let args = json!({"path":path});
        assert!(run(&mut projects, Some(first), "studio.open", &args).is_err());
        projects.file_library_mut().add_folder(&library).unwrap();
        assert!(run(&mut projects, Some(first), "studio.open", &args).is_err());
        projects.set_mcp_write_folders(false, &[]);
        assert!(run(&mut projects, Some(first), "studio.open", &args).is_ok());
        assert_eq!(projects.len(), 2);
        drop(projects);
        fs::remove_dir_all(library).unwrap();
        fs::remove_dir_all(root).unwrap();
    }
}
