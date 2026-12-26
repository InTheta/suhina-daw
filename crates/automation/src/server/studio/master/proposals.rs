// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Wire format for reviewed Main proposals. The active editor owns the device inventory,
//! parameter ranges, preview and commit. No client-supplied path or plug-in spec is accepted.
use super::{Value, json};

const BUILTINS: [&str; 4] = ["eq", "utility", "multiband", "limiter"];
const PROVIDERS: [&str; 2] = ["Codex", "Claude Code"];
const MAX_CHANGES: usize = 8;
const MAX_GOAL: usize = 500;

pub(super) fn commands() -> Vec<Value> {
    let review = json!({"review":{"type":"string","pattern":"^[0-9a-f]{32}$","description":"Current proposal review token from studio.masterContext."}});
    let export =
        json!({"id":{"type":"string","pattern":"^[0-9a-f]{32}$","description":"Review ID from studio.masterHistory."}});
    let suggest = json!({
        "provider":{"type":"string","enum":PROVIDERS},
        "goal":{"type":"string","minLength":1,"maxLength":MAX_GOAL,"pattern":"\\S"}
    });
    let propose = json!({"changes":{"type":"array","minItems":1,"maxItems":MAX_CHANGES,"items":{
        "type":"object","additionalProperties":false,"required":["params"],
        "oneOf":[{"required":["id"]},{"required":["device"]}],
        "properties":{
            "id":{"type":"string","enum":BUILTINS,"description":"Append this built-in Main device."},
            "device":{"type":"integer","minimum":0,"description":"Existing Main device index from studio.masterContext."},
            "params":{"type":"object","propertyNames":{"pattern":"\\S"},"additionalProperties":{"type":"number"},
                "description":"Parameter IDs mapped to finite values in their actual units. Use IDs from the editor, including numeric hosted parameter IDs as strings."}
        }
    }}});
    [
        ("studio.masterContext","Read Main devices, measurements and proposal state. Only review_summary is intended for sharing. It is available during a revealed A/B preview.","read",json!({}),json!([])),
        ("studio.masterValidate","Start offline meter checks against 12 frozen reference readings. Stop playback first.","change",json!({}),json!([])),
        ("studio.masterValidation","Read meter check progress, per-fixture differences and limits.","read",json!({}),json!([])),
        ("studio.masterHistory","List mastering reviews for the active project.","read",json!({}),json!([])),
        ("studio.masterExport","Save one review as text in Music/Pressure/Reviews without overwriting an existing export.","change",export,json!(["id"])),
        ("studio.masterCapture","Measure the active project for a mastering review. Check studio.masterContext for results.","change",json!({}),json!([])),
        ("studio.masterSuggest","Request a proposed Main chain from the chosen provider. This may use plan credits. Review before applying.","change",suggest,json!(["provider","goal"])),
        ("studio.masterPropose","Stage up to eight Main changes for review. Supply actual parameter values.","change",propose,json!(["changes"])),
        ("studio.masterAudition","Audition the reviewed proposal before committing it.","transport",review.clone(),json!(["review"])),
        ("studio.masterAccept","Commit the reviewed proposal to Main only after approval.","edit",review.clone(),json!(["review"])),
        ("studio.masterDiscard","Discard this reviewed proposal.","change",review,json!(["review"])),
    ].into_iter().map(|(id,label,effect,properties,required)|{
        json!({"id":id,"target":"project","effect":effect,
            "label":format!("{label} Use command_run with the active project ID in Mastering."),
            "params":{"type":"object","properties":properties,"required":required,"additionalProperties":false}})
    }).collect()
}

fn change(value: &Value) -> bool {
    let Some(fields) = value.as_object() else { return false };
    fields.len() == 2
        && (value["id"].as_str().is_some_and(|id| BUILTINS.contains(&id))
            || value["device"].as_u64().is_some_and(|i| usize::try_from(i).is_ok()))
        && value["params"].as_object().is_some_and(|params| {
            params
                .iter()
                .all(|(key, v)| !key.trim().is_empty() && !key.contains('\0') && v.as_f64().is_some_and(f64::is_finite))
        })
}

