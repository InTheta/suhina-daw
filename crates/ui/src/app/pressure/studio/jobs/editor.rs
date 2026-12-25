// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later
//! Editor state shared by the detail panel, Browser actions and attached clients.
use super::*;

mod settings;

#[derive(Default)]
pub(super) struct Editor {
    custom: bool,
    settings: Value,
    operation: String,
    source: String,
    source_name: String,
    references: String,
    advanced: bool,
}

impl Editor {
    fn request(&self) -> Value {
        let mut settings = if self.settings.is_object() { self.settings.clone() } else { json!({}) };
        let mut request = json!({"provider":"suno","mode":if self.custom{"custom"}else{"simple"}});
        if !self.operation.is_empty() {
            request["operation"] = json!(self.operation);
            request["audio_id"] = json!(self.source);
        } else if let Some(o) = settings.as_object_mut() {
            if self.custom {
                o.remove("description");
                o.remove("reference_audio_ids");
            } else {
                for key in ["lyrics", "style", "title", "negative_style"] {
                    o.remove(key);
                }
                let ids: Vec<_> = self.references.split(',').map(str::trim).filter(|s| !s.is_empty()).collect();
                if !ids.is_empty() {
                    o.insert("reference_audio_ids".into(), json!(ids));
                }
            }
        }
        request["suno"] = settings;
        request
    }
}

impl Studio {
    pub(super) fn editor_request(&self) -> Value {
        if self.jobs.suno { self.jobs.editor.request() } else { json!({"provider":"lyria","prompt":self.prompt}) }
    }
    pub(super) fn matches_editor(&self, j: &Value) -> bool {
        if j["paid"] == false {
            return true;
        }
        if j["suno"].is_object() {
            let request = self.editor_request();
            return ["suno", "provider", "audio_id", "operation", "mode"].iter().all(|&key| j[key] == request[key]);
        }
        let Some(prompt) = j["prompt"].as_str().filter(|s| !s.trim().is_empty()) else { return false };
        if self.jobs.suno {
            j["provider"] == "suno" && self.jobs.editor.request()["suno"] == json!({"description":prompt})
        } else {
            j["provider"] == "lyria" && prompt == self.prompt
        }
    }

    pub(super) fn edit_draft(&mut self, p: &Value, preset: bool) -> Result<(), String> {
        match p["provider"].as_str() {
            Some("lyria") => {
                if !preset {
                    self.prompt = p["prompt"].as_str().ok_or("Expected a Lyria prompt")?.into();
                }
                self.jobs.suno = false;
            }
            Some("suno") => {
                let previous = &self.jobs.editor;
                let mut settings = if p["suno"].is_object() {
                    if p["prompt"].is_string() {
                        return Err("Use either a prompt or Suno settings".into());
                    }
                    p["suno"].clone()
                } else {
                    json!({"description":p["prompt"].as_str().ok_or("Expected Suno settings")?})
                };
                let operation = p["operation"].as_str().filter(|op| *op != "create").unwrap_or_default();
                if !matches!(operation, "" | "cover" | "extend" | "split") {
                    return Err("Unknown Suno operation".into());
                }
                if operation.is_empty() && p["audio_id"].is_string() {
                    return Err("Use reference_audio_ids for Create".into());
                }
                let mut source = p["audio_id"].as_str().unwrap_or_default().to_owned();
                if preset {
                    if operation == previous.operation {
                        source.clone_from(&previous.source);
                        for key in ["description", "title", "lyrics", "continue_at", "midi_upload_id"] {
                            if let Some(value) = previous.settings.get(key) {
                                settings[key] = value.clone();
                            }
                        }
                    } else if !operation.is_empty() {
                        return Err("Open the matching operation on a song before loading this preset".into());
                    }
                }
                let custom = match p["mode"].as_str() {
                    Some("custom") => true,
                    Some("simple") => false,
                    _ => {
                        !operation.is_empty()
                            || ["title", "lyrics", "style", "negative_style"]
                                .iter()
                                .any(|&key| settings.get(key).is_some())
                    }
                };
                if operation.is_empty()
                    && ((custom && settings.get("description").is_some() && !preset)
                        || (!custom
                            && !preset
                            && ["lyrics", "style", "title", "negative_style"]
                                .iter()
                                .any(|&k| settings.get(k).is_some()))
                        || (custom && settings.get("reference_audio_ids").is_some()))
                {
                    return Err("Keep Simple descriptions and references separate from Custom settings".into());
                }
                let refs = settings.as_object_mut().and_then(|o| o.remove("reference_audio_ids"));
                let references = if preset {
                    previous.references.clone()
                } else if let Some(value) = refs {
                    value
                        .as_array()
                        .ok_or("Expected reference IDs")?
                        .iter()
                        .map(|v| v.as_str().filter(|s| !s.is_empty() && !s.contains(',')).ok_or("Invalid reference ID"))
                        .collect::<Result<Vec<_>, _>>()?
                        .join(", ")
                } else {
                    String::new()
                };
                self.jobs.editor = Editor {
                    custom,
                    operation: operation.into(),
                    source,
                    settings,
                    references,
                    advanced: previous.advanced,
                    ..Editor::default()
                };
                self.jobs.suno = true;
            }
            _ => return Err("Choose Suno or Lyria".into()),
        }
        self.invalidate_job();
        self.status = "Draft updated locally.".into();
        Ok(())
    }

