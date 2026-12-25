// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later
//! Local Create settings and the provider boundary. Never forward arbitrary job fields.
use super::*;

fn controls(value: &V) -> bool {
    value.as_object().is_some_and(|m| {
        m.iter().all(|(key, n)| match key.as_str() {
            "variety" => n.as_f64().is_some_and(|n| n.fract() == 0.0 && (0.0..=4.0).contains(&n)),
            "audio_influence" | "style_influence" | "weirdness" => n.as_f64().is_some_and(|n| (0.0..=1.0).contains(&n)),
            _ => false,
        })
    })
}

fn valid(op: &str, key: &str, value: &V) -> bool {
    if op == "split" {
        return key == "mode" && matches!(value.as_str(), Some("two" | "twelve"));
    }
    let text = || value.as_str().is_some_and(|s| !s.trim().is_empty() && s.len() <= 16000);
    match op {
        "sounds" => {
            return match key {
                "description" | "title" => text(),
                "loop" => value.is_boolean(),
                "tempo" => value.as_f64().is_some_and(|n| (1.0..=300.0).contains(&n)),
                "key" => value.as_str().is_some_and(|s| {
                    matches!(
                        s.strip_suffix('m').unwrap_or(s),
                        "C" | "C#" | "D" | "D#" | "E" | "F" | "F#" | "G" | "G#" | "A" | "A#" | "B"
                    )
                }),
                _ => false,
            };
        }
        "mashup" if key == "additional_audio_id" => return uid(value).is_ok(),
        "mashup" if matches!(key, "voice_id" | "instrumental") => return false,
        "upload" => return key == "title" && text(),
        "speech" => {
            return match key {
                "script" | "prompt" | "style" | "title" | "negative_style" => text(),
                "backing_music" | "duration_strict" | "duration_guidance" => value.is_boolean(),
                "duration" => value.as_f64().is_some_and(|n| (15.0..=360.0).contains(&n)),
                "voice_id" => provider_id(value).is_some(),
                "workspace_id" => uid(value).is_ok(),
                "vocal_gender" => matches!(value.as_str(), Some("male" | "female")),
                _ => false,
            };
        }
        "video" => {
            return match key {
                "prompt" => text(),
                "model" | "resolution" => text() && value.as_str().is_some_and(|s| s.len() <= 128),
                "song_id" => uid(value).is_ok(),
                "song_start_s" => value.as_f64().is_some_and(|n| n >= 0.0),
                "duration_s" => value.as_f64().is_some_and(|n| n > 0.0),
                "aspect" => matches!(value.as_str(), Some("21:9" | "16:9" | "4:3" | "1:1" | "3:4" | "9:16")),
                "speed" => matches!(value.as_str(), Some("turbo" | "standard")),
                "lip_sync" => value.is_boolean(),
                _ => false,
            };
        }
        _ => {}
    }
    match key {
        "lyrics" | "style" | "title" | "model" | "negative_style" => text(),
        "custom_model_id" | "voice_id" | "workspace_id" => uid(value).is_ok(),
        "controls" => controls(value),
        "duration" => value.as_f64().is_some_and(|n| (15.0..=360.0).contains(&n)),
        "max_mode" => value.is_boolean(),
        "instrumental" => op != "cover" && value.is_boolean(),
        "continue_at" => op == "extend" && value.as_f64().is_some_and(|n| n >= 0.4),
        _ if op != "create" => false,
        "midi_upload_id" => uid(value).is_ok(),
        "description" => text() && value.as_str().is_some_and(|s| s.chars().count() <= 4000),
        "duration_guidance" | "duration_strict" => value.is_boolean(),
        "vocal_gender" => matches!(value.as_str(), Some("male" | "female")),
        "reference_audio_ids" => {
            value.as_array().is_some_and(|a| (1..=10).contains(&a.len()) && a.iter().all(|id| uid(id).is_ok()))
        }
        _ => false,
    }
}

pub(super) fn provider_id(value: &V) -> Option<&str> {
    value.as_str().filter(|s| {
        (1..=255).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    })
}

