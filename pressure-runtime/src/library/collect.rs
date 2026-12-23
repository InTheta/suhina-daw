// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later
//! User-picked audio only. The public source MCP tools never accept arbitrary paths.
use super::*;
use std::{collections::BTreeSet, path::Component};

const MANIFEST: &str = ".pressure-collection.json";
type Check<T> = Result<T, &'static str>;

fn safe_component(name: &str) -> bool {
    let device = name.split('.').next().unwrap_or_default().trim_end().to_ascii_uppercase();
    let units = if cfg!(windows) { name.encode_utf16().count() } else { name.len() };
    !name.is_empty()
        && units <= 255
        && name.trim() == name
        && !name.ends_with('.')
        && !name.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|'])
        && !name.contains(char::is_control)
        && !matches!(device.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
        && !["COM", "LPT"].iter().any(|p| {
            device
                .strip_prefix(*p)
                .is_some_and(|n| matches!(n, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"))
        })
}

fn extension(path: &Path) -> Check<&str> {
    path.extension()
        .and_then(|s| s.to_str())
        .filter(|s| s.eq_ignore_ascii_case("wav") || s.eq_ignore_ascii_case("mp3"))
        .ok_or("Choose WAV or MP3 files only.")
}

fn filename(path: &Path) -> Check<&str> {
    path.file_name()
        .and_then(|s| s.to_str())
        .filter(|s| safe_component(s))
        .ok_or("Choose files with valid local filenames.")
}

fn inputs(v: &V) -> Check<Vec<PathBuf>> {
    let paths =
        v["paths"].as_array().filter(|p| (1..=64).contains(&p.len())).ok_or("Choose between 1 and 64 audio files.")?;
    let mut names = BTreeSet::new();
    let mut files = BTreeSet::new();
    let mut result = Vec::new();
    for value in paths {
        let path = Path::new(value.as_str().ok_or("Invalid file path.")?);
        if !path.is_absolute() || path.components().any(|c| matches!(c, Component::ParentDir)) {
            return Err("Choose absolute local paths without parent steps.");
        }
        #[cfg(windows)]
        if !matches!(path.components().next(),Some(Component::Prefix(p)) if matches!(p.kind(),std::path::Prefix::Disk(_)|std::path::Prefix::VerbatimDisk(_)))
        {
            return Err("Choose files on a local drive.");
        }
        let name = filename(path)?;
        extension(path)?;
        let meta = fs::symlink_metadata(path).map_err(|_| "A selected file is missing or unreadable.")?;
        if !meta.is_file() || !(45..=400_000_000).contains(&meta.len()) {
            return Err("Choose regular audio files up to 400 MB each.");
        }
        let real = path.canonicalize().map_err(|_| "Cannot resolve a selected audio file.")?;
        if !names.insert(name.to_lowercase()) || !files.insert(real) {
            return Err("Duplicate filename. Choose each file once and use distinct filenames.");
        }
        result.push(path.to_owned());
    }
    Ok(result)
}

fn collection_name(v: &V, files: &[PathBuf]) -> Check<String> {
    let raw = match v.get("name") {
        None => "",
        Some(n) => n.as_str().ok_or("Enter a collection name or leave it empty.")?,
    };
    let first = files.first().ok_or("Choose an audio file.")?;
    let name = if raw.is_empty() {
        let parent = first.parent().and_then(Path::file_name);
        let label = if files.len() > 1 { parent.or_else(|| first.file_stem()) } else { first.file_stem() };
        label.and_then(|n| n.to_str()).unwrap_or_default().chars().take(80).collect()
    } else {
        raw.to_owned()
    };
    if !safe_component(&name) || name.chars().count() > 80 {
        return Err(
            "Choose a valid folder name of up to 80 characters without path separators or reserved characters.",
        );
    }
    Ok(name)
}

fn copy_audio(path: &Path, destination: &Path) -> Check<()> {
    let mut input = fs::File::open(path).map_err(|_| "Cannot open a selected file.")?;
    let before = input.metadata().map_err(|_| "Cannot inspect a selected file.")?;
    let mut target = fs::File::create_new(destination).map_err(|_| "Cannot create a unique local copy.")?;
    let bytes = io::copy(&mut Read::by_ref(&mut input).take(400_000_001), &mut target)
        .map_err(|_| "Audio copy failed. Check available space.")?;
    target.sync_all().map_err(|_| "Cannot finish the local copy.")?;
    drop(target);
    let after = input.metadata().map_err(|_| "Cannot verify a selected file.")?;
    if bytes != before.len()
        || bytes != after.len()
        || bytes > 400_000_000
        || before.modified().ok() != after.modified().ok()
    {
        return Err("A selected file changed during copying. Review it and try again.");
    }
    jobs::validate(destination, extension(path)?)
        .map_err(|_| "A file could not be decoded as mono or stereo WAV or MP3. No collection was added.")?;
    Ok(())
}

// Validate on reload as well. An edited manifest must never name files outside the collection.
pub(super) fn read(folder: &Path) -> Option<(String, bool, Vec<String>)> {
    let name = filename(folder).ok()?.to_owned();
    let manifest = folder.join(MANIFEST);
    if folder.is_symlink() || !fs::symlink_metadata(&manifest).is_ok_and(|m| m.is_file() && m.len() <= 65536) {
        return None;
    }
    let v: V = serde_json::from_reader(fs::File::open(manifest).ok()?.take(65536)).ok()?;
    let tracks = match v["kind"].as_str()? {
        "tracks" => true,
        "stems" => false,
        _ => return None,
    };
    let mut seen = BTreeSet::new();
    let mut files = vec![];
    for item in v["files"].as_array()?.iter() {
        let file = item.as_str()?;
        if files.len() >= 64
            || !safe_component(file)
            || extension(Path::new(file)).is_err()
            || !seen.insert(file.to_lowercase())
        {
            return None;
        }
        files.push(file.to_owned());
    }
    Some((name, tracks, files))
}

fn verify_destination(local: &Path, name: &str) -> Check<()> {
    let key = name.to_lowercase();
    for (index, item) in fs::read_dir(local).map_err(|_| "Cannot read the local library.")?.enumerate() {
        if index >= 4095 {
            return Err("Too many items in the local library.");
        }
        let item = item.map_err(|_| "Cannot check existing collection names.")?;
        if item.file_name().to_string_lossy().to_lowercase() == key {
            return Err("This collection already exists. Choose a different name.");
        }
    }
    Ok(())
}

fn collect(root: &Path, v: &V) -> Check<V> {
    let kind = v["kind"].as_str().filter(|s| matches!(*s, "stems" | "tracks")).ok_or("Choose stems or tracks.")?;
    let files = inputs(v)?;
    let name = collection_name(v, &files)?;
    let local = root.join("Local");
    if local.is_symlink() || root.is_symlink() {
        return Err("The local library must be a regular folder.");
    }
    fs::create_dir_all(&local).map_err(|_| "Cannot create the local audio library.")?;
    verify_destination(&local, &name)?;
    let temp = tempfile::tempdir_in(root).map_err(|_| "Cannot create a temporary collection.")?;
    let mut names = vec![];
    for path in &files {
        let filename = filename(path)?;
        copy_audio(path, &temp.path().join(filename))?;
        names.push(filename);
    }
    let manifest = json!({"kind":kind,"files":names});
    let mut out =
        fs::File::create_new(temp.path().join(MANIFEST)).map_err(|_| "Cannot create the collection index.")?;
    serde_json::to_writer(&mut out, &manifest).map_err(|_| "Cannot write the collection index.")?;
    out.sync_all().map_err(|_| "Cannot finish the collection index.")?;
    drop(out);
    // Serialize only publication. A second worker can validate concurrently but
    // cannot race the name and capacity checks or replace the first worker's data.
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .read(true)
        .open(root.join(".collect.lock"))
        .map_err(|_| "Cannot lock the local library.")?;
    lock.lock().map_err(|_| "Cannot lock the local library.")?;
    verify_destination(&local, &name)?;
    if inventory::count(root) + files.len() > 2048 {
        return Err("The local library can show up to 2048 files. No collection was added.");
    }
    let destination = local.join(&name);
    fs::rename(temp.path(), &destination)
        .map_err(|_| "Cannot publish the collection. Check the folder name and permissions.")?;
    let first = destination.join(names.first().ok_or("No files selected.")?);
    let mut response = inventory::list(root);
    let first = json!(first);
    let selection = response["files"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|row| row["path"] == first)
        .map(|row| row["take"].clone());
    response["select"] = selection.unwrap_or(V::Null);
    let unit = if files.len() == 1 { "file" } else { "files" };
    response["message"] = json!(format!("Copied {} {unit} into {name}. Originals unchanged.", files.len()));
    Ok(response)
}

pub(super) fn dispatch(root: &Path, v: &V) -> V {
    collect(root, v).unwrap_or_else(|message| json!({"ok":false,"message":message}))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sources(root: &Path) -> [PathBuf; 2] {
        let folder = root.join("Sources");
        fs::create_dir(&folder).unwrap();
        let wav = folder.join("Voice.WAV");
        let mp3 = folder.join("A-different-title-bass.mp3");
        let mut writer = hound::WavWriter::create(
            &wav,
            hound::WavSpec {
                channels: 1,
                sample_rate: 44100,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            },
        )
        .unwrap();
        for i in 0..4410 {
            writer.write_sample((i % 128) as i16).unwrap();
        }
        writer.finalize().unwrap();
        let mut frame = [0u8; 384];
        frame[..4].copy_from_slice(&[0xff, 0xfb, 0x94, 0]);
        fs::write(&mp3, frame.repeat(8)).unwrap();
        [wav, mp3]
    }

    #[test]
    fn stems_are_one_named_collection_and_originals_stay_unchanged() {
        let temp = tempfile::tempdir().unwrap();
        let files = sources(temp.path());
        let root = temp.path().join("Library");
        let original = files.each_ref().map(|p| fs::read(p).unwrap());
        let name = "s".repeat(80);
        let result = dispatch(&root, &json!({"kind":"stems","paths":files,"name":name}));
        assert_eq!(result["ok"], true, "{result}");
        assert_eq!(result["select"], format!("Local stems / {name}"));
        let rows = result["files"].as_array().unwrap();
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().all(|r| r["take"] == result["select"] && r["full_mix"] == false && r["source"] == "Local"));
        assert_eq!(rows[0]["codec"], "MP3");
        assert_eq!(rows[1]["codec"], "WAV");
        assert_eq!(inventory::list(&root)["files"], result["files"]);
        for (path, bytes) in files.iter().zip(original) {
            assert_eq!(fs::read(path).unwrap(), bytes);
            assert_eq!(fs::read(root.join("Local").join(&name).join(path.file_name().unwrap())).unwrap(), bytes);
        }
        let duplicate = dispatch(&root, &json!({"kind":"tracks","paths":files,"name":name.to_uppercase()}));
        assert_eq!(duplicate["ok"], false);
        assert_eq!(inventory::list(&root)["files"], result["files"]);
    }

    #[test]
    fn tracks_are_individual_mixes_and_select_the_first_input() {
        let temp = tempfile::tempdir().unwrap();
        let files = sources(temp.path());
        let root = temp.path().join("Library");
        let result = dispatch(&root, &json!({"kind":"tracks","paths":files,"name":""}));
        assert_eq!(result["ok"], true, "{result}");
        assert_eq!(result["select"], "Local tracks / Sources / Voice.WAV");
        let rows = result["files"].as_array().unwrap();
        assert_eq!(rows.len(), 2);
        assert_ne!(rows[0]["take"], rows[1]["take"]);
        assert!(rows.iter().all(|r| r["full_mix"] == true));
        let manifest = root.join("Local/Sources").join(MANIFEST);
        fs::write(manifest, json!({"kind":"tracks","files":["../../Voice.WAV"]}).to_string()).unwrap();
        assert_eq!(inventory::count(&root), 0);
    }

    #[test]
    fn invalid_names_files_duplicates_and_partial_batches_are_rejected() {
        let temp = tempfile::tempdir().unwrap();
        let files = sources(temp.path());
        let root = temp.path().join("Library");
        for name in ["..", "../other", "nul", "COM1.txt", "A/B", "a:stream", "bad.", " space", "bad?"] {
            assert_eq!(dispatch(&root, &json!({"kind":"stems","paths":files,"name":name}))["ok"], false);
        }
        let duplicate = temp.path().join("voice.wav");
        fs::copy(&files[0], &duplicate).unwrap();
        for paths in [
            json!([files[0], duplicate]),
            json!([files[0], files[0]]),
            json!(["relative.wav"]),
            json!([]),
            json!([files[0].join("../Voice.WAV")]),
            json!([files[1].with_extension("ogg")]),
        ] {
            assert_eq!(dispatch(&root, &json!({"kind":"tracks","paths":paths,"name":"Rejected"}))["ok"], false);
        }
        fs::write(&files[1], b"ID3".repeat(500)).unwrap();
        let result = dispatch(&root, &json!({"kind":"tracks","paths":files,"name":"Broken"}));
        assert_eq!(result["ok"], false);
        assert!(result["message"].is_string());
        assert_eq!(fs::read_dir(root.join("Local")).unwrap().count(), 0);
        assert_eq!(inventory::count(&root), 0);
        assert!(files.iter().all(|p| p.is_file()));
    }
}
