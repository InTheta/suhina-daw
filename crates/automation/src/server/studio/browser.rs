// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Browsing accepts filters only. Collection resolves the entire selection under the
//! attached editor's current read grants before handing anything to the asynchronous worker.
use super::{Value, Workspace};
use std::path::Path;

pub(super) fn local_audio(path: &Path) -> bool {
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        let Some(Component::Prefix(prefix)) = path.components().next() else { return false };
        if !matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
            || path.components().any(|c| matches!(c,Component::Normal(part) if part.to_string_lossy().contains(':')))
        {
            return false;
        }
    }
    path.is_absolute()
        && path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("wav") || ext.eq_ignore_ascii_case("mp3"))
}

fn safe_component(name: &str) -> bool {
    let base = name.split('.').next().unwrap_or_default().trim_end().to_ascii_uppercase();
    let device = matches!(base.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
        || base
            .strip_prefix("COM")
            .or_else(|| base.strip_prefix("LPT"))
            .is_some_and(|n| matches!(n, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"));
    !device
        && !name.is_empty()
        && name.len() <= 255
        && name.trim() == name
        && !name.ends_with('.')
        && !name.contains(char::is_control)
        && !name.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|'])
}

fn collection_name(name: &str) -> bool {
    name.is_empty() || (safe_component(name) && name.chars().count() <= 80)
}

pub(super) fn valid(id: &str, p: &Value) -> bool {
    let Some(fields) = p.as_object() else { return false };
    match id {
        "studio.browse" => fields.iter().all(|(key, v)| match key.as_str() {
            "kind" => matches!(v.as_str(), Some("all" | "stems" | "tracks")),
            "source" => matches!(v.as_str(), Some("all" | "Suno" | "Lyria" | "Local")),
            "query" => v.as_str().is_some_and(|s| s.chars().count() <= 200 && !s.contains(char::is_control)),
            _ => false,
        }),
        "studio.collect" => {
            fields.keys().all(|k| matches!(k.as_str(), "kind" | "name" | "paths"))
                && matches!(p["kind"].as_str(), Some("stems" | "tracks"))
                && fields.get("name").is_none_or(|v| v.as_str().is_some_and(collection_name))
                && p["paths"].as_array().is_some_and(|a| {
                    (1..=64).contains(&a.len())
                        && a.iter().all(|v| v.as_str().is_some_and(|s| local_audio(Path::new(s))))
                })
        }
        _ => false,
    }
}

/// Shared read-root and size checks for local collections and reference masters.
pub(super) fn resolve_audio(workspace: &Workspace, raw: &str) -> Result<std::path::PathBuf, String> {
    if !local_audio(Path::new(raw)) {
        return Err("Choose an absolute local WAV or MP3 path".into());
    }
    let path = workspace.readable(raw)?;
    if !local_audio(&path) {
        return Err("Each selected file must resolve to a local WAV or MP3".into());
    }
    let meta = Path::new(raw).symlink_metadata().map_err(|_| "File unavailable. Review the selection again.")?;
    if !meta.is_file() || !(45..=400_000_000).contains(&meta.len()) {
        return Err("Choose regular audio files up to 400 MB each.".into());
    }
    Ok(path)
}

pub(super) fn resolve(workspace: &Workspace, paths: &Value) -> Result<Value, String> {
    let mut checked = Vec::new();
    let mut names = std::collections::HashSet::new();
    for raw in paths.as_array().ok_or("Choose local files")? {
        let raw = raw.as_str().ok_or("Expected an absolute path")?;
        let path = resolve_audio(workspace, raw)?;
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|s| safe_component(s))
            .ok_or("Choose valid local filenames.")?;
        if !names.insert(name.to_lowercase()) {
            return Err("Choose each file once and use distinct filenames.".into());
        }
        checked.push(Value::String(path.to_str().ok_or("A selected path cannot be represented as text")?.to_owned()));
    }
    Ok(Value::Array(checked))
}

#[cfg(test)]
mod tests {
    use super::super::{Projects, RunParams, Session, StudioHost, commands, dispatch};
    use super::*;
    use serde_json::json;
    use std::fs;

    #[test]
    fn browsing_filters_and_collection_fields_are_separate() {
        let inventory = commands();
        for id in ["studio.collect", "studio.browse"] {
            let spec = inventory.iter().find(|row| row["id"] == id).unwrap();
            assert_eq!(spec["params"]["additionalProperties"], false);
        }
        assert!(valid("studio.browse", &json!({})));
        assert!(valid("studio.browse", &json!({"source":"Local","kind":"tracks","query":"Piano"})));
        for bad in
            [json!({"query":"x".repeat(201)}), json!({"kind":"songs"}), json!({"source":"local"}), json!({"paths":[]})]
        {
            assert!(!valid("studio.browse", &bad));
        }
        for bad in ["..", "../out", "aux.foo", "lpt4", "name.", " other", "C:foo", "name?"] {
            assert!(!collection_name(bad));
        }
        let path = std::env::temp_dir().join("Drums.wav");
        assert!(valid("studio.collect", &json!({"kind":"stems","name":"Bass · 01","paths":[path]})));
        assert!(!valid("studio.collect", &json!({"kind":"stems","paths":vec![&path;65]})));
        assert!(!valid("studio.collect", &json!({"kind":"tracks","paths":["relative.mp3"]})));
        assert!(!valid("studio.collect", &json!({"kind":"all","paths":[path]})));
        assert!(!valid("studio.collect", &json!({"kind":"tracks","paths":[path],"destination":"elsewhere"})));
    }

    #[test]
    fn collection_resolves_all_files_under_the_active_read_grant_before_dispatch() {
        struct Editor(Projects, usize);
        impl StudioHost for Editor {
            fn projects_mut(&mut self) -> &mut Projects {
                &mut self.0
            }
            fn studio_enabled(&self) -> bool {
                true
            }
            fn studio_command(&mut self, _: Option<u32>, id: &str, p: &Value) -> Result<Value, String> {
                assert_eq!(id, "studio.collect");
                self.1 += 1;
                Ok(p.clone())
            }
        }
        let root = std::env::temp_dir().join(format!("studio-collect-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let folder = root.join("project");
        fs::create_dir(&folder).unwrap();
        let wav = folder.join("bass.WAV");
        let mp3 = folder.join("vocal.mp3");
        let outside = root.join("outside.wav");
        for path in [&wav, &mp3, &outside] {
            fs::write(path, [0; 128]).unwrap();
        }
        fs::create_dir(folder.join("alternate")).unwrap();
        let duplicate = folder.join("alternate/Bass.wav");
        fs::write(&duplicate, [0; 128]).unwrap();
        let mut session = Session::new(suhina_session::blank_project());
        session.save(&folder.join("set.suhina"), false).unwrap();
        let mut editor = Editor(Projects::new(), 0);
        let project = editor.0.add(session, None).unwrap().0;
        editor.0.set_mcp_write_folders(false, std::slice::from_ref(&root));
        let action = |project, paths: Value| RunParams {
            project,
            expected_target: None,
            id: "studio.collect".into(),
            params: Some(json!({"kind":"stems","name":"Take","paths":paths})),
        };
        assert!(dispatch(&mut editor, action(None, json!([wav]))).is_err());
        for paths in [
            json!([wav, outside]),
            json!([wav, duplicate]),
            json!([wav, folder.join("missing.wav")]),
            json!([wav, wav]),
            json!([wav, folder.join("set.suhina")]),
        ] {
            assert!(dispatch(&mut editor, action(Some(project), paths)).is_err());
        }
        #[cfg(unix)]
        {
            let link = folder.join("link.wav");
            std::os::unix::fs::symlink(&outside, &link).unwrap();
            assert!(dispatch(&mut editor, action(Some(project), json!([wav, link]))).is_err());
        }
        assert_eq!(editor.1, 0);
        let result = dispatch(&mut editor, action(Some(project), json!([mp3, wav]))).unwrap();
        assert_eq!(
            result,
            json!({"kind":"stems","name":"Take","paths":[mp3.canonicalize().unwrap(),wav.canonicalize().unwrap()]})
        );
        assert_eq!(editor.1, 1);
        editor.0.add(Session::new(suhina_session::blank_project()), None).unwrap();
        assert!(dispatch(&mut editor, action(Some(project), json!([wav]))).is_err());
        assert_eq!(editor.1, 1);
        drop(editor);
        fs::remove_dir_all(root).unwrap();
    }
}