fn operation(v: &V) -> R<&str> {
    match v.get("operation") {
        None => Ok("create"),
        Some(value) => value
            .as_str()
            .filter(|op| {
                matches!(
                    *op,
                    "create" | "extend" | "cover" | "split" | "sounds" | "mashup" | "upload" | "speech" | "video"
                )
            })
            .ok_or_else(|| "Unknown operation".into()),
    }
}

fn settings(v: &V, ready: bool) -> R<V> {
    let op = operation(v)?;
    let mut out = json!({"provider":v["provider"]});
    if op != "create" {
        out["operation"] = json!(op);
    }
    if let Some(mode) = v.get("mode") {
        if !matches!(mode.as_str(), Some("simple" | "custom")) {
            return Err("Choose Simple or Custom.".into());
        }
        out["mode"] = mode.clone();
    }
    let source = matches!(op, "extend" | "cover" | "split" | "mashup");
    if !source && v.get("audio_id").is_some() {
        return Err("Unexpected source audio.".into());
    }
    if v["provider"] == "lyria" && op == "create" && v.get("suno").is_none() {
        if ready || v.get("prompt").is_some() {
            out["prompt"] = json!(prompt(v)?);
        }
        return Ok(out);
    }
    if v["provider"] != "suno" {
        return Err("Invalid provider settings.".into());
    }
    let args = match (v.get("suno"), v.get("prompt")) {
        (Some(args), None) => args.clone(),
        (None, Some(_)) if op == "create" => json!({"description":prompt(v)?}),
        _ => return Err("Choose one Suno input.".into()),
    };
    let options = args.as_object().ok_or("Expected Suno settings.")?;
    if !options.iter().all(|(k, val)| valid(op, k, val)) {
        return Err("Invalid Suno field, ID, control value or duration.".into());
    }
    if args.get("model").is_some() && args.get("custom_model_id").is_some() {
        return Err("Choose one model.".into());
    }
    if source && (ready || v.get("audio_id").is_some()) {
        out["audio_id"] = json!(uid(&v["audio_id"]).map_err(|_| "Select a source song.")?);
    }
    if ready {
        match op {
            "sounds" if !options.contains_key("description") => return Err("Describe a sound.".into()),
            "mashup"
                if uid(&args["additional_audio_id"]).ok() == uid(&out["audio_id"]).ok()
                    || !options.contains_key("additional_audio_id") =>
            {
                return Err("Select two different songs.".into());
            }
            "speech" => {
                let has = |k: &str| options.contains_key(k);
                if has("script") == has("prompt") {
                    return Err("Enter either a script or a speech prompt.".into());
                }
                if has("prompt") && (has("style") || has("negative_style")) {
                    return Err("Delivery style requires a script.".into());
                }
                let limit = if args["backing_music"] == true { 2887 } else { 2947 };
                if args["prompt"].as_str().is_some_and(|p| p.chars().count() > limit) {
                    return Err(format!("Speech prompt exceeds {limit} characters.").into());
                }
                if !has("duration") && (has("duration_guidance") || has("duration_strict")) {
                    return Err("Enter a duration for speech timing controls.".into());
                }
            }
            "video" => {
                if !options.contains_key("prompt") {
                    return Err("Enter a video prompt.".into());
                }
                if !options.contains_key("song_id")
                    && (options.contains_key("song_start_s") || options.contains_key("lip_sync"))
                {
                    return Err("Select a Suno song for timing or lip sync.".into());
                }
            }
            "extend" if args.get("continue_at").is_none() => return Err("Enter a continuation point.".into()),
            "split" if args.get("mode").is_none() => return Err("Select two or twelve stems.".into()),
            "create" => {
                let simple = args.get("description").is_some();
                if (simple
                    && (args.get("style").is_some()
                        || (args.get("lyrics").is_some() && args["instrumental"] != true)
                        || v["mode"] == "custom"))
                    || (!simple
                        && v["mode"] == "simple"
                        && (args.get("style").is_some() || args.get("lyrics").is_some()))
                {
                    return Err("Keep Simple description and Custom inputs separate.".into());
                }
                if !simple && args.get("lyrics").is_none() && args["instrumental"] != true {
                    return Err("Enter a description or lyrics, or choose Instrumental.".into());
                }
            }
            _ => {}
        }
    }
    out["suno"] = args;
    Ok(out)
}

