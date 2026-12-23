// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later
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
    let root = home().ok()?.join("Suno");
    let dir = root.join(Uuid::parse_str(id).ok()?.to_string());
    if dir.canonicalize().ok()?.parent() != Some(root.canonicalize().ok()?.as_path()) {
        return None;
    }
    fs::read_dir(dir).ok()?.flatten().map(|e| e.path()).find(|p| {
        !p.is_symlink()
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
    let root = home()?;
    let mut rows = vec![];
    for dir in fs::read_dir(root.join("Suno")).into_iter().flatten().flatten().take(4096) {
        let id = dir.file_name().to_string_lossy().to_string();
        if let Some(p) = cached(&id) {
            let title = p.file_stem().and_then(|x| x.to_str()).unwrap_or("").trim_start_matches("Suno - ");
            let mut label = take(title).to_string();
            let meta = root.join("StemGroups").join(format!("{id}.json"));
            if !meta.is_symlink()
                && meta.metadata().is_ok_and(|m| m.len() < 1024)
                && let Ok(v) = serde_json::from_slice::<V>(&fs::read(meta)?)
                && let Ok(group) = uid(&v["group"])
            {
                label = format!(
                    "Split {} / Take {}",
                    group.chars().take(10).collect::<String>(),
                    v["take"].as_str().unwrap_or("?")
                );
            }
            rows.push(json!({"take":label,"path":p}));
        }
    }
    for item in fs::read_dir(root.join("Lyria")).into_iter().flatten().flatten().take(2048) {
        let p = item.path();
        if p.is_file() && !p.is_symlink() && p.extension().is_some_and(|s| s == "mp3") {
            rows.push(json!({"take":"Lyria 4","path":p}));
        }
    }
    rows.sort_by_key(|x| Path::new(x["path"].as_str().unwrap_or("")).file_name().map(|s| s.to_owned()));
    let total = rows.len();
    rows.truncate(2048);
    Ok(json!({"ok":true,"message":format!("{} of {total} local files",rows.len()),"files":rows}))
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
fn lyria(v: &V) -> R<V> {
    if v["confirmed"] != true {
        return Err("Approval required".into());
    }
    let input = prompt(v)?;
    let dir = home()?.join("Lyria");
    fs::create_dir_all(&dir)?;
    let body = router(
        json!({"model":"google/lyria-4","messages":[{"role":"user","content":input}],"modalities":["text","audio"],"audio":{"format":"mp3"},"stream":true}),
    )?;
    let data = music(body.into_reader())?;
    let name = format!("Lyria - {}.mp3", Uuid::new_v4());
    publish(&dir, &name, &data)?;
    let mut result = files()?;
    result["select"] = json!("Lyria 4");
    result["message"] = json!(format!("Saved {name}"));
    Ok(result)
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
    let data: V = serde_json::from_str(r["content"][0]["text"].as_str().ok_or("Bad response")?)?;
    if r["isError"] == true {
        return Err(if matches!(data["code"].as_str(), Some("unauthorized" | "unauthenticated" | "invalid_token")) {
            "login"
        } else {
            "Suno refused"
        }
        .into());
    }
    Ok(data)
}
fn download(id: &str) -> R<V> {
    let ready = |p: PathBuf| json!({"ok":true,"message":"Ready. Refresh Stems to import.","id":id,"path":p});
    if let Some(p) = cached(id) {
        return Ok(ready(p));
    }
    let song = fetch("audio-retrieve", json!({"id":id}))?;
    if song["status"] != "complete" {
        return Err("Not ready".into());
    }
    for fmt in ["wav", "mp3"] {
        let data = fetch("audio-download", json!({"id":id,"format":fmt}))?;
        if data["status"] == "requires_credit" {
            return Ok(json!({"ok":false,"message":"Unlock this song in Suno first. No credits used."}));
        }
        if data["status"] == "processing" {
            return Ok(json!({"ok":false,"message":"Audio is being prepared. Retry shortly."}));
        }
        if matches!(data["reason"].as_str(), Some("plan_required" | "format_unsupported")) {
            continue;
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
        return Ok(ready(publish(&dir, &format!("Suno - {title}.{fmt}"), &raw)?));
    }
    Err("No format".into())
}
pub fn dispatch(v: &V) -> R<V> {
    let root = home()?;
    match v["op"].as_str().unwrap_or_default() {
        "studio_files" | "studio_takes" => files(),
        "studio_lyria" => lyria(v),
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
            let data = fetch("account-usage", json!({}))?;
            let a = &data["suno_account"];
            let stems = data["features"].as_array().is_some_and(|items| items.iter().any(|i| i == "generate.stems"));
            Ok(
                json!({"ok":true,"message":format!("{} · {} credits · {} downloads",a["plan"]["name"].as_str().unwrap_or("Suno"),a["credits_remaining"],a["download_credits_remaining"]),"stems":stems,"credits":a["credits_remaining"],"downloads":a["download_credits_remaining"]}),
            )
        }
        "suno_costs" => Ok(json!({"ok":true,"costs":fetch("audio-costs",json!({}))?})),
        "suno_library" => {
            let q = clean(v["query"].as_str().unwrap_or(""));
            let mut result = if q.is_empty() {
                fetch("library-list", json!({"limit":50}))?
            } else {
                fetch("library-search", json!({"limit":24,"query":q}))?
            };
            let items = result["items"].as_array_mut().ok_or("No list")?;
            if q.is_empty() {
                items.sort_by_key(|i| i["metadata"]["model"].is_null())
            }
            let songs:Vec<_>=items.iter().take(24).filter_map(|i|{let id=uid(&i["id"]).ok()?;Some(json!({"id":id,"title":clean(i["title"].as_str().unwrap_or("Untitled")),"status":i["status"],"path":cached(&id)}))}).collect();
            Ok(json!({"ok":true,"message":format!("{} results",songs.len()),"songs":songs}))
        }
        "suno_import" => download(&uid(&v["audio_id"])?),
        "suno_analysis" => {
            let data = fetch("audio-analysis", json!({"id":uid(&v["audio_id"])?}))?;
            Ok(
                json!({"ok":true,"data":{"bpm":data["bpm"],"key":data["key"],"sections":data["sections"],"duration_s":data["duration_s"]}}),
            )
        }
        "studio_group" | "suno_stems" => {
            let group = uid(&v["group_id"])?;
            let data = fetch("audio-stems-retrieve", json!({"id":uid(&v["audio_id"])?,"group_id":group}))?;
            let mut rows = vec![];
            for item in data["stems"].as_array().into_iter().flatten().take(24) {
                let Ok(id) = uid(&item["audio_id"]) else { continue };
                if !matches!(item["status"].as_str(), None | Some("complete" | "ready")) {
                    continue;
                }
                let part = ["stem_type", "part", "type", "name"].iter().find_map(|k| item[*k].as_str()).unwrap_or(&id);
                let n = item["take"].to_string().trim_matches('"').to_owned();
                let folder = root.join("StemGroups");
                let name = format!("{id}.json");
                if !folder.join(&name).exists() {
                    publish(&folder, &name, &serde_json::to_vec(&json!({"group":group,"take":n,"part":part}))?)?;
                }
                rows.push(
                    json!({"title":format!("Take {n} / {part}"),"take":n,"id":id,"audio_id":id,"path":cached(&id)}),
                )
            }
            Ok(
                json!({"ok":!rows.is_empty(),"message":format!("{} ready. Retry if pending.",rows.len()),"songs":rows,"data":{"stems":rows,"status":data["status"]}}),
            )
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
    fn no_spend() {
        assert!(lyria(&json!({"confirmed":1})).is_err());
        assert!(music(&b"data: {}"[..]).is_err());
        assert!(uid(&json!("../file")).is_err());
    }
}
