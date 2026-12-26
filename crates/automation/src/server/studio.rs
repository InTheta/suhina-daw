// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Desktop-only Studio actions. Never accept paths in place of reviewed media IDs.
use super::*;
use crate::attach::StudioHost;

mod browser;
mod generation;
mod master;

pub(super) fn commands() -> Vec<Value> {
    let file = json!({"type":"string","pattern":"^[0-9a-f]{16}$","description":"Opaque file ID from studio.state"});
    let view = json!({"type":"string","enum":["arrangement","generation","agents","mastering"]});
    let mut list = vec![];
    for (id, label, effect, properties, required) in [
        (
            "studio.state",
            "Read Studio workspace, current take and review status. Use returned file IDs, never paths.",
            "read",
            json!({}),
            json!([]),
        ),
        (
            "studio.performance",
            "Read the current transport, output counters, smoothed renderer load, compensation and up to 240 UI work samples for this workspace.",
            "read",
            json!({}),
            json!([]),
        ),
        (
            "studio.demoOpen",
            "Build the offline Night Signal exercise locally in a new tab. Read project.list and project.info again when ready.",
            "change",
            json!({}),
            json!([]),
        ),
        ("studio.demoState", "Read offline demo loading status.", "read", json!({}), json!([])),
        (
            "studio.demoControl",
            "Drive the offline listening guide. Use the current review for comparison, apply, discard and undo.",
            "change",
            json!({"action":{"type":"string","enum":["status","measure","prepare","play","stop","a","b","blind","reveal","apply","undo","discard"]},"review":{"type":"string","pattern":"^[0-9a-f]{32}$"}}),
            json!(["action"]),
        ),
        ("studio.latencyStatus", "Read the current audio latency review and outcome.", "read", json!({}), json!([])),
        (
            "studio.latencyProfiles",
            "List compatible output routes and locally saved profiles.",
            "read",
            json!({}),
            json!([]),
        ),
        (
            "studio.latencyMeasure",
            "Start a passive 10-second latency check. Keep transport and output unchanged.",
            "change",
            json!({}),
            json!([]),
        ),
        ("studio.latencyMeasurement", "Read the last latency check for this project.", "read", json!({}), json!([])),
        (
            "studio.latencyPropose",
            "Request local review of an output or a saved profile. Never applies automatically.",
            "change",
            json!({"sampleRate":{"type":"integer","enum":[44100,48000,88200,96000]},
            "bufferFrames":{"type":"integer","enum":[64,128,256,480,512,1024]},
            "device":{"type":"string","minLength":1,"maxLength":256},
            "profile":{"type":"string","minLength":1,"maxLength":48},
            "saveAs":{"type":"string","minLength":1,"maxLength":48}}),
            json!([]),
        ),
        (
            "studio.latencyCancel",
            "Cancel a pending audio latency review.",
            "change",
            json!({"review":{"type":"string","pattern":"^[0-9a-f]{32}$"}}),
            json!(["review"]),
        ),
        ("studio.workspace", "Show a Studio workspace.", "change", json!({"view":view}), json!(["view"])),
        (
            "studio.browse",
            "Filter the Studio take browser by text, category and source.",
            "change",
            json!({"query":{"type":"string","maxLength":200},"kind":{"type":"string","enum":["all","stems","tracks"]},
                "source":{"type":"string","enum":["all","Suno","Lyria","Local"]}}),
            json!([]),
        ),
        (
            "studio.collect",
            "Collect local WAV or MP3 files from the active project's readable folders into the Studio library. Check studio.state for completion before selecting files.",
            "change",
            json!({"kind":{"type":"string","enum":["stems","tracks"]},"name":{"type":"string","maxLength":80},
                "paths":{"type":"array","minItems":1,"maxItems":64,"uniqueItems":true,
                    "items":{"type":"string","description":"Absolute path to a WAV or MP3 under the active project or a granted browser library folder."}}}),
            json!(["kind", "paths"]),
        ),
        (
            "studio.refresh",
            "Refresh the local take library. Read studio.state for results.",
            "change",
            json!({}),
            json!([]),
        ),
        (
            "studio.take",
            "Review one local take by takes[].take ID or exact display name.",
            "change",
            json!({"take":{"type":"string"}}),
            json!(["take"]),
        ),
        (
            "studio.select",
            "Select files by ID or set all to true or false.",
            "change",
            json!({"files":{"type":"array","items":file,"uniqueItems":true,"maxItems":16},"all":{"type":"boolean"}}),
            json!([]),
        ),
        (
            "studio.cue",
            "Audition a reviewed file without moving the arrangement playhead.",
            "transport",
            json!({"file":file,"seconds":{"type":"number","minimum":0}}),
            json!(["file"]),
        ),
        ("studio.stop", "Stop Studio cue playback.", "transport", json!({}), json!([])),
        (
            "studio.placement",
            "Preview the selected lanes, timing and meter. Use start (quarter notes), playhead true or one-based bar and beat in the current meter. Pass the returned placement.start to studio.import to lock that position.",
            "read",
            json!({}),
            json!([]),
        ),
        (
            "studio.import",
            "Start one checked import with warp off at start (quarter notes, default 0), playhead true or one-based bar and beat. Read studio.state to confirm completion.",
            "edit",
            json!({"review":{"type":"string","description":"Current review token from studio.state"},"start":{"type":"number","minimum":0,"maximum":10000000}}),
            json!(["review"]),
        ),
        ("studio.waveform", "Read the waveform of a reviewed file.", "read", json!({"file":file}), json!(["file"])),
    ] {
        let mut params =
            json!({"type":"object","additionalProperties":false,"properties":properties,"required":required});
        if matches!(id, "studio.placement" | "studio.import") {
            let props = &mut params["properties"];
            props["start"] = json!({"type":"number","minimum":0,"maximum":10000000});
            props["playhead"] = json!({"const":true});
            props["bar"] = json!({"type":"integer","minimum":1,"maximum":40000001});
            props["beat"] = json!({"type":"number","minimum":1,"exclusiveMaximum":100});
            let n = usize::from(id == "studio.import");
            params["oneOf"] = json!([{"maxProperties":n},{"required":["start"],"maxProperties":n+1},
                {"required":["playhead"],"maxProperties":n+1},{"required":["bar","beat"],"maxProperties":n+2}]);
        }
        if id == "studio.latencyPropose" {
            params["oneOf"] = json!([{"required":["profile"],"maxProperties":1},{"required":["sampleRate","bufferFrames"],"not":{"required":["profile"]}}]);
        }
        if id == "studio.select" {
            params["oneOf"] = json!([{"required":["files"]},{"required":["all"]}]);
        }
        let label = if id == "studio.state" {
            label.to_owned()
        } else {
            format!("{label} Supply the active project ID to command_run.")
        };
        list.push(json!({"id":id,"label":label,"target":"project","effect":effect,"params":params}));
    }
    list.extend(studio_files::commands());
    list.extend(generation::commands());
    list.extend(master::commands());
    list
}