pub(super) fn payload(v: &V, id: &str) -> R<(&'static str, V)> {
    let mut saved = settings(v, true)?;
    let tool = match operation(v)? {
        "sounds" => "sounds-create",
        "mashup" => "audio-mashups-create",
        "upload" => "audio-upload-create",
        "video" => "video-create",
        "speech" => "speech-create",
        "split" => "audio-stems-create",
        "cover" => "audio-covers-create",
        "extend" => "audio-extensions-create",
        _ => "audio-create",
    };
    let mut args = saved["suno"].take();
    if !args.is_object() {
        return Err("Missing Suno options".into());
    }
    if let Some(source) = saved.get("audio_id") {
        args["id"] = source.clone()
    }
    if let Some(n) = args["controls"]["variety"].as_f64() {
        args["controls"]["variety"] = json!(n as u8);
    }
    if tool != "audio-upload-create" {
        args["idempotency_key"] = json!(id);
    }
    Ok((tool, args))
}

pub(super) fn validate(v: &V) -> V {
    match settings(v, true) {
        Ok(_) if v["operation"] == "upload" => jobs::review_upload(v),
        Ok(_) => json!({"ok":true,"message":"Ready for review."}),
        Err(e) => json!({"ok":false,"message":e.to_string()}),
    }
}

fn document(v: &V, preset: bool) -> R<V> {
    let mut doc = settings(v, false)?;
    if doc["operation"] == "upload" {
        return Err("Choose an upload from the native file picker.".into());
    }
    if preset {
        if let Some(map) = doc.as_object_mut() {
            map.remove("prompt");
            map.remove("audio_id");
        }
        if let Some(map) = doc.get_mut("suno").and_then(V::as_object_mut) {
            for key in [
                "title",
                "description",
                "lyrics",
                "script",
                "prompt",
                "additional_audio_id",
                "song_id",
                "song_start_s",
                "lip_sync",
                "reference_audio_ids",
                "midi_upload_id",
                "continue_at",
            ] {
                map.remove(key);
            }
        }
    }
    Ok(doc)
}

