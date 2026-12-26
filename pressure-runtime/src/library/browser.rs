// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later
//! Map browser scopes to the fixed set of read-only Suno routes.
use super::*;

fn route(v: &V) -> R<(&'static str, &'static str, V)> {
    let q = v["query"].as_str().unwrap_or("").trim();
    if q.len() > 4096 {
        return Err("Query too long".into());
    }
    let source = v["source"].as_str().unwrap_or("songs");
    let (tool, field) = match source {
        "songs" | "workspace" if !q.is_empty() => ("library-search", "items"),
        "songs" | "workspace" => ("library-list", "items"),
        "liked" => ("library-liked", "items"),
        "workspaces" => ("workspaces-list", "workspaces"),
        "playlists" => ("playlists-list", "playlists"),
        "albums" => ("albums-list", "albums"),
        "playlist" => ("playlists-list-clips", "items"),
        "album" => ("albums-list-clips", "items"),
        "models" => ("custom-models-list", "custom_models"),
        "voices" => ("voices-list", "voices"),
        _ => return Err("Invalid source".into()),
    };
    let mut args = json!({});
    if source != "workspaces" {
        let limit = v["limit"].as_u64().unwrap_or(24);
        if !(1..=50).contains(&limit) {
            return Err("Invalid limit".into());
        }
        args["limit"] = json!(limit);
    }
    if let Some(cursor) = v["cursor"].as_str().filter(|s| !s.is_empty()) {
        if cursor.len() > 8192 {
            return Err("Invalid cursor".into());
        }
        args["cursor"] = json!(cursor);
    }
    if !q.is_empty() && !matches!(source, "liked" | "album" | "playlist") {
        args["query"] = json!(q)
    }
    if matches!(source, "workspace" | "album" | "playlist") {
        args[if source == "workspace" { "workspace_id" } else { "id" }] = json!(uid(&v["folder_id"])?);
    }
    if matches!(source, "songs" | "workspace") {
        for key in ["liked", "downloaded", "origin", "visibility"] {
            if v[key].is_null() {
                continue;
            }
            let valid = match key {
                "origin" => matches!(v[key].as_str(), Some("upload" | "cover" | "extension" | "remaster")),
                "visibility" => matches!(v[key].as_str(), Some("public" | "private")),
                _ => v[key].is_boolean(),
            };
            if !valid {
                return Err("Invalid filter".into());
            }
            args[key] = v[key].clone();
        }
    }
    if matches!(source, "voices" | "models") && !v["collection"].is_null() {
        if !matches!(
            (source, v["collection"].as_str()),
            (_, Some("own")) | ("voices", Some("loved")) | ("models", Some("shared"))
        ) {
            return Err("Invalid collection".into());
        }
        args["collection"] = v["collection"].clone();
    }
    Ok((tool, field, args))
}

// Each verified pair gets an independent local marker, even for pending splits.
pub(super) fn remember(root: &Path, audio: &str, group: &str) -> R<()> {
    let dir = root.join("SunoSplits").join(Uuid::parse_str(audio)?.to_string());
    let name = Uuid::parse_str(group)?.to_string();
    if !dir.join(&name).exists() {
        publish(&dir, &name, b"")?;
    }
    Ok(())
}

fn known(root: &Path, id: &str) -> Vec<String> {
    let mut ids: Vec<_> = fs::read_dir(root.join("SunoSplits").join(id))
        .into_iter()
        .flatten()
        .flatten()
        .take(128)
        .filter_map(|entry| Uuid::parse_str(entry.file_name().to_str()?).ok().map(|u| u.to_string()))
        .collect();
    ids.sort();
    ids
}

// A provider page can arrive in any order. Never infer a take number from its position.
pub(super) fn take_label(title: &str, id: &str, duration: &V, estimated: bool) -> String {
    let suffix = id.get(id.len().saturating_sub(8)..).unwrap_or(id);
    let time = duration
        .as_f64()
        .filter(|s| *s > 0. && *s <= 86400.)
        .map(|s| {
            let n = s.round() as u32;
            let mark = if estimated { "≈" } else { "" };
            format!(" · {mark}{}:{:02}", n / 60, n % 60)
        })
        .unwrap_or_default();
    format!("{title}{time} · #{suffix}")
}

pub(super) fn list(root: &Path, v: &V, read: impl FnOnce(&str, V) -> R<V>) -> R<V> {
    let (tool, field, args) = route(v)?;
    let q =
        if args["query"].is_null() { v["query"].as_str().unwrap_or("").trim().to_lowercase() } else { String::new() };
    let data = read(tool, args)?;
    let rows = data[field].as_array().ok_or("Missing list")?;
    let mut songs = vec![];
    for row in rows.iter().take(512) {
        let Ok(id) = uid(&row["id"]) else { continue };
        let title = row["title"].as_str().or_else(|| row["name"].as_str()).unwrap_or("Untitled");
        let style = row["metadata"]["style"].as_str().unwrap_or("");
        if !q.is_empty() && !title.to_lowercase().contains(&q) && !style.to_lowercase().contains(&q) {
            continue;
        }
        let mut song = json!({"id":id,"title":clean(title),"status":row["status"],"can_use":row["can_use"].as_bool().unwrap_or(true),"group_ids":[],"path":null});
        if field == "items" {
            song["path"] = json!(cached(&id));
            song["group_ids"] = json!(known(root, &id));
            song["style"] = json!(clean(style));
            let duration = [&row["duration_seconds"], &row["duration"], &row["metadata"]["duration"]]
                .into_iter()
                .find(|d| d.is_number())
                .unwrap_or(&V::Null);
            song["display_name"] = json!(take_label(&clean(title), &id, duration, false));
        }
        songs.push(song);
    }
    Ok(json!({"ok":true,"message":format!("{} results",songs.len()),"songs":songs,"next_cursor":data["next_cursor"]}))
}