fn valid(id: &str, p: &Value) -> bool {
    let Some(fields) = p.as_object() else { return false };
    let token = |v: &Value, len: usize| {
        v.as_str()
            .is_some_and(|s| s.len() == len && s.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()))
    };
    let single = fields.len() == 1;
    match id {
        "studio.demoOpen" | "studio.demoState" => fields.is_empty(),
        "studio.demoControl" => match p["action"].as_str() {
            Some("status" | "measure" | "prepare") => single,
            Some("play" | "stop" | "a" | "b" | "blind" | "reveal" | "apply" | "undo" | "discard") => {
                fields.len() == 2 && token(&p["review"], 32)
            }
            _ => false,
        },
        "studio.performance" | "studio.state" | "studio.refresh" | "studio.stop" => fields.is_empty(),
        "studio.latencyStatus" | "studio.latencyProfiles" | "studio.latencyMeasure" | "studio.latencyMeasurement" => {
            fields.is_empty()
        }
        "studio.latencyPropose" => {
            let name = |v: &Value| {
                v.as_str().is_some_and(|s| {
                    !s.is_empty()
                        && s.len() <= 48
                        && s.trim() == s
                        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b" _-".contains(&b))
                })
            };
            if let Some(v) = fields.get("profile") {
                return single && name(v);
            }
            fields.keys().all(|k| matches!(k.as_str(), "sampleRate" | "bufferFrames" | "device" | "saveAs"))
                && fields.get("saveAs").is_none_or(name)
                && fields.get("device").is_none_or(|v| {
                    v.as_str().is_some_and(|s| {
                        !s.trim().is_empty() && s.chars().count() <= 256 && !s.contains(char::is_control)
                    })
                })
                && matches!(p["sampleRate"].as_u64(), Some(44100 | 48000 | 88200 | 96000))
                && matches!(p["bufferFrames"].as_u64(), Some(64 | 128 | 256 | 480 | 512 | 1024))
        }
        "studio.latencyCancel" => single && token(&p["review"], 32),
        "studio.collect" | "studio.browse" => browser::valid(id, p),
        "studio.workspace" => {
            single && matches!(p["view"].as_str(), Some("arrangement" | "generation" | "agents" | "mastering"))
        }
        "studio.take" => {
            single
                && p["take"].as_str().is_some_and(|s| {
                    !s.trim().is_empty() && s.len() <= 4096 && !s.contains(['/', '\\']) && !s.contains(char::is_control)
                })
        }
        "studio.select" => {
            single
                && (p["all"].is_boolean()
                    || p["files"].as_array().is_some_and(|rows| {
                        let mut seen = std::collections::HashSet::new();
                        rows.len() <= 16 && rows.iter().all(|row| token(row, 16) && seen.insert(row.as_str()))
                    }))
        }
        "studio.cue" => {
            token(&p["file"], 16)
                && (single || (fields.len() == 2 && p["seconds"].as_f64().is_some_and(|v| v.is_finite() && v >= 0.)))
        }
        "studio.waveform" => single && token(&p["file"], 16),
        "studio.import" | "studio.placement" => {
            let import = id == "studio.import";
            if (import && !token(&p["review"], 32)) || (!import && fields.contains_key("review")) {
                return false;
            }
            match fields.len().saturating_sub(usize::from(import)) {
                0 => true,
                1 => p["playhead"] == true || p["start"].as_f64().is_some_and(|s| (0.0..=10_000_000.).contains(&s)),
                2 => {
                    p["bar"].as_u64().is_some_and(|b| (1..=40_000_001).contains(&b))
                        && p["beat"].as_f64().is_some_and(|b| (1.0..100.).contains(&b))
                }
                _ => false,
            }
        }
        id if generation::handles(id) => generation::valid(id, p),
        id if id.starts_with("studio.master") => master::valid(id, p),
        _ => false,
    }
}

