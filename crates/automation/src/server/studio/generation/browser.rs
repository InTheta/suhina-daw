// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Wire shapes for the native browser and Create panel. Provider rules run before review.
use super::{Value, json, uuid};

fn text(limit: usize) -> Value {
    json!({"type":"string","maxLength":limit})
}
fn choice(items: &[&str]) -> Value {
    json!({"type":"string","enum":items})
}
fn object(properties: Value) -> Value {
    json!({"type":"object","properties":properties,"additionalProperties":false})
}
fn draft() -> Value {
    let id = json!({"type":"string","format":"uuid","pattern":super::UUID_PATTERN});
    let influence = json!({"type":"number","minimum":0,"maximum":1});
    let controls = object(json!({"style_influence":influence,"audio_influence":influence,
        "weirdness":influence,"variety":{"type":"integer","minimum":0,"maximum":4}}));
    let flag = json!({"type":"boolean"});
    let settings = object(json!({
        "title":text(500),"lyrics":text(16000),"description":text(4000),"style":text(4000),
        "negative_style":text(4000),"model":text(128),"instrumental":flag,"max_mode":flag,
        "duration":{"type":"number","minimum":15,"maximum":360},"duration_guidance":flag,"duration_strict":flag,
        "additional_audio_id":id,"script":text(16000),"prompt":text(16000),"backing_music":flag,
        "song_id":id,"song_start_s":{"type":"number","minimum":0},"duration_s":{"type":"number","minimum":0},
        "aspect":choice(&["21:9","16:9","4:3","1:1","3:4","9:16"]),"speed":choice(&["turbo","standard"]),
        "resolution":text(128),"lip_sync":flag,"loop":flag,"tempo":{"type":"integer","minimum":1,"maximum":300},"key":text(3),
        "workspace_id":id,"voice_id":text(128),"custom_model_id":id,"midi_upload_id":id,
        "reference_audio_ids":{"type":"array","maxItems":10,"items":id},
        "vocal_gender":choice(&["male","female"]),"controls":controls,
        "continue_at":{"type":"number","minimum":0.4},"mode":choice(&["two","twelve"])
    }));
    json!({"provider":choice(&["suno","lyria"]),"prompt":text(4000),"suno":settings,
        "mode":choice(&["simple","custom"]),"audio_id":id,"format":choice(&["mp3","wav"]),
        "upload_path":text(4096),"operation":choice(&["cover","extend","split","mashup","speech","sounds","video","upload"])})
}
fn locations() -> Value {
    choice(&["songs", "liked", "playlists", "albums", "workspaces", "playlist", "album", "workspace"])
}
pub(super) fn library() -> Value {
    let id = json!({"type":"string","format":"uuid","pattern":super::UUID_PATTERN});
    json!({"action":choice(&["status","lyria_key","costs","video_models","search","stems","analysis","draft","voices","models","workspaces"]),
        "source":choice(&["songs","liked","playlists","albums","workspaces","playlist","album","workspace","voices","models"]),
        "audio_id":id,"group_id":id,"collection":choice(&["own","loved","shared"]),"folder_id":id,"cursor":text(8192),"query":text(200),
        "limit":{"type":"integer","minimum":1,"maximum":50},"liked":{"type":"boolean"},"downloaded":{"type":"boolean"},
        "visibility":choice(&["public","private"]),"origin":choice(&["upload","cover","extension","remaster"])})
}
fn specification(id: &str) -> Option<(&'static str, Value, Value)> {
    Some(match id {
        "studio.browser.open" => (
            "Show a source in the existing browser. Use next for the next page, native to return to normal files or closed to hide it.",
            json!({"source":choice(&["native","closed","suno","takes","collections","lyria"]),
            "location":locations(),"query":text(200),"folder_id":{"type":"string","format":"uuid","pattern":super::UUID_PATTERN},"next":{"type":"boolean"}}),
            json!(["source"]),
        ),
        "studio.browser.list" => ("Read the browser results, selection and loading state.", json!({}), json!([])),
        "studio.browser.select" => {
            ("Select a browser result by its listed ID.", json!({"id":text(4096)}), json!(["id"]))
        }
        "studio.browser.action" => (
            "Open a Suno song in Create for review. No submission.",
            json!({
            "id":{"type":"string","format":"uuid","pattern":super::UUID_PATTERN},"title":text(500),
            "action":choice(&["create","cover","extend","split","video","mashup","mashup_second","download","mp3","wav"])}),
            json!(["id", "action"]),
        ),
        "studio.editDraft" => (
            "Populate Create without submitting. Use provider and prompt or structured suno settings.",
            draft(),
            json!(["provider"]),
        ),
        "studio.saveDraft" => ("Save a local draft. Omit fields to use the current editor.", draft(), json!([])),
        "studio.savePreset" => {
            ("Save local creation settings. Omit fields to use the current editor.", draft(), json!([]))
        }
        "studio.loadDraft" => (
            "Restore a saved local draft into Create.",
            json!({"id":{"type":"string","format":"uuid","pattern":super::UUID_PATTERN}}),
            json!([]),
        ),
        "studio.loadPreset" => (
            "Restore saved provider settings into Create.",
            json!({"id":{"type":"string","format":"uuid","pattern":super::UUID_PATTERN}}),
            json!([]),
        ),
        _ => return None,
    })
}
pub(super) fn commands() -> Vec<Value> {
    [
        "studio.browser.open",
        "studio.browser.list",
        "studio.browser.select",
        "studio.browser.action",
        "studio.editDraft",
        "studio.saveDraft",
        "studio.savePreset",
        "studio.loadDraft",
        "studio.loadPreset",
    ]
    .into_iter()
    .filter_map(|id| {
        let (label, properties, required) = specification(id)?;
        let effect = if id == "studio.browser.list" { "read" } else { "change" };
        Some(json!({"id":id,"target":"project","effect":effect,"label":label,
                "params":{"type":"object","additionalProperties":false,"properties":properties,"required":required}}))
    })
    .collect()
}
fn matches_field(value: &Value, schema: &Value) -> bool {
    if let Some(values) = schema["enum"].as_array() {
        return values.contains(value);
    }
    match schema["type"].as_str() {
        Some("string") if schema["format"] == "uuid" => uuid(value),
        Some("string") => value.as_str().is_some_and(|s| {
            !s.contains('\0') && s.chars().count() as u64 <= schema["maxLength"].as_u64().unwrap_or(0)
        }),
        Some("boolean") => value.is_boolean(),
        Some("number" | "integer") => value.as_f64().is_some_and(|v| {
            v.is_finite()
                && v >= schema["minimum"].as_f64().unwrap_or(0.)
                && v <= schema["maximum"].as_f64().unwrap_or(f64::MAX)
                && (schema["type"] != "integer" || value.is_u64())
        }),
        Some("object") => fields(value, &schema["properties"]),
        Some("array") => value.as_array().is_some_and(|a| {
            a.len() as u64 <= schema["maxItems"].as_u64().unwrap_or(0)
                && a.iter().all(|v| matches_field(v, &schema["items"]))
        }),
        _ => false,
    }
}
fn fields(p: &Value, schema: &Value) -> bool {
    p.as_object().is_some_and(|o| o.iter().all(|(k, v)| matches_field(v, &schema[k])))
}
pub(super) fn valid_library(p: &Value) -> bool {
    fields(p, &library())
        && p.get("audio_id").is_none()
        && p.get("group_id").is_none()
        && !p["query"].as_str().is_some_and(|s| s.contains(char::is_control))
}
pub(super) fn draft_fields() -> Value {
    draft()
}
pub(super) fn valid(id: &str, p: &Value) -> bool {
    if matches!(id, "studio.generationDraft" | "studio.editDraft" | "studio.saveDraft" | "studio.savePreset") {
        let Some(map) = p.as_object() else { return false };
        if map.is_empty() {
            return matches!(id, "studio.saveDraft" | "studio.savePreset");
        }
        if !fields(p, &draft()) {
            return false;
        }
        if let Some(prompt) = p["prompt"].as_str() {
            return map.len() == 2 && p["provider"].is_string() && !prompt.trim().is_empty();
        }
        if p["provider"] != "suno" {
            return false;
        }
        if p["suno"].is_object() {
            let operation = p["operation"].as_str();
            let upload = operation == Some("upload");
            return !map.contains_key("format")
                && map.contains_key("audio_id") == matches!(operation, Some("cover" | "extend" | "split" | "mashup"))
                && map.contains_key("upload_path") == upload
                && (!upload
                    || (matches!(id, "studio.editDraft" | "studio.generationDraft")
                        && p["upload_path"].as_str().is_some_and(|s| !s.trim().is_empty())))
                && (operation == Some("mashup")) == p["suno"].get("additional_audio_id").is_some();
        }
        return id == "studio.generationDraft"
            && map.contains_key("audio_id")
            && !map.contains_key("mode")
            && !map.contains_key("upload_path")
            && !map.contains_key("operation");
    }
    let Some((_, props, required)) = specification(id) else { return false };
    fields(p, &props)
        && required.as_array().is_some_and(|keys| {
            keys.iter().all(|key| {
                p[key.as_str().unwrap_or_default()]
                    .as_str()
                    .is_some_and(|s| !s.trim().is_empty() && !s.contains(char::is_control))
            })
        })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn nested_options_are_bounded_and_cannot_submit() {
        let mut p = json!({"provider":"suno","suno":{"lyrics":"a\nb","controls":{"weirdness":0.5}}});
        assert!(valid("studio.generationDraft", &p));
        p["suno"]["controls"]["weirdness"] = json!(1.1);
        assert!(!valid("studio.generationDraft", &p));
        p["suno"]["controls"] = json!({"confirmed":true});
        assert!(!valid("studio.editDraft", &p));
        assert!(!valid("studio.saveDraft", &json!({"path":"x"})));
        assert!(!valid("studio.browser.open", &json!({"source":"local","path":"x"})));
        assert!(valid("studio.browser.open", &json!({"source":"suno","location":"albums"})));
        assert!(valid("studio.browser.list", &json!({})));
        assert!(!valid("studio.browser.action", &json!({"id":"x","action":"submit"})));
    }
}
