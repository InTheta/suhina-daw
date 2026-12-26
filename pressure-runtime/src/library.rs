// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later
mod audio;
mod browser;
mod collect;
mod create;
mod inventory;
mod jobs;
use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use std::io::{BufRead, BufReader};

fn clean(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(96).collect()
}
fn uid(v: &V) -> R<String> {
    Ok(Uuid::parse_str(v.as_str().ok_or("Missing ID")?)?.to_string())
}
fn cached(id: &str) -> Option<PathBuf> {
    cached_format(id, None)
}
fn cached_format(id: &str, format: Option<&str>) -> Option<PathBuf> {
    let root = home().ok()?.join("Suno");
    let dir = root.join(Uuid::parse_str(id).ok()?.to_string());
    if dir.canonicalize().ok()?.parent() != Some(root.canonicalize().ok()?.as_path()) {
        return None;
    }
    fs::read_dir(dir).ok()?.flatten().map(|e| e.path()).find(|p| {
        !p.is_symlink()
            && format.is_none_or(|fmt| p.extension().is_some_and(|e| e == fmt))
            && p.is_file()
            && p.metadata().is_ok_and(|m| m.len() > 44)
            && matches!(p.extension().and_then(|x| x.to_str()), Some("wav" | "mp3"))
    })
}
fn take(name: &str) -> &str {
    if let Some((title, part)) = name.rsplit_once('-')
        && matches!(
            part.to_ascii_lowercase().as_str(),
            "backing_vocals"
                | "backing vocals"
                | "vocals"
                | "instrumental"
                | "drums"
                | "bass"
                | "guitar"
                | "keyboard"
                | "percussion"
                | "strings"
                | "synth"
                | "fx"
                | "brass"
                | "woodwinds"
        )
    {
        return title.trim();
    }
    "Full mixes"
}
fn files() -> R<V> {
    Ok(inventory::list(&home()?))
}
fn prompt(v: &V) -> R<&str> {
    let text = v["prompt"].as_str().unwrap_or("").trim();
    if text.is_empty() || text.chars().count() > 4000 {
        return Err("Invalid prompt".into());
    }
    Ok(text)
}
fn music(r: impl Read) -> R<Vec<u8>> {
    let mut parts = Vec::new();
    let mut done = false;
    for line in BufReader::new(r.take(64_000_000)).lines() {
        let line = line?;
        let Some(data) = line.strip_prefix("data:") else { continue };
        if data.trim() == "[DONE]" {
            done = true;
            break;
        }
        let event: V = serde_json::from_str(data)?;
        if !event["error"].is_null() {
            return Err("Stream error".into());
        }
        for choice in event["choices"].as_array().into_iter().flatten() {
            if matches!(choice["finish_reason"].as_str(), Some("length" | "error" | "content_filter")) {
                return Err("Incomplete".into());
            }
            if let Some(p) = choice["delta"]["audio"]["data"].as_str() {
                parts.push(p.to_owned())
            }
        }
    }
    if !done {
        return Err("Truncated".into());
    }
    let raw = STANDARD.decode(parts.concat()).or_else(|_| {
        let mut bytes = vec![];
        for p in parts {
            STANDARD.decode_vec(p, &mut bytes)?;
        }
        Ok::<_, base64::DecodeError>(bytes)
    })?;
    if raw.len() < 1024 || !mp3(&raw) {
        return Err("Expected MP3".into());
    }
    Ok(raw)
}
fn mp3(b: &[u8]) -> bool {
    b.starts_with(b"ID3") || matches!(b,[255,n,..] if n&224==224)
}
fn publish(dir: &Path, name: &str, raw: &[u8]) -> R<PathBuf> {
    fs::create_dir_all(dir)?;
    let target = dir.join(name);
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    tmp.write_all(raw)?;
    tmp.flush()?;
    tmp.persist_noclobber(&target)?;
    Ok(target)
}
fn fetch(tool: &str, args: V) -> R<V> {
    let temp = tempfile::tempdir()?;
    let mut cmd = command(&binary("Codex")?);
    cmd.arg("app-server").current_dir(temp.path());
    let mut proc = rpc::Peer::new(cmd)?;
    proc.request(
        "initialize",
        json!({"clientInfo":{"name":"pressure_suno","version":"2.0"},"capabilities":{"experimentalApi":true}}),
    )?;
    proc.notify("initialized", json!({}))?;
    let servers = proc.request("mcpServerStatus/list", json!({"serverName":"suno"}))?;
    let server =
        servers["data"].as_array().and_then(|a| a.iter().find(|s| s["name"] == "suno")).ok_or("Suno unavailable")?;
    if server["authStatus"] == "notLoggedIn" {
        return Err("login".into());
    }
    if server["tools"].get(tool).is_none() {
        return Err("Unavailable".into());
    }
    let t = proc.request("thread/start", json!({"ephemeral":true,"sandbox":"read-only","approvalPolicy":"never"}))?;
    let r = proc.request(
        "mcpServer/tool/call",
        json!({"threadId":t["thread"]["id"],"server":"suno","tool":tool,"arguments":args}),
    )?;
    let mut data: V = if r["structuredContent"].is_object() {
        r["structuredContent"].clone()
    } else {
        serde_json::from_str(r["content"][0]["text"].as_str().ok_or("Bad response")?)?
    };
    if tool == "account-usage" && data.is_object() {
        data["tools"] = json!(server["tools"].as_object().ok_or("Missing tools")?.keys().collect::<Vec<_>>());
    }
    if tool == "audio-download" && data["status"] == "requires_credit" {
        return Ok(data);
    }
    if tool == "audio-download"
        && matches!(
            data["reason"].as_str(),
            Some(
                "plan_required"
                    | "format_unsupported"
                    | "no_permission"
                    | "quota_exhausted"
                    | "daily_limit_exceeded"
                    | "rate_limited"
            )
        )
    {
        return Ok(data);
    }
    if r["isError"] == true {
        return Err(match data["code"].as_str().or_else(|| data["reason"].as_str()) {
            Some("unauthorized" | "unauthenticated" | "invalid_token") => "login",
            Some("no_permission" | "forbidden" | "permission_denied") => "access_denied",
            Some("quota_exhausted" | "daily_limit_exceeded" | "rate_limited") => "quota_exhausted",
            _ => "Suno refused",
        }
        .into());
    }
    Ok(data)
}
fn download(id: &str, format: Option<&str>) -> R<jobs::ResultData> {
    use jobs::ResultData;
    if let Some(p) = cached_format(id, format) {
        return Ok(ResultData::Cached(p));
    }
    prepare(id, format, fetch)
}
fn prepare(id: &str, format: Option<&str>, mut read: impl FnMut(&str, V) -> R<V>) -> R<jobs::ResultData> {
    use jobs::ResultData;
    let song = read("audio-retrieve", json!({"id":id}))?;
    if song["status"] != "complete" {
        return Err("Not ready".into());
    }
    for fmt in ["wav", "mp3"].into_iter().filter(|f| format.is_none_or(|fmt| *f == fmt)) {
        let data = read("audio-download", json!({"id":id,"format":fmt}))?;
        if data["status"] == "requires_credit" {
            return Ok(ResultData::Blocked(
                "audio_locked",
                "One download credit unlocks the song and its stems in Suno. No credit used.",
            ));
        }
        if data["status"] == "processing" {
            return Ok(ResultData::Failed("Audio is still being prepared by Suno."));
        }
        match data["reason"].as_str() {
            Some("plan_required" | "format_unsupported") if format.is_none() && fmt == "wav" => continue,
            Some("plan_required" | "format_unsupported") => {
                return Ok(ResultData::Blocked("format_unavailable", "Format unavailable on this plan."));
            }
            Some("no_permission") => {
                return Ok(ResultData::Blocked("access_denied", "This account cannot download the song."));
            }
            Some("quota_exhausted" | "daily_limit_exceeded" | "rate_limited") => {
                return Ok(ResultData::Blocked("quota_exhausted", "Suno download limit reached."));
            }
            _ => {}
        }
        if data["status"] != "ok" || data["format"] != fmt {
            return Err("Refused".into());
        }
        let url = data["url"].as_str().ok_or("No URL")?;
        if !["https://suno-data-uploads.s3.amazonaws.com/", "https://cdn1.suno.ai/", "https://cdn1.suno.com/"]
            .iter()
            .any(|h| url.starts_with(h))
        {
            return Err("Unexpected host".into());
        }
        let response = http().get(url).call()?;
        let len = response.headers().get("content-length").ok_or("Size unknown")?.to_str()?.parse::<u64>()?;
        if response.status().as_u16() != 200 || !(45..=400_000_000).contains(&len) {
            return Err("Bad file".into());
        }
        let mut raw = Vec::new();
        response.into_body().into_reader().take(len + 1).read_to_end(&mut raw)?;
        if raw.len() as u64 != len
            || if fmt == "wav" { !raw.starts_with(b"RIFF") || raw.get(8..12) != Some(b"WAVE") } else { !mp3(&raw) }
        {
            return Err("Incomplete audio".into());
        }
        let title = clean(song["title"].as_str().unwrap_or("Untitled"))
            .replace(|c: char| !c.is_alphanumeric() && !" ._-()".contains(c), "_");
        let root = home()?.join("Suno");
        let dir = root.join(id);
        fs::create_dir_all(&dir)?;
        if dir.canonicalize()?.parent() != Some(root.canonicalize()?.as_path()) {
            return Err("Bad folder".into());
        }
        return Ok(ResultData::Audio(dir.join(format!("Suno - {title}.{fmt}")), raw));
    }
    Err("No format".into())
}
pub fn dispatch(v: &V) -> R<V> {
    let root = home()?;
    match v["op"].as_str().unwrap_or_default() {
        "studio_files" | "studio_takes" => files(),
        "suno_video_models" => {
            let data = fetch("visuals-models", json!({}))?;
            let models: Vec<_> = data["models"]
                .as_array()
                .ok_or("Missing models")?
                .iter()
                .filter(|m| {
                    m["media_type"] == "video"
                        && m["tasks"].as_array().is_some_and(|tasks| tasks.iter().any(|t| t == "text_to_video"))
                })
                .take(64)
                .map(|m| json!({"id":m["id"],"label":m["label"],"resolutions":m["resolutions"]}))
                .collect();
            Ok(json!({"ok":true,"message":format!("{} video models available",models.len()),"models":models}))
        }
        "generation_quote" => jobs::quote(v, fetch),
        "generation_validate" => Ok(create::validate(v)),
        "studio_save_draft" | "studio_load_draft" | "studio_save_preset" | "studio_load_preset" => {
            create::local(&root, v)
        }
        "studio_collect" => Ok(collect::dispatch(&root, v)),
        "generation_submit" | "generation_cancel" | "generation_status" | "generation_list" => jobs::dispatch(&root, v),
        "studio_lyria_draft" => {
            let id = Uuid::new_v4();
            publish(&root.join("Drafts"), &format!("{id}.txt"), prompt(v)?.as_bytes())?;
            Ok(json!({"id":id.to_string(),"sent":false,"review":"Generation > Load latest MCP draft"}))
        }
        "studio_draft" => {
            let p = fs::read_dir(root.join("Drafts"))
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| e.path())
                .filter(|p| {
                    !p.is_symlink()
                        && p.extension().is_some_and(|e| e == "txt")
                        && p.metadata().is_ok_and(|m| m.len() <= 16000)
                })
                .max_by_key(|p| p.metadata().and_then(|m| m.modified()).ok());
            if let Some(p) = p {
                Ok(json!({"ok":true,"message":"Review this draft before generating.","draft":fs::read_to_string(p)?}))
            } else {
                Ok(json!({"ok":false,"message":"No drafts yet."}))
            }
        }
        "suno_login" | "suno_status" => {
            if v["op"] == "suno_login" {
                let mut c = command(&binary("Codex")?);
                c.args(["mcp", "login", "suno"]);
                run(c, "", 150)?;
            }
            let data = match fetch("account-usage", json!({})) {
                Ok(data) if data["suno_account"].is_object() => data,
                result => {
                    let (code, message) = match result.err().map(|e| e.to_string()).as_deref() {
                        Some("login") => ("sign_in_required", "Sign in to Suno and check the account again."),
                        Some("Unavailable" | "access_denied") => {
                            ("access_denied", "Check Suno account permissions in Codex.")
                        }
                        Some("quota_exhausted") => ("quota_exhausted", "Check the Suno usage limit before continuing."),
                        Some("Suno unavailable") => {
                            ("provider_missing", "Connect Suno in Codex and check the account again.")
                        }
                        _ => ("account_unknown", "Could not verify Suno usage. Check the Codex connection."),
                    };
                    return Ok(
                        json!({"ok":false,"code":code,"message":message,"needs_login":code=="sign_in_required"}),
                    );
                }
            };
            let a = &data["suno_account"];
            let stems = data["features"].as_array().is_some_and(|items| items.iter().any(|i| i == "generate.stems"));
            Ok(
                json!({"ok":true,"message":format!("{} · {} credits · {} downloads",a["plan"]["name"].as_str().unwrap_or("Suno"),a["credits_remaining"],a["download_credits_remaining"]),"stems":stems,"features":data["features"],"tools":data["tools"],"allowed_models":data["allowed_models"],"credits":a["credits_remaining"],"downloads":a["download_credits_remaining"]}),
            )
        }
        "lyria_key" => Ok(json!({"ok":true,"configured":key().is_ok()})),
        "suno_costs" => Ok(json!({"ok":true,"costs":fetch("audio-costs",json!({}))?})),
        "suno_library" => browser::list(&root, v, fetch),
        "suno_import" => {
            let audio_id = uid(&v["audio_id"])?;
            let mut response = jobs::dispatch(
                &root,
                &json!({"op":"generation_submit","provider":"suno",
                "confirmed":true,"format":v["format"],"audio_id":audio_id,"id":Uuid::new_v4().to_string()}),
            )?;
            response["id"] = json!(audio_id);
            response["ok"] = json!(response["state"] == "complete");
            Ok(response)
        }
        "suno_analysis" => {
            let data = fetch("audio-analysis", json!({"id":uid(&v["audio_id"])?}))?;
            Ok(
                json!({"ok":true,"data":{"bpm":data["bpm"],"key":data["key"],"sections":data["sections"],"duration_s":data["duration_s"]}}),
            )
        }
        "studio_group" | "suno_stems" => {
            let group = uid(&v["group_id"])?;
            let source = uid(&v["audio_id"])?;
            let data = fetch("audio-stems-retrieve", json!({"id":source,"group_id":group}))?;
            browser::group(&root, &source, &group, &data)
        }
        _ => Err("Unknown operation".into()),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn original_takes() {
        assert_ne!(take("Bring It A1-drums"), take("Bring It A2-drums"));
        assert_eq!(take("Bring It A1-backing_vocals"), "Bring It A1");
        assert_eq!(take("Song"), "Full mixes");
    }
    #[test]
    fn preparation_never_unlocks_or_substitutes_an_explicit_format() {
        for fmt in [None, Some("wav"), Some("mp3")] {
            let mut formats = vec![];
            let result = prepare("fixture", fmt, |tool, args| {
                if tool == "audio-retrieve" {
                    return Ok(json!({"status":"complete"}));
                }
                assert_eq!(tool, "audio-download");
                assert!(args.get("confirm").is_none());
                formats.push(args["format"].clone());
                if args["format"] == "wav" {
                    return Ok(json!({"reason":"plan_required"}));
                }
                Ok(json!({"status":"requires_credit"}))
            })
            .unwrap();
            let jobs::ResultData::Blocked(code, reason) = result else { panic!("unexpected preparation") };
            assert_eq!(reason.contains("credit"), fmt != Some("wav"));
            assert_eq!(code, if fmt == Some("wav") { "format_unavailable" } else { "audio_locked" });
            assert_eq!(json!(formats), fmt.map_or_else(|| json!(["wav", "mp3"]), |f| json!([f])));
        }
    }
    #[test]
    fn no_spend() {
        assert!(jobs::request(&json!({"provider":"lyria","confirmed":1})).is_err());
        assert!(music(&b"data: {}"[..]).is_err());
        assert!(uid(&json!("../file")).is_err());
    }
}