pub(super) fn dispatch(host: &mut dyn StudioHost, p: RunParams) -> Result<Value, String> {
    let mut params = p.params.unwrap_or_else(|| json!({}));
    let files = matches!(p.id.as_str(), "studio.open" | "studio.close");
    let nested = if files { params.as_object_mut().and_then(|m| m.remove("expected_target")) } else { None };
    if p.expected_target.is_some() && nested.is_some() {
        return Err("Supply expected_target only once".into());
    }
    let expected = p.expected_target.or(nested);
    let projects = host.projects_mut();
    let target = p.project.map(ProjectId);
    let empty_open = p.id == "studio.open" && projects.is_empty() && target.is_none();
    if target.is_some() && target != projects.active() {
        return Err("Active project changed. Read project.list again.".into());
    }
    if !empty_open && p.id != "studio.state" && target.is_none() {
        return Err("Supply the active project ID from project.list".into());
    }
    if let Some(expected) = expected {
        check_target(projects, target, &expected)?;
    } else if files && !empty_open {
        return Err("Supply expected_target from a fresh project.info reading".into());
    }
    if files {
        return studio_files::run(projects, target, &p.id, &params);
    }
    if !valid(&p.id, &params) {
        return Err("Unknown Studio command or invalid parameters. Read command_list with filter studio.".into());
    }
    if p.id == "studio.collect" {
        let workspace = Files::PerProject.workspace(projects, target);
        params["paths"] = browser::resolve(&workspace, &params["paths"])?;
    } else if matches!(p.id.as_str(), "studio.masterLoad" | "studio.masterMeasure") {
        let workspace = Files::PerProject.workspace(projects, target);
        master::resolve(&workspace, &mut params)?;
    }
    host.studio_command(p.project, &p.id, &params)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn placement_and_import_reject_mixed_coordinates() {
        for mut p in [json!({}), json!({"start":0.25}), json!({"playhead":true}), json!({"bar":3,"beat":1.5})] {
            assert!(valid("studio.placement", &p));
            p["review"] = json!("a".repeat(32));
            assert!(valid("studio.import", &p));
            assert!(!valid("studio.placement", &p));
        }
        for mut p in [
            json!({"bar":0,"beat":1}),
            json!({"start":1,"playhead":true}),
            json!({"bar":1}),
            json!({"playhead":false}),
            json!({"path":"file"}),
        ] {
            assert!(!valid("studio.placement", &p));
            p["review"] = json!("a".repeat(32));
            assert!(!valid("studio.import", &p));
        }
    }

    #[test]
    fn reviewed_media_accepts_only_the_documented_fields() {
        assert!(valid("studio.demoOpen", &json!({})));
        assert!(!valid("studio.demoOpen", &json!({"path":"other"})));
        assert!(valid("studio.demoControl", &json!({"action":"status"})));
        assert!(valid("studio.demoControl", &json!({"action":"apply","review":"b".repeat(32)})));
        assert!(!valid("studio.demoControl", &json!({"action":"undo"})));
        assert!(!valid("studio.demoControl", &json!({"action":"generate"})));
        assert!(valid("studio.latencyProfiles", &json!({})));
        assert!(valid("studio.latencyMeasure", &json!({})));
        assert!(!valid("studio.latencyMeasure", &json!({"reset":true})));
        assert!(valid("studio.latencyPropose", &json!({"profile":"Mix 48"})));
        assert!(!valid("studio.latencyPropose", &json!({"profile":"Mix 48","device":"Test"})));
        assert!(!valid("studio.latencyPropose", &json!({"profile":"../bad"})));
        assert!(valid(
            "studio.latencyPropose",
            &json!({"device":"Test","sampleRate":48000,"bufferFrames":480,"saveAs":"Mix 48"})
        ));
        assert!(valid("studio.latencyStatus", &json!({})));
        assert!(valid("studio.latencyPropose", &json!({"sampleRate":48000,"bufferFrames":480})));
        assert!(!valid("studio.latencyPropose", &json!({"sampleRate":48000,"bufferFrames":480,"apply":true})));
        assert!(!valid("studio.latencyPropose", &json!({"sampleRate":48000,"bufferFrames":0})));
        assert!(!valid("studio.latencyApply", &json!({})));
        assert!(valid("studio.latencyCancel", &json!({"review":"a".repeat(32)})));
        assert!(!valid("studio.latencyCancel", &json!({"review":"bad"})));
        assert!(valid("studio.performance", &json!({})));
        assert!(!valid("studio.performance", &json!({"reset":true})));
        let file = "0123456789abcdef";
        assert!(valid("studio.select", &json!({"files":[file,"abcdef0123456789"]})));
        assert!(valid("studio.take", &json!({"take":"Bells · alternate take"})));
        assert!(valid("studio.cue", &json!({"file":file,"seconds":1.5})));
        assert!(!valid("studio.select", &json!({"files":[file,file]})));
        assert!(!valid("studio.select", &json!({"all":true,"files":[]})));
        assert!(!valid("studio.cue", &json!({"file":"../file.wav"})));
        assert!(!valid("studio.import", &json!({"review":"a","path":"elsewhere"})));
        assert!(!valid("studio.workspace", &json!({"view":"settings"})));
        assert!(!valid("studio.settings", &json!({})));
    }

    #[test]
    fn only_the_active_matching_tab_can_run_an_action() {
        struct Editor(Projects, usize);
        impl StudioHost for Editor {
            fn projects_mut(&mut self) -> &mut Projects {
                &mut self.0
            }
            fn studio_enabled(&self) -> bool {
                true
            }
            fn studio_command(&mut self, project: Option<u32>, _: &str, _: &Value) -> Result<Value, String> {
                self.1 += 1;
                Ok(json!(project))
            }
        }
        let mut editor = Editor(Projects::new(), 0);
        let project = editor.0.add(Session::new(suhina_session::blank_project()), None).unwrap();
        let info = editor.0.execute("project.info", &json!({})).unwrap();
        let target = json!({"project":project.0,"identity":info["project_id"],"source":info["source"],"editor":info["editor_instance"]});
        let action = |project, expected_target| RunParams {
            project,
            expected_target,
            id: "studio.workspace".into(),
            params: Some(json!({"view":"generation"})),
        };
        assert!(dispatch(&mut editor, action(None, None)).is_err());
        assert!(dispatch(&mut editor, action(Some(project.0), Some(json!({})))).is_err());
        assert_eq!(dispatch(&mut editor, action(Some(project.0), Some(target.clone()))).unwrap(), project.0);
        let close = |expected| RunParams {
            project: Some(project.0),
            expected_target: None,
            id: "studio.close".into(),
            params: Some(json!({"source":"not-a-project","expected_target":expected})),
        };
        assert!(dispatch(&mut editor, close(json!({}))).unwrap_err().contains("Stale editor"));
        assert!(dispatch(&mut editor, close(target)).unwrap_err().contains("Leave at least one tab"));
        editor.0.add(Session::new(suhina_session::blank_project()), None).unwrap();
        assert!(dispatch(&mut editor, action(Some(project.0), None)).is_err());
        assert_eq!(editor.1, 1);
    }

    #[tokio::test]
    async fn standalone_servers_neither_list_nor_dispatch_studio_actions() {
        let server = SuhinaMcp::new(Workspace::default());
        let listed = server.command_list(Parameters(ListParams { filter: Some("studio.".into()) })).await.unwrap();
        assert_eq!(serde_json::to_value(listed).unwrap()["content"][0]["text"], "[]");
        let state = RunParams { project: None, expected_target: None, id: "studio.state".into(), params: None };
        assert!(server.run_command(state).await.is_err());
    }
}