pub(super) fn group(root: &Path, source: &str, group: &str, data: &V) -> R<V> {
    if matches!(data["status"].as_str(), Some("complete" | "pending" | "partial")) {
        remember(root, source, group)?;
    }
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
            publish(
                &folder,
                &name,
                &serde_json::to_vec(&json!({"group":group,"source_id":source,"take":n,"part":part}))?,
            )?;
        }
        rows.push(
                    json!({"title":format!("Take {n} / {part}"),"take":n,"id":id,"audio_id":id,"source_id":source,"group_id":group,"part":part,"status":item["status"],"path":cached(&id)}),
                )
    }
    let missing = data["stems"].as_array().map_or(0, Vec::len).saturating_sub(rows.len());
    let status = match data["status"].as_str() {
        Some("partial") => "Partial split",
        Some("pending") => "Split pending",
        Some("error") => "Split failed",
        _ => "Split",
    };
    Ok(
        json!({"ok":!rows.is_empty(),"missing":missing,"status":data["status"],"message":format!("{status} - {} ready, {missing} unavailable. Retry if pending.",rows.len()),"songs":rows,"data":{"stems":rows,"status":data["status"]}}),
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn song_labels_keep_titles_and_follow_ids_across_pages() {
        let d = tempfile::tempdir().unwrap();
        let a = Uuid::from_u128(1).to_string();
        let b = Uuid::from_u128(2).to_string();
        let page = list(d.path(), &json!({}), |_, _| {
            Ok(json!({"items":[{"id":b,"title":"Twin"},{"id":a,"title":"Twin","metadata":{"duration":119.9}}]}))
        })
        .unwrap();
        assert_eq!(page["songs"][0]["display_name"], "Twin · #00000002");
        assert_eq!(page["songs"][1]["display_name"], "Twin · 2:00 · #00000001");
        assert_eq!(page["songs"][1]["title"], "Twin");
        assert_eq!(page["songs"][1]["id"], a);
    }

    #[test]
    fn partial_group_preserves_take_and_missing_count() {
        let root = tempfile::tempdir().unwrap();
        let source = Uuid::new_v4().to_string();
        let split = Uuid::new_v4().to_string();
        let id = Uuid::new_v4().to_string();
        let data = json!({"status":"partial","stems":[{"audio_id":id,"take":2,"stem_type":"bass","status":"complete"},{"status":"error"}]});
        let reply = group(root.path(), &source, &split, &data).unwrap();
        assert_eq!(reply["missing"], 1);
        assert_eq!(reply["songs"][0]["take"], "2");
        assert_eq!(reply["songs"][0]["source_id"], source);
        assert_eq!(known(root.path(), &source), vec![split]);
    }
    #[test]
    fn page_and_scope() {
        let d = tempfile::tempdir().unwrap();
        let id = Uuid::new_v4().to_string();
        let group = Uuid::new_v4().to_string();
        remember(d.path(), &id, &group).unwrap();
        let v = json!({"source":"workspace","folder_id":id,"query":"beat","cursor":"a/b","origin":"cover","liked":true,"visibility":"private","downloaded":false});
        let page=list(d.path(),&v,|tool,args|{
            assert_eq!(tool,"library-search");
            assert_eq!(args,json!({"workspace_id":id,"query":"beat","cursor":"a/b","origin":"cover","liked":true,"visibility":"private","downloaded":false,"limit":24}));
            Ok(json!({"items":[{"id":id,"title":"Same"},{"id":"../","title":"Same"}],"next_cursor":"next"}))
        }).unwrap();
        assert_eq!(page["next_cursor"], "next");
        assert_eq!(page["songs"].as_array().unwrap().len(), 1);
        assert_eq!(page["songs"][0]["group_ids"], json!([group]));
        for (source, field) in [
            ("playlists", "playlists"),
            ("albums", "albums"),
            ("workspaces", "workspaces"),
            ("voices", "voices"),
            ("models", "custom_models"),
        ] {
            let page = list(d.path(), &json!({"source":source,"query":"Same"}), |_, args| {
                assert_eq!(args["limit"].is_null(), source == "workspaces");
                Ok(json!({(field):[{"id":id,"name":"Same"}]}))
            })
            .unwrap();
            assert_eq!(page["songs"][0]["title"], "Same");
        }
        for source in ["liked", "playlist", "album"] {
            let page = list(d.path(), &json!({"source":source,"folder_id":id,"query":"missing"}), |_, args| {
                assert!(args.get("query").is_none());
                assert_eq!(args.get("id").is_some(), source != "liked");
                Ok(json!({"items":[{"id":id,"title":"Same"}],"next_cursor":"next"}))
            })
            .unwrap();
            assert_eq!(page["songs"], json!([]));
            assert_eq!(page["next_cursor"], "next");
        }
        assert!(route(&json!({"source":"album","folder_id":"../"})).is_err());
        assert!(route(&json!({"source":"audio-create"})).is_err());
    }
}
