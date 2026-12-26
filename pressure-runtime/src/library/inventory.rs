// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later
//! Local inventory. Group identifiers outrank guesses based on a filename.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

struct Entry {
    path: Option<PathBuf>,
    name: String,
    source: &'static str,
    label: String,
    part: String,
    full: bool,
    id: String,
}

fn paths(folder: &Path, limit: usize) -> impl Iterator<Item = PathBuf> {
    fs::read_dir(folder).into_iter().flatten().flatten().take(limit).map(|e| e.path()).filter(|p| !p.is_symlink())
}

fn audio_file(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("wav") || e.eq_ignore_ascii_case("mp3"))
        && path.is_file()
}

fn groups(root: &Path) -> BTreeMap<String, (String, String)> {
    let mut groups = BTreeMap::new();
    for path in paths(&root.join("StemGroups"), 4096) {
        if path.extension().and_then(|s| s.to_str()) != Some("json") {
            continue;
        }
        let Some(id) = path.file_stem().and_then(|s| s.to_str()).and_then(|s| Uuid::parse_str(s).ok()) else {
            continue;
        };
        if !path.is_file() {
            continue;
        }
        let Ok(file) = fs::File::open(path) else { continue };
        let Ok(v) = serde_json::from_reader::<_, V>(file.take(1024)) else { continue };
        let Ok(group) = uid(&v["group"]) else { continue };
        let number = v["take"].as_str().unwrap_or("?");
        let part = v["part"].as_str().unwrap_or("Unknown");
        let label = if matches!(number, "" | "?" | "null") {
            format!("Split {group} / Unknown take {id}")
        } else {
            format!("Split {group} / Take {number}")
        };
        groups.insert(id.to_string(), (label, part.to_owned()));
    }
    groups
}

fn entry(path: PathBuf, source: &'static str, id: String, group: Option<&(String, String)>) -> Entry {
    let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let title = path.file_stem().and_then(|s| s.to_str()).unwrap_or("").trim_start_matches("Suno - ");
    let stem = take(title);
    let (label, part, full) = if let Some((label, part)) = group {
        (label.clone(), part.clone(), false)
    } else if source == "Lyria" || stem == "Full mixes" || stem.is_empty() {
        (format!("Full mix / {title}"), String::new(), true)
    } else {
        let label = if source == "Local" { format!("Local / {stem}") } else { stem.to_owned() };
        (label, title.rsplit_once('-').map_or("", |(_, p)| p).to_owned(), false)
    };
    Entry { path: Some(path), name, source, label, part, full, id }
}

fn entries(root: &Path) -> Vec<Entry> {
    let mut entries = vec![];
    let mut known = groups(root);
    let suno = root.join("Suno");
    let parent = suno.canonicalize().ok();
    for dir in paths(&suno, 4096) {
        let Some(id) = dir.file_name().and_then(|s| s.to_str()).and_then(|s| Uuid::parse_str(s).ok()) else { continue };
        let id = id.to_string();
        if !dir.is_dir() || !dir.canonicalize().is_ok_and(|path| path.parent() == parent.as_deref()) {
            continue;
        }
        let mut found = false;
        for path in paths(&dir, 32).filter(|p| audio_file(p)) {
            entries.push(entry(path, "Suno", id.clone(), known.get(&id)));
            found = true;
        }
        if found {
            known.remove(&id);
        }
    }
    for (id, (label, part)) in known {
        entries.push(Entry { path: None, name: part.clone(), source: "Suno", label, part, full: false, id });
    }
    for source in ["Lyria", "Local"] {
        for path in paths(&root.join(source), 2048).filter(|p| audio_file(p)) {
            let id = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
            entries.push(entry(path, source, id, None));
        }
    }
    let local = root.join("Local");
    if !local.is_symlink() {
        for folder in paths(&local, 4096).filter(|p| p.is_dir()) {
            let Some((collection, tracks, names)) = collect::read(&folder) else { continue };
            for name in names {
                let label = if tracks {
                    format!("Local tracks / {collection} / {name}")
                } else {
                    format!("Local stems / {collection}")
                };
                entries.push(Entry {
                    path: Some(folder.join(&name)),
                    source: "Local",
                    full: tracks,
                    part: name.clone(),
                    id: collection.clone(),
                    label,
                    name,
                });
            }
        }
    }
    entries
}

pub(super) fn count(root: &Path) -> usize {
    entries(root).len()
}