    pub(in crate::app) fn create_from_browser(&mut self, id: &str, title: &str, action: &str) -> Result<(), String> {
        if self.destination.is_none()
            || self.take_preview
            || self.jobs.busy()
            || self.pending.is_some()
            || self.jobs.current.as_ref().is_some_and(|j| matches!(j["state"].as_str(), Some("running" | "unknown")))
        {
            return Err("Select a live project and finish the current operation first".into());
        }
        if id.is_empty() || id.len() > 128 || !id.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
        {
            return Err("Invalid source ID".into());
        }
        let mut request = json!({"provider":"suno","audio_id":id});
        match action {
            "download" | "wav" | "mp3" => {
                if action != "download" {
                    request["format"] = json!(action);
                }
                return self.draft_job(&request);
            }
            "create" => request = json!({"provider":"suno","suno":{"reference_audio_ids":[id]}}),
            "extend" | "cover" | "split" => {
                request["operation"] = json!(action);
                request["suno"] = match action {
                    "split" => json!({"mode":"two"}),
                    "extend" => json!({"continue_at":0.4}),
                    _ => json!({}),
                };
            }
            _ => return Err("Unknown song action".into()),
        }
        self.edit_draft(&request, false)?;
        self.jobs.editor.source_name = title.chars().take(160).collect();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cached_capabilities_block_unsupported_settings_without_blocking_local_edits() {
        let mut s = Studio::default();
        s.jobs.account = json!({"features":["generate.simple"],"tools":["audio-create"],"allowed_models":["default"]});
        s.edit_draft(&json!({"provider":"suno","suno":{"description":"text","controls":{"variety":0}}}), false)
            .unwrap();
        assert!(s.unsupported().is_none());
        s.jobs.editor.settings["controls"]["weirdness"] = json!(0);
        assert!(s.unsupported().is_some());
        s.jobs.account["features"] = json!(["generate.simple", "controls.advanced"]);
        assert!(s.unsupported().is_none());
        s.jobs.editor.settings["model"] = json!("invalid");
        assert!(s.unsupported().is_some());
    }
    #[test]
    fn legacy_prompt_is_bound_to_only_the_simple_description() {
        let mut s = Studio::default();
        s.draft_job(&json!({"provider":"suno","prompt":"example"})).unwrap();
        let j = s.jobs.current.clone().unwrap();
        assert!(s.matches_editor(&j));
        s.jobs.editor.settings["duration"] = json!(15);
        assert!(!s.matches_editor(&j));
    }
    #[test]
    fn preset_retains_content_and_unset_differs_from_zero() {
        let mut s = Studio::default();
        s.edit_draft(&json!({"provider":"suno","suno":{"lyrics":"text","title":"name","style":"old"}}), false).unwrap();
        s.edit_draft(&json!({"provider":"suno","mode":"custom","suno":{"style":"new","controls":{"variety":0}}}), true)
            .unwrap();
        assert_eq!(
            s.editor_request()["suno"],
            json!({"title":"name","lyrics":"text","style":"new","controls":{"variety":0}})
        );
        assert!(
            s.edit_draft(&json!({"provider":"suno","suno":{"lyrics":"text","description":"mixed"}}), false).is_err()
        );
    }

    #[test]
    fn changes_to_workspace_or_source_block_submission() {
        let mut s = Studio::default();
        s.set_destination(Some((1, 1)), "Project");
        s.create_from_browser("song-1", "One", "extend").unwrap();
        let p = s.editor_request();
        assert_eq!(p["operation"], "extend");
        assert_eq!(p["audio_id"], "song-1");
        s.draft_job(&p).unwrap();
        let mut j = s.jobs.current.clone().unwrap();
        j["accept_cost"] = json!(true);
        s.change_job("studio.generationConfirm", &j).unwrap();
        s.jobs.editor.settings["workspace_id"] = json!("workspace-2");
        assert!(s.change_job("studio.generationSubmit", &j).is_err());
        s.create_from_browser("song-2", "Two", "create").unwrap();
        assert!(s.jobs.current.is_none());
        assert_eq!(s.editor_request()["suno"]["reference_audio_ids"], json!(["song-2"]));
        assert!(!s.jobs.busy());
    }
}
