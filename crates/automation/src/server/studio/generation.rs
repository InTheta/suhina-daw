// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Only the approved desktop command queue can reach these actions. The app owns the
//! reviewed job state, cost decision and transition checks. This layer validates wire data.
use super::{Value, json};

mod browser;
pub(super) fn handles(id: &str) -> bool {
    id.starts_with("studio.generation")
        || id.starts_with("studio.browser.")
        || matches!(
            id,
            "studio.saveDraft" | "studio.loadDraft" | "studio.savePreset" | "studio.loadPreset" | "studio.editDraft"
        )
}
const UUID_PATTERN: &str = "^[a-fA-F0-9]{8}-[a-fA-F0-9]{4}-[a-fA-F0-9]{4}-[a-fA-F0-9]{4}-[a-fA-F0-9]{12}$";

pub(super) fn commands() -> Vec<Value> {
    let uuid = json!({"type":"string","format":"uuid","pattern":UUID_PATTERN});
    let mut list = Vec::new();
    for (id, label, effect, properties, required) in [
        (
            "studio.generationDraft",
            "Review Suno song, remix (cover, extend, mashup), split, speech, sounds, video or WAV/MP3 upload, or Lyria. Local validation only.",
            "change",
            browser::draft_fields(),
            json!(["provider"]),
        ),
        (
            "studio.generationWrite",
            "Request one original lyrics or style suggestion from OpenRouter. Sends only the brief, costs credits. Read result in generationStatus and apply with editDraft.",
            "change",
            json!({"brief":{"type":"string","minLength":1,"maxLength":2000},"field":{"enum":["lyrics","style"]},"accept_cost":{"const":true}}),
            json!(["brief", "field", "accept_cost"]),
        ),
        (
            "studio.generationQuote",
            "Send the current video draft to Suno for a dry-run price. No render.",
            "change",
            json!({"id":uuid}),
            json!(["id"]),
        ),
        (
            "studio.generationConfirm",
            "Confirm a reviewed draft. Use accept_cost false for an authorized upload or unlocked recording and true only for an explicitly authorized paid prompt. No submission.",
            "change",
            json!({"id":uuid,"review":{"type":"string","pattern":"^[0-9a-f]{32}$"},"accept_cost":{"type":"boolean"}}),
            json!(["id", "review", "accept_cost"]),
        ),
        (
            "studio.generationSubmit",
            "Submit one confirmed job. This may incur charges. Check status after a timeout and never retry automatically.",
            "change",
            json!({"id":uuid}),
            json!(["id"]),
        ),
        (
            "studio.generationStatus",
            "Read connections (codes and repair instructions) and the current job or a job by ID. No ID reads cached status only. Set refresh with an ID to check submitted Suno results.",
            "read",
            json!({"id":uuid,"refresh":{"type":"boolean"}}),
            json!([]),
        ),
        (
            "studio.generationCancel",
            "Cancel a job locally. A provider may still process an already submitted request.",
            "change",
            json!({"id":uuid}),
            json!(["id"]),
        ),
        (
            "studio.generationList",
            "List recent local Studio jobs across the shared take library.",
            "read",
            json!({}),
            json!([]),
        ),
        (
            "studio.generationPreview",
            "Preview a completed job without importing it into the arrangement.",
            "transport",
            json!({"id":uuid}),
            json!(["id"]),
        ),
        (
            "studio.generationLibrary",
            "Use lyria_key to check local OpenRouter key presence only, check Suno status or costs, search songs, inspect existing stems or analysis, or load the latest local draft.",
            "change",
            browser::library(),
            json!(["action"]),
        ),
    ] {
        let mut schema =
            json!({"type":"object","properties":properties,"required":required,"additionalProperties":false});
        if id == "studio.generationDraft" {
            schema["oneOf"] = json!([
            {"required":["prompt"]},
            {"required":["suno"],"properties":{"provider":{"const":"suno"}}},
            {"required":["audio_id"],"not":{"required":["suno"]},"properties":{"provider":{"const":"suno"}}}
            ]);
        }
        list.push(json!({"id":id,"target":"project","effect":effect,"params":schema,
            "label":format!("{label} Use command_run with the active project ID in Arrangement or Generation.")}));
    }
    list.extend(browser::commands());
    list
}