pub(super) fn local(root: &Path, v: &V) -> R<V> {
    let op = v["op"].as_str().ok_or("Missing operation")?;
    let preset = op.ends_with("_preset");
    let dir = root.join(if preset { "CreatePresets" } else { "CreateDrafts" });
    let (id, mut doc) = if op.starts_with("studio_save_") {
        let doc = document(v, preset)?;
        let id = Uuid::new_v4().to_string();
        let bytes = serde_json::to_vec(&doc)?;
        if bytes.len() > 128 * 1024 {
            return Err("Draft too large".into());
        }
        publish(&dir, &format!("{id}.json"), &bytes)?;
        (id, doc)
    } else {
        let path = if let Some(id) = v.get("id") {
            dir.join(format!("{}.json", uid(id)?))
        } else {
            let file = fs::read_dir(&dir)
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| e.path())
                .filter(|p| !p.is_symlink() && p.is_file() && p.extension().is_some_and(|s| s == "json"))
                .max_by_key(|p| p.metadata().and_then(|m| m.modified()).ok());
            let Some(file) = file else { return Ok(json!({"ok":false,"message":"Nothing saved yet."})) };
            file
        };
        if path.is_symlink() || !path.is_file() {
            return Err("Invalid saved file".into());
        }
        let id = Uuid::parse_str(path.file_stem().and_then(|s| s.to_str()).ok_or("Invalid name")?)?.to_string();
        let stored = serde_json::from_reader(fs::File::open(path)?.take(128 * 1024))?;
        (id, document(&stored, preset)?)
    };
    doc["id"] = json!(id);
    doc["ok"] = json!(true);
    doc["sent"] = json!(false);
    doc["message"] = json!(match op {
        "studio_save_draft" => "Draft saved locally.",
        "studio_save_preset" => "Preset saved locally.",
        _ => "Loaded locally. Review before generating.",
    });
    Ok(doc)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn generation_routes_and_idempotency() {
        let id = Uuid::new_v4().to_string();
        let job = Uuid::new_v4().to_string();
        let options = json!({"description":"test","controls":{"weirdness":0,"style_influence":1.0,"audio_influence":0.3,"variety":4},
            "instrumental":true,"max_mode":false,"duration":15,"duration_guidance":false,"duration_strict":true,"model":"v6",
            "workspace_id":id,"midi_upload_id":id,"reference_audio_ids":[id]});
        let simple = json!({"provider":"suno","suno":options,"mode":"simple"});
        let (tool, mut args) = payload(&simple, &job).unwrap();
        assert_eq!(tool, "audio-create");
        assert_eq!(args.as_object_mut().unwrap().remove("idempotency_key"), Some(json!(job)));
        assert_eq!(args, options);
        let custom = json!({"provider":"suno","mode":"custom","suno":{"lyrics":"text","title":"name","style":"test","negative_style":"other","voice_id":id,"vocal_gender":"female","custom_model_id":id}});
        assert!(payload(&custom, &job).is_ok());
        for (op, tool, settings) in [
            ("extend", "audio-extensions-create", json!({"continue_at":0.4})),
            ("cover", "audio-covers-create", json!({})),
            ("split", "audio-stems-create", json!({"mode":"twelve"})),
        ] {
            let v = json!({"provider":"suno","operation":op,"audio_id":id,"suno":settings});
            let (route, args) = payload(&v, &job).unwrap();
            assert_eq!(route, tool);
            assert_eq!(args["id"], id);
            assert_eq!(args["idempotency_key"], job);
            assert!(jobs::request(&v).is_err());
            let mut confirmed = v;
            confirmed["confirmed"] = json!(true);
            assert!(jobs::request(&confirmed).unwrap());
        }
    }

    #[test]
    fn invalid_options_never_reach_provider() {
        let id = Uuid::new_v4().to_string();
        for args in [
            json!({"description":"abc","style":"test"}),
            json!({"description":"abc","lyrics":"test"}),
            json!({"instrumental":true,"duration":361}),
            json!({"description":"abc","controls":{"weirdness":-1}}),
            json!({"description":"abc","controls":{"variety":1.2}}),
            json!({"description":"abc","idempotency_key":"bad"}),
            json!({"description":"abc","token":"bad"}),
            json!({"instrumental":true,"model":"v6","custom_model_id":id}),
            json!({"description":"abc","reference_audio_ids":vec![&id;11]}),
        ] {
            let v = json!({"provider":"suno","suno":args,"confirmed":true});
            assert_eq!(validate(&v)["ok"], false, "{v}");
            assert!(jobs::request(&v).is_err());
        }
        assert!(jobs::request(&json!({"provider":"suno","operation":"split","audio_id":id,"confirmed":true})).is_err());
        for fmt in ["mp3", "wav", "flac"] {
            let v = json!({"provider":"suno","audio_id":id,"confirmed":true,"format":fmt});
            if fmt == "flac" { assert!(jobs::request(&v).is_err()) } else { assert!(!jobs::request(&v).unwrap()) }
        }
    }

    #[test]
    fn local_roundtrip_omits_private_and_transient_fields() {
        let root = tempfile::tempdir().unwrap();
        let source = Uuid::new_v4().to_string();
        let mut v = json!({"op":"studio_save_draft","provider":"suno","id":"job","token":"private","confirmed":true,"mode":"simple",
            "suno":{"description":"sample","reference_audio_ids":[source],"controls":{"variety":0}}});
        let draft = local(root.path(), &v).unwrap();
        assert_eq!(draft["sent"], false);
        v["op"] = json!("studio_save_preset");
        local(root.path(), &v).unwrap();
        let preset = local(root.path(), &json!({"op":"studio_load_preset"})).unwrap();
        assert_eq!(preset["suno"], json!({"controls":{"variety":0}}));
        let load = local(root.path(), &json!({"op":"studio_load_draft","id":draft["id"]})).unwrap();
        assert_eq!(load["suno"], v["suno"]);
        assert_eq!(load["mode"], "simple");
        assert!(load.get("operation").is_none());
        assert!(load.get("confirmed").is_none());
        assert!(!load.to_string().contains("private"));
        assert_ne!(load["id"], "job");
        assert!(local(root.path(), &json!({"op":"studio_load_draft","id":"../"})).is_err());
    }
}
