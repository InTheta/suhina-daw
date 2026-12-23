// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Only the approved desktop command queue can reach these actions. The app owns the
//! reviewed job state, cost decision and transition checks. This layer validates wire data.
use super::{Value, json};

const UUID_PATTERN: &str = "^[a-fA-F0-9]{8}-[a-fA-F0-9]{4}-[a-fA-F0-9]{4}-[a-fA-F0-9]{4}-[a-fA-F0-9]{12}$";

pub(super) fn commands() -> Vec<Value> {
    let uuid = json!({"type":"string","format":"uuid","pattern":UUID_PATTERN});
    let mut list = Vec::new();
    for (id, label, effect, properties, required) in [
        (
            "studio.generationDraft",
            "Draft an unlocked Suno preparation by audio_id, or a paid Suno or Lyria generation by prompt. No submission.",
            "change",
            json!({"provider":{"type":"string","enum":["suno","lyria"]},"audio_id":uuid,"prompt":{"type":"string","minLength":1,"maxLength":4000}}),
            json!(["provider"]),
        ),
        (
            "studio.generationConfirm",
            "Confirm a reviewed draft. Use accept_cost false for an unlocked recording and true only for an explicitly authorized paid prompt. No submission.",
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
            "Read the current job or a particular job by ID.",
            "read",
            json!({"id":uuid}),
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
            "Check Suno status or costs, search songs, inspect existing stems or analysis, or load the latest local draft.",
            "change",
            json!({"action":{"type":"string","enum":["status","costs","search","stems","analysis","draft"]},"query":{"type":"string","maxLength":200},"audio_id":uuid,"group_id":uuid}),
            json!(["action"]),
        ),
    ] {
        let mut schema =
            json!({"type":"object","properties":properties,"required":required,"additionalProperties":false});
        match id {
            "studio.generationDraft" => {
                schema["maxProperties"] = json!(2);
                schema["oneOf"] = json!([
                    {"properties":{"provider":{"const":"suno"}},"required":["audio_id"]},
                    {"required":["prompt"]}
                ]);
            }
            "studio.generationLibrary" => {
                schema["oneOf"] = json!([
                    {"properties":{"action":{"enum":["status","costs","draft"]}},"maxProperties":1},
                    {"properties":{"action":{"const":"search"}},"not":{"anyOf":[{"required":["audio_id"]},{"required":["group_id"]}]}},
                    {"properties":{"action":{"const":"stems"}},"required":["audio_id","group_id"],"maxProperties":3},
                    {"properties":{"action":{"const":"analysis"}},"required":["audio_id"],"maxProperties":2}
                ]);
            }
            _ => {}
        }
        list.push(json!({"id":id,"target":"project","effect":effect,"params":schema,
            "label":format!("{label} Use command_run with the active project ID in Generation.")}));
    }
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
        "studio.generationDraft" => {
            map.len() == 2
                && match p["provider"].as_str() {
                    Some("suno") if map.contains_key("audio_id") => uuid(&p["audio_id"]),
                    Some("suno" | "lyria") => p["prompt"]
                        .as_str()
                        .is_some_and(|s| !s.trim().is_empty() && !s.contains('\0') && s.chars().count() <= 4000),
                    _ => false,
                }
        }
        "studio.generationConfirm" => {
            map.len() == 3
                && uuid(&p["id"])
                && p["accept_cost"].is_boolean()
                && p["review"].as_str().is_some_and(|s| {
                    s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
                })
        }
        "studio.generationSubmit" | "studio.generationCancel" | "studio.generationPreview" => job(),
        "studio.generationStatus" => map.is_empty() || job(),
        "studio.generationList" => map.is_empty(),
        "studio.generationLibrary" => match p["action"].as_str() {
            Some("status" | "costs" | "draft") => map.len() == 1,
            Some("search") => {
                map.len() == 1
                    || (map.len() == 2
                        && p["query"]
                            .as_str()
                            .is_some_and(|s| s.chars().count() <= 200 && !s.contains(char::is_control)))
            }
            Some("analysis") => map.len() == 2 && uuid(&p["audio_id"]),
            Some("stems") => map.len() == 3 && uuid(&p["audio_id"]) && uuid(&p["group_id"]),
            _ => false,
        },
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Projects, RunParams, Session, StudioHost, dispatch};
    use super::*;
    const ID: &str = "12345678-1234-4321-8abc-0123456789ab";
    const REVIEW: &str = "0123456789abcdef0123456789abcdef";

    #[test]
    fn generation_discovery_and_dispatch_share_all_eight_ids() {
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
            8
        );
        for (id, params) in [
            ("studio.generationDraft", json!({"provider":"suno","audio_id":ID})),
            ("studio.generationDraft", json!({"provider":"suno","prompt":"Quiet piano"})),
            ("studio.generationDraft", json!({"provider":"lyria","prompt":"Quiet piano"})),
            ("studio.generationConfirm", json!({"id":ID,"review":REVIEW,"accept_cost":false})),
            ("studio.generationConfirm", json!({"id":ID,"review":REVIEW,"accept_cost":true})),
            ("studio.generationSubmit", json!({"id":ID})),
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
        for action in ["status", "costs", "search", "draft"] {
            assert!(valid("studio.generationLibrary", &json!({"action":action})));
        }
        assert!(!valid("studio.generationSubmit", &json!({"id":REVIEW})));
        assert!(!valid("studio.generationConfirm", &json!({"id":ID,"review":ID,"accept_cost":true})));
    }
}
