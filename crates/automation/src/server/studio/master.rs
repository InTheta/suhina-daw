// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Mastering references are read from the active project's allowed folders only.
use super::{Value, Workspace, browser, json};
use std::path::Path;

mod proposals;

pub(super) fn commands() -> Vec<Value> {
    let wav =
        json!({"type":"string","description":"Absolute local WAV file within a granted read folder, up to 400 MB."});
    let trim = json!({"type":"number","minimum":-12,"maximum":12});
    [
        ("studio.masterState","Read current reference playback, matching and measurement state.","read",json!({}),json!([])),
        ("studio.masterChain","Inspect Main devices, bypass state and available delay information. Use track.devices with track main for device IDs.","read",json!({}),json!([])),
        ("studio.masterLoad","Load two WAV references for synchronized A/B audition. Check studio.masterState before playback.","change",json!({"a":wav,"b":wav}),json!(["a","b"])),
        ("studio.masterMeasure","Measure one WAV reference and check studio.masterState for results.","change",json!({"path":wav}),json!(["path"])),
        ("studio.masterControl","Control reference playback. Trim each side in dB. Send reset true alone to unload.","transport",
            json!({"side":{"type":"string","enum":["A","B"]},"playing":{"type":"boolean"},
            "seconds":{"type":"number","minimum":0},"trim_a_db":trim,"trim_b_db":trim,
            "blind":{"type":"boolean"},"matched":{"type":"boolean"},"reset":{"type":"boolean","const":true}}),json!([])),
    ].into_iter().map(|(id,label,effect,properties,required)|{
        let mut params=json!({"type":"object","properties":properties,"required":required,"additionalProperties":false});
        if id=="studio.masterControl"{
            params["minProperties"]=json!(1);
            params["if"]=json!({"required":["reset"]});
            params["then"]=json!({"maxProperties":1});
        }
        json!({"id":id,"label":format!("{label} Supply the active project ID to command_run."),"params":params,"effect":effect,"target":"project"})
    }).chain(proposals::commands()).collect()
}

fn wav(path: &Path) -> bool {
    browser::local_audio(path) && path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("wav"))
}

pub(super) fn valid(id: &str, p: &Value) -> bool {
    let Some(fields) = p.as_object() else { return false };
    let file = |k: &str| p[k].as_str().is_some_and(|path| wav(Path::new(path)));
    match id {
        "studio.masterState" | "studio.masterChain" => fields.is_empty(),
        "studio.masterLoad" => fields.len() == 2 && file("a") && file("b"),
        "studio.masterMeasure" => fields.len() == 1 && file("path"),
        "studio.masterControl" => {
            !fields.is_empty()
                && fields.iter().all(|(k, v)| match k.as_str() {
                    "reset" => fields.len() == 1 && v == true,
                    "side" => matches!(v.as_str(), Some("A" | "B")),
                    "playing" | "blind" | "matched" => v.is_boolean(),
                    "seconds" => v.as_f64().is_some_and(|n| n.is_finite() && n >= 0.),
                    "trim_a_db" | "trim_b_db" => v.as_f64().is_some_and(|n| (-12.0..=12.0).contains(&n)),
                    _ => false,
                })
        }
        _ => proposals::valid(id, p),
    }
}

pub(super) fn resolve(workspace: &Workspace, p: &mut Value) -> Result<(), String> {
    // The shape was checked first. A and B may have the same filename in different folders.
    for value in p.as_object_mut().ok_or("Missing WAV parameters")?.values_mut() {
        let path = browser::resolve_audio(workspace, value.as_str().ok_or("Expected a WAV path")?)?;
        if !wav(&path) {
            return Err("A mastering reference must resolve to a WAV file".into());
        }
        *value = Value::String(path.to_str().ok_or("Invalid WAV path")?.to_owned());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::{Projects, RunParams, Session, StudioHost, dispatch};
    use super::*;
    use std::fs;

    #[test]
    fn master_control_limits_and_reset_are_explicit() {
        let id = "studio.masterControl";
        assert!(valid(id, &json!({"reset":true})));
        assert!(valid(
            id,
            &json!({"side":"A","playing":true,"blind":false,"matched":true,"seconds":0.1,"trim_a_db":-12,"trim_b_db":12})
        ));
        for bad in [
            json!({}),
            json!({"reset":true,"playing":false}),
            json!({"reset":false}),
            json!({"side":"C"}),
            json!({"matched":0}),
            json!({"trim_a_db":-12.1}),
            json!({"trim_b_db":12.1}),
            json!({"seconds":-0.1}),
            json!({"path":"file.wav"}),
        ] {
            assert!(!valid(id, &bad), "{bad}");
        }
        assert!(!valid("studio.masterLoad", &json!({"a":"A.wav","b":"B.wav"})));
        assert!(!valid("studio.masterMeasure", &json!({"path":std::env::temp_dir().join("mix.mp3")})));
    }

    #[test]
    fn mastering_dispatch_checks_both_roots_before_loading() {
        struct Host(Projects, usize);
        impl StudioHost for Host {
            fn projects_mut(&mut self) -> &mut Projects {
                &mut self.0
            }
            fn studio_enabled(&self) -> bool {
                true
            }
            fn studio_command(&mut self, _: Option<u32>, _: &str, p: &Value) -> Result<Value, String> {
                self.1 += 1;
                Ok(p.clone())
            }
        }
        let dir = std::env::temp_dir().join(format!("studio-master-{}", std::process::id()));
        let root = dir.join("allowed");
        fs::create_dir(&dir).unwrap();
        fs::create_dir(&root).unwrap();
        fs::create_dir(root.join("second")).unwrap();
        let a = root.join("mix.WAV");
        let b = root.join("second/mix.WAV");
        let outside = dir.join("other.wav");
        for path in [&a, &b, &outside] {
            fs::write(path, [0; 128]).unwrap();
        }
        let mut session = Session::new(suhina_session::blank_project());
        session.save(&root.join("project.suhina"), false).unwrap();
        let mut host = Host(Projects::new(), 0);
        let active = host.0.add(session, None).unwrap().0;
        let call = |project, id: &str, params| RunParams {
            project,
            id: id.into(),
            expected_target: None,
            params: Some(params),
        };
        assert!(dispatch(&mut host, call(Some(active), "studio.masterLoad", json!({"a":a,"b":outside}))).is_err());
        assert!(dispatch(&mut host, call(Some(active), "studio.masterMeasure", json!({"path":outside}))).is_err());
        assert_eq!(host.1, 0);
        let inventory = super::super::commands();
        for (id, params) in [
            ("studio.masterMeasure", json!({"path":a})),
            ("studio.masterLoad", json!({"a":a,"b":b})),
            ("studio.masterControl", json!({"side":"B"})),
            ("studio.masterState", json!({})),
            ("studio.masterChain", json!({})),
        ] {
            assert!(inventory.iter().any(|row| row["id"] == id));
            assert!(dispatch(&mut host, call(None, id, params.clone())).is_err());
            let result = dispatch(&mut host, call(Some(active), id, params.clone())).unwrap();
            match id {
                "studio.masterLoad" => {
                    assert_eq!(result, json!({"a":a.canonicalize().unwrap(),"b":b.canonicalize().unwrap()}))
                }
                "studio.masterMeasure" => assert_eq!(result, json!({"path":a.canonicalize().unwrap()})),
                _ => assert_eq!(result, params),
            }
        }
        assert_eq!(host.1, 5);
        drop(host);
        fs::remove_dir_all(dir).unwrap();
    }
}