fn uuid(v: &Value) -> bool {
    v.as_str().is_some_and(|s| {
        s.len() == 36
            && s.bytes().enumerate().all(
                |(i, b)| {
                    if matches!(i, 8 | 13 | 18 | 23) { b == b'-' } else { b.is_ascii_hexdigit() }
                },
            )
    })
}

pub(super) fn valid(id: &str, p: &Value) -> bool {
    let Some(map) = p.as_object() else { return false };
    let job = || map.len() == 1 && uuid(&p["id"]);
    match id {
        "studio.generationDraft" => browser::valid(id, p),
        "studio.generationWrite" => {
            map.len() == 3
                && matches!(p["field"].as_str(), Some("lyrics" | "style"))
                && p["brief"]
                    .as_str()
                    .is_some_and(|s| !s.trim().is_empty() && !s.contains('\0') && s.chars().count() <= 2000)
                && p["accept_cost"] == true
        }
        "studio.generationConfirm" => {
            map.len() == 3
                && uuid(&p["id"])
                && p["accept_cost"].is_boolean()
                && p["review"].as_str().is_some_and(|s| {
                    s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
                })
        }
        "studio.generationQuote"
        | "studio.generationSubmit"
        | "studio.generationCancel"
        | "studio.generationPreview" => job(),
        "studio.generationStatus" => {
            map.is_empty() || job() || (map.len() == 2 && uuid(&p["id"]) && p["refresh"].is_boolean())
        }
        "studio.generationList" => map.is_empty(),
        "studio.generationLibrary" => match p["action"].as_str() {
            Some("status" | "lyria_key" | "costs" | "video_models" | "draft") => map.len() == 1,
            Some("search" | "voices" | "models" | "workspaces") => browser::valid_library(p),
            Some("analysis") => map.len() == 2 && uuid(&p["audio_id"]),
            Some("stems") => map.len() == 3 && uuid(&p["audio_id"]) && uuid(&p["group_id"]),
            _ => false,
        },
        _ => browser::valid(id, p),
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Projects, RunParams, Session, StudioHost, dispatch};
    use super::*;
    const ID: &str = "12345678-1234-4321-8abc-0123456789ab";
    const REVIEW: &str = "0123456789abcdef0123456789abcdef";

    #[test]
    fn generation_discovery_and_dispatch_share_all_ten_ids() {
        struct Editor(Projects);
        impl StudioHost for Editor {
            fn studio_enabled(&self) -> bool {
                true
            }
            fn projects_mut(&mut self) -> &mut Projects {
                &mut self.0
            }
            fn studio_command(&mut self, project: Option<u32>, id: &str, params: &Value) -> Result<Value, String> {
                Ok(json!([project, id, params]))
            }
        }
        let mut editor = Editor(Projects::new());
        let project = editor.0.add(Session::new(suhina_session::blank_project()), None).unwrap().0;
        let inventory = super::super::commands();
        assert_eq!(
            inventory
                .iter()
                .filter(|row| row["id"].as_str().is_some_and(|id| id.starts_with("studio.generation")))
                .count(),
            10
        );
        for (id, params) in [
            ("studio.generationDraft", json!({"provider":"suno","audio_id":ID})),
            ("studio.generationDraft", json!({"provider":"suno","prompt":"Quiet piano"})),
            ("studio.generationDraft", json!({"provider":"lyria","prompt":"Quiet piano"})),
            ("studio.generationConfirm", json!({"id":ID,"review":REVIEW,"accept_cost":false})),
            ("studio.generationConfirm", json!({"id":ID,"review":REVIEW,"accept_cost":true})),
            ("studio.generationSubmit", json!({"id":ID})),
            ("studio.generationWrite", json!({"brief":"A walk home","field":"style","accept_cost":true})),
            ("studio.generationQuote", json!({"id":ID})),
            ("studio.generationStatus", json!({"id":ID,"refresh":true})),
            ("studio.generationStatus", json!({})),
            ("studio.generationStatus", json!({"id":ID})),
            ("studio.generationCancel", json!({"id":ID})),
            ("studio.generationList", json!({})),
            ("studio.generationPreview", json!({"id":ID})),
            ("studio.generationLibrary", json!({"action":"stems","audio_id":ID,"group_id":ID})),
        ] {
            let spec = inventory.iter().find(|row| row["id"] == id).unwrap();
            assert_eq!(spec["params"]["additionalProperties"], false);
            let action =
                |project| RunParams { project, id: id.to_owned(), params: Some(params.clone()), expected_target: None };
            assert!(dispatch(&mut editor, action(None)).is_err());
            assert_eq!(dispatch(&mut editor, action(Some(project))).unwrap(), json!([project, id, params]));
            let mut extra = params;
            extra["path"] = json!("somewhere.wav");
            assert!(!valid(id, &extra));
        }
    }

    #[test]
    fn media_requests_bind_sources_and_writing_consent() {
        for p in [
            json!({"operation":"speech","suno":{"script":"Hello","backing_music":false}}),
            json!({"operation":"sounds","suno":{"description":"wind","tempo":120}}),
            json!({"operation":"video","suno":{"prompt":"Fog","song_id":ID,"aspect":"9:16"}}),
            json!({"operation":"mashup","audio_id":ID,"suno":{"additional_audio_id":"abcdef01-1234-4321-8abc-0123456789ab"}}),
            json!({"operation":"upload","upload_path":"/music/local.wav","suno":{}}),
        ] {
            let mut p = p;
            p["provider"] = json!("suno");
            assert!(valid("studio.generationDraft", &p));
            if p["operation"] == "upload" {
                assert!(!valid("studio.saveDraft", &p));
            }
            p["upload_path"] = json!("");
            assert!(!valid("studio.generationDraft", &p));
        }
        assert!(!valid("studio.generationWrite", &json!({"field":"style","brief":"summer","accept_cost":false})));
        assert!(!valid("studio.generationStatus", &json!({"refresh":true})));
    }

    #[test]
    fn generation_rejects_cross_provider_parameters_and_implicit_cost_decisions() {
        for p in [
            json!({"provider":"suno","prompt":"Music","audio_id":ID}),
            json!({"provider":"lyria","audio_id":ID}),
            json!({"provider":"lyria","prompt":"  "}),
            json!({"provider":"lyria","prompt":"a".repeat(4001)}),
            json!({"provider":"suno","audio_id":"not-a-uuid"}),
        ] {
            assert!(!valid("studio.generationDraft", &p));
        }
        for p in [
            json!({"id":ID,"review":REVIEW}),
            json!({"id":ID,"review":REVIEW,"accept_cost":"true"}),
            json!({"id":ID,"review":"old","accept_cost":true}),
        ] {
            assert!(!valid("studio.generationConfirm", &p));
        }
        assert!(!valid("studio.generationSubmit", &json!({"id":ID,"accept_cost":true})));
        assert!(!valid("studio.generationLibrary", &json!({"action":"stems","audio_id":ID})));
        assert!(!valid("studio.generationLibrary", &json!({"action":"login"})));
        assert!(!valid("studio.generationLibrary", &json!({"action":"draft","query":"submit"})));
        assert!(valid("studio.generationLibrary", &json!({"action":"search","query":"Mélodie"})));
        assert!(valid("studio.generationLibrary", &json!({"action":"analysis","audio_id":ID})));
        for action in ["lyria_key", "status", "costs", "search", "draft"] {
            assert!(valid("studio.generationLibrary", &json!({"action":action})));
        }
        assert!(!valid("studio.generationSubmit", &json!({"id":REVIEW})));
        assert!(!valid("studio.generationConfirm", &json!({"id":ID,"review":ID,"accept_cost":true})));
    }
}