pub(super) fn list(root: &Path) -> V {
    let mut entries = entries(root);
    entries.sort_by(|a, b| (&a.name, &a.id).cmp(&(&b.name, &b.id)));
    // A duplicate part makes the entire inferred take ambiguous. Never assign
    // the other parts to one duplicate by directory order.
    let mut seen = BTreeSet::new();
    let mut ambiguous = BTreeSet::new();
    for item in &entries {
        let label = item.label.to_lowercase();
        let part = item.part.to_lowercase().replace('_', " ");
        if !seen.insert((label.clone(), part)) {
            ambiguous.insert(label);
        }
    }
    let total = entries.len();
    let mut rows = vec![];
    for item in entries.into_iter().take(2048) {
        let duplicate = ambiguous.contains(&item.label.to_lowercase());
        let label =
            if duplicate { format!("{} / {} / {}", item.label, item.id, item.name) } else { item.label.clone() };
        let mut row = json!({"take":label,"path":item.path,"name":item.name,"source":item.source,"full_mix":item.full});
        audio::describe(&mut row, item.path.as_deref());
        // Keep the full take key for selection, even if two compact labels collide.
        if duplicate && item.full && item.source == "Suno" {
            let title = item.label.strip_prefix("Full mix / ").unwrap_or(&item.label);
            let label =
                browser::take_label(title, &item.id, &row["duration_seconds"], row["duration_estimated"] == true);
            row["display_name"] = json!(label);
        }
        rows.push(row);
    }
    let mut labels = BTreeSet::new();
    let mut collisions = BTreeSet::new();
    for label in rows.iter().filter_map(|r| r["display_name"].as_str()) {
        if !labels.insert(label.to_owned()) {
            collisions.insert(label.to_owned());
        }
    }
    for row in &mut rows {
        if row["display_name"].as_str().is_some_and(|label| collisions.contains(label)) {
            row["display_name"] = row["take"].clone();
        }
    }
    json!({"ok":true,"message":format!("{} of {total} local entries",rows.len()),"files":rows})
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wav(root: &Path, number: u128, title: &str, rate: u32) -> PathBuf {
        let dir = root.join("Suno").join(Uuid::from_u128(number).to_string());
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join(format!("Suno - {title}.wav"));
        let spec = hound::WavSpec {
            channels: 2,
            sample_rate: rate,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut writer = hound::WavWriter::create(&path, spec).unwrap();
        for _ in 0..rate / 50 {
            writer.write_sample(0i16).unwrap();
        }
        writer.finalize().unwrap();
        path
    }

    #[test]
    fn mixed_rates_stay_in_one_take_but_mixes_and_duplicate_parts_stay_apart() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let bass = wav(root, 1, "Bring It A1-bass", 44100);
        wav(root, 2, "Bring It A1-drums", 48000);
        wav(root, 3, "Bring It A1", 48000);
        let data = list(root);
        let rows = data["files"].as_array().unwrap();
        assert_eq!(rows.len(), 3);
        let stems: Vec<_> = rows.iter().filter(|r| r["take"] == "Bring It A1").collect();
        assert_eq!(stems.len(), 2);
        assert_eq!(stems[0]["sample_rate"], 44100);
        assert_eq!(stems[1]["sample_rate"], 48000);
        assert_eq!(stems[0]["duration_seconds"], 0.01);
        assert_eq!(stems[0]["codec"], "WAV");
        assert_eq!(stems[0]["source"], "Suno");
        assert_eq!(stems[0]["bytes"], fs::metadata(bass).unwrap().len());
        assert!(stems[0]["modified_secs"].is_u64() && stems[0]["modified_nanos"].is_u64());
        assert!(stems[0]["error"].is_null());
        assert_eq!(rows.iter().filter(|r| r["full_mix"] == true).count(), 1);
        wav(root, 4, "Bring It A1-drums", 48000);
        wav(root, 5, "Bring It A1", 48000);
        let data = list(root);
        let labels: BTreeSet<_> =
            data["files"].as_array().unwrap().iter().map(|r| r["take"].as_str().unwrap()).collect();
        assert_eq!(labels.len(), 5);
    }

    #[test]
    fn duplicate_mixes_have_short_labels_and_fall_back_on_suffix_collision() {
        let dir = tempfile::tempdir().unwrap();
        wav(dir.path(), 1, "Twin", 48000);
        wav(dir.path(), 2, "Twin", 48000);
        let data = list(dir.path());
        assert_eq!(data["files"][0]["display_name"], "Twin · 0:00 · #00000001");
        wav(dir.path(), (1 << 32) + 1, "Twin", 48000);
        let data = list(dir.path());
        let rows = data["files"].as_array().unwrap();
        assert_eq!(rows[0]["display_name"], rows[0]["take"]);
        assert_ne!(rows[0]["display_name"], rows[2]["display_name"]);
    }

    #[test]
    fn missing_group_and_broken_audio_are_not_silently_dropped() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let path = wav(root, 1, "Song", 48000);
        fs::write(path, b"RIFF").unwrap();
        let meta = root.join("StemGroups");
        fs::create_dir(&meta).unwrap();
        fs::write(
            meta.join(format!("{}.json", Uuid::from_u128(2))),
            json!({"take":"1","group":Uuid::from_u128(3).to_string(),"part":"Drums"}).to_string(),
        )
        .unwrap();
        let data = list(root);
        let rows = data["files"].as_array().unwrap();
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().all(|r| r["error"].is_string()));
        assert!(rows.iter().any(|r| r["missing"] == true && r["path"].is_null()));
        assert!(rows.iter().any(|r| r["missing"] == false && r["bytes"] == 4));
    }
}