pub(super) fn valid(id: &str, p: &Value) -> bool {
    let Some(fields) = p.as_object() else { return false };
    match id {
        "studio.masterContext"
        | "studio.masterCapture"
        | "studio.masterHistory"
        | "studio.masterValidate"
        | "studio.masterValidation" => fields.is_empty(),
        "studio.masterSuggest" => {
            fields.len() == 2
                && p["provider"].as_str().is_some_and(|name| PROVIDERS.contains(&name))
                && p["goal"].as_str().is_some_and(|goal| {
                    !goal.trim().is_empty() && !goal.contains('\0') && goal.chars().count() <= MAX_GOAL
                })
        }
        "studio.masterPropose" => {
            fields.len() == 1
                && p["changes"]
                    .as_array()
                    .is_some_and(|changes| (1..=MAX_CHANGES).contains(&changes.len()) && changes.iter().all(change))
        }
        "studio.masterExport" | "studio.masterAudition" | "studio.masterAccept" | "studio.masterDiscard" => {
            let key = if id == "studio.masterExport" { "id" } else { "review" };
            fields.len() == 1
                && p[key].as_str().is_some_and(|s| {
                    s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
                })
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::{Projects, RunParams, Session, StudioHost, dispatch};
    use super::*;
    use crate::server::{BatchParams, StepParams, SuhinaMcp};
    use crate::workspace::Workspace;
    use rmcp::handler::server::wrapper::Parameters;

    const REVIEW: &str = "0123456789abcdef0123456789abcdef";

    struct Editor(Projects, usize);
    impl StudioHost for Editor {
        fn studio_enabled(&self) -> bool {
            true
        }
        fn projects_mut(&mut self) -> &mut Projects {
            &mut self.0
        }
        fn studio_command(&mut self, project: Option<u32>, id: &str, params: &Value) -> Result<Value, String> {
            self.1 += 1;
            Ok(json!([project, id, params]))
        }
    }

    #[test]
    fn all_proposal_commands_require_the_matching_active_tab_and_preserve_values() {
        let mut editor = Editor(Projects::new(), 0);
        let active = editor.0.add(Session::new(suhina_session::blank_project()), None).unwrap().0;
        let inventory = super::super::super::commands();
        for (id, params) in [
            ("studio.masterContext", json!({})),
            ("studio.masterCapture", json!({})),
            ("studio.masterValidate", json!({})),
            ("studio.masterValidation", json!({})),
            ("studio.masterHistory", json!({})),
            ("studio.masterExport", json!({"id":REVIEW})),
            ("studio.masterSuggest", json!({"provider":"Claude Code","goal":"Inspect peaks"})),
            (
                "studio.masterPropose",
                json!({"changes":[{"id":"limiter","params":{"ceiling":-1.2}},{"device":0,"params":{"4242":2.5}}]}),
            ),
            ("studio.masterAudition", json!({"review":REVIEW})),
            ("studio.masterAccept", json!({"review":REVIEW})),
            ("studio.masterDiscard", json!({"review":REVIEW})),
        ] {
            let spec = inventory.iter().find(|row| row["id"] == id).unwrap();
            assert_eq!(spec["params"]["additionalProperties"], false);
            let call = |project, expected_target| RunParams {
                project,
                expected_target,
                id: id.into(),
                params: Some(params.clone()),
            };
            assert!(dispatch(&mut editor, call(None, None)).is_err());
            assert!(dispatch(&mut editor, call(Some(active + 1), None)).is_err());
            assert!(dispatch(&mut editor, call(Some(active), Some(json!({})))).is_err());
            assert_eq!(dispatch(&mut editor, call(Some(active), None)).unwrap(), json!([active, id, params]));
            let mut extra = params;
            extra["path"] = json!("elsewhere.wav");
            assert!(!valid(id, &extra));
        }
        assert_eq!(editor.1, commands().len());
    }

    #[test]
    fn history_and_export_only_accept_project_review_ids() {
        let export = "studio.masterExport";
        let history = "studio.masterHistory";
        let inventory = commands();
        let spec = |id: &str| inventory.iter().find(|row| row["id"] == id).unwrap();
        assert_eq!(spec(history)["effect"], "read");
        assert_eq!(spec(export)["effect"], "change");
        assert_eq!(spec(export)["params"]["required"], json!(["id"]));
        assert!(!valid(history, &json!({"id": REVIEW})));
        assert!(!valid(history, &Value::Null));
        for bad in [
            json!({}),
            json!({"id":0}),
            json!({"review":REVIEW}),
            json!({"id":REVIEW.to_uppercase()}),
            json!({"id":"z".repeat(32)}),
            json!({"id":"a".repeat(31)}),
            json!({"id":"a".repeat(33)}),
            json!({"id":"../report"}),
            json!({"id":REVIEW,"text":"override"}),
        ] {
            assert!(!valid(export, &bad), "{bad}");
        }
    }

    #[test]
    fn strict_proposal_and_review_shapes() {
        let propose = "studio.masterPropose";
        let add = json!({"id":"utility","params":{"width":101.5}});
        assert!(valid(propose, &json!({"changes":vec![add.clone();8]})));
        assert!(!valid(propose, &json!({"changes":vec![add;9]})));
        assert!(!valid(propose, &json!({"changes":[]})));
        for bad in [
            json!({"id":"plugin","params":{}}),
            json!({"device":-1,"params":{}}),
            json!({"device":0.5,"params":{}}),
            json!({"id":"eq","device":1,"params":{}}),
            json!({"id":"eq","path":"effect","params":{}}),
            json!({"device":0}),
            json!({"device":0,"params":{" ":"bad"}}),
            json!({"id":"eq","params":{"gain":null}}),
            json!({"id":"eq","params":{"gain":"1.5"}}),
            json!({"id":"eq","params":{"gain":false}}),
            json!({"device":0,"params":{"":0}}),
            json!({"device":0,"params":[]}),
        ] {
            assert!(!valid(propose, &json!({"changes":[bad]})), "{bad}");
        }
        let suggest = "studio.masterSuggest";
        assert!(valid(suggest, &json!({"provider":"Codex","goal":"é".repeat(500)})));
        assert!(!valid(suggest, &json!({"provider":"Codex","goal":"é".repeat(501)})));
        assert!(!valid(suggest, &json!({"provider":"Other","goal":"Inspect"})));
        assert!(!valid(suggest, &json!({"provider":"Codex","goal":" "})));
        for id in ["studio.masterAccept", "studio.masterDiscard", "studio.masterAudition"] {
            for bad in [
                json!({}),
                json!({"review":"a"}),
                json!({"review":REVIEW.to_uppercase()}),
                json!({"review":"z".repeat(32)}),
                json!({"review":REVIEW,"force":true}),
            ] {
                assert!(!valid(id, &bad));
            }
        }
    }

    #[tokio::test]
    async fn no_standalone_or_batched_proposal_access() {
        let server = SuhinaMcp::new(Workspace::default());
        for spec in commands() {
            let id = spec["id"].as_str().unwrap().to_owned();
            let params = Some(json!({"review":REVIEW}));
            let call = RunParams { id: id.clone(), project: Some(1), expected_target: None, params: params.clone() };
            assert!(server.run_command(call).await.unwrap_err().contains("attached editor"));
            let batch =
                BatchParams { project: Some(1), steps: vec![StepParams { id, params }], stop_on_error: Some(false) };
            let result = server.command_batch(Parameters(batch)).await.unwrap();
            assert_eq!(result.is_error, Some(true));
            assert!(
                serde_json::to_value(result).unwrap()["content"][0]["text"].as_str().unwrap().contains("command_run")
            );
        }
    }
}
