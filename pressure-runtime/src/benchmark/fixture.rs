// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later
//! Temporary, deterministic 12-track projects. Never save into the source folder.
use super::*;

fn tone(file: &Path, hz: u32, seconds: u32) -> R<()> {
    let bytes = seconds * 48_000 * 4;
    let mut wave = Vec::with_capacity(44 + bytes as usize);
    wave.extend(b"RIFF");
    wave.extend((36 + bytes).to_le_bytes());
    wave.extend(b"WAVEfmt ");
    wave.extend(16u32.to_le_bytes());
    wave.extend([1, 0, 2, 0]);
    wave.extend(48_000u32.to_le_bytes());
    wave.extend(192_000u32.to_le_bytes());
    wave.extend([4, 0, 16, 0]);
    wave.extend(b"data");
    wave.extend(bytes.to_le_bytes());
    // One second of quiet stereo triangle waves, repeated at an exact phase boundary.
    for i in 0..48_000 {
        let phase = i * hz % 48_000;
        let sample = (phase.abs_diff(24_000) as i32 - 12_000) / 48;
        wave.extend((sample as i16).to_le_bytes());
        wave.extend((sample as i16).to_le_bytes());
    }
    for _ in 1..seconds {
        wave.extend_from_within(44..44 + 192_000);
    }
    fs::write(file, wave)?;
    Ok(())
}

pub(super) fn synthetic(root: &Path, seconds: u32) -> R<V> {
    let mut channels = vec![json!({"id":1,"role":"master","name":"Main","devices":[],"volume":1.0,
        "mute":false,"solo":false,"pan":0.0,"sends":[],"output":null})];
    let (mut tracks, mut columns, mut contents, mut lanes) = (vec![], vec![], vec![], vec![]);
    let beats = seconds * 2;
    for i in 0..12 {
        let name = format!("Tone {i}");
        let file = format!("tone-{i}.wav");
        tone(&root.join(&file), 53 + 31 * i, seconds)?;
        tracks.push(json!({"id":10+i,"channel":30+i,"name":name,"audio":true,"notes":false,"parent":null}));
        channels.push(json!({"id":30+i,"role":"regular","name":name,"output":1,"volume":1.0,
            "mute":false,"solo":false,"pan":0.0,"sends":[],"devices":[]}));
        columns.push(json!({"track":10+i,"slots":[{"clip":null,"has_stop":true}]}));
        contents.push(json!({"id":50+i,"length":beats,"name":name,"lanes":[{"target":null,
            "audio":{"file":file,"sample_rate":48000,"duration_seconds":seconds,"channels":2,"stream":null}}]}));
        lanes.push(json!({"id":70+i,"track":10+i,"name":name,
            "clips":[{"id":90+i,"content":50+i,"start":0,"length":beats,"enabled":true}]}));
    }
    Ok(json!({"format":"suhina","version":29,"project":{"next_id":120,"tracks":tracks,"channels":channels,
        "launcher":{"columns":columns,"scenes":[{"id":110,"name":"","tempo_bpm":null}]},
        "contents":contents,"arrangement":{"lanes":lanes},"transport":{"tempo_bpm":120,
        "time_signature":[4,4],"loop":{"enabled":false,"start":0,"end":beats}}}}))
}

fn devices(project: &mut V) -> R<&mut Vec<V>> {
    let main = project.pointer_mut("/project/channels/0").ok_or("Missing Main")?;
    if main["role"] != "master" {
        return Err("Expected Main first".into());
    }
    main["devices"].as_array_mut().ok_or_else(|| "Missing Main chain".into())
}

fn source(root: &Path, name: &str) -> R<V> {
    Ok(serde_json::from_slice(&fs::read(root.join(name))?)?)
}

fn local(root: &Path, scenario: &str, staged: &Path) -> R<V> {
    let mut dry = source(root, "Premaster.suhina")?;
    if !devices(&mut dry)?.is_empty() {
        return Err("Premaster must have an empty Main chain".into());
    }
    let mut chain = vec![];
    if scenario != "dry" {
        let mut native = source(root, "Pressure.suhina")?;
        chain = std::mem::take(devices(&mut native)?);
        native["project"]["next_id"] = dry["project"]["next_id"].clone();
        if native != dry
            || chain.len() != 4
            || chain
                .iter()
                .zip(["eq", "utility", "multiband", "limiter"])
                .any(|(d, id)| d["kind"]["id"] != id || d["enabled"] != true)
        {
            return Err("Pressure chain or source mismatch".into());
        }
        if scenario != "limiter" {
            chain.pop();
        }
        if scenario == "ozone" {
            let mut hosted = source(root, "Ozone11.suhina")?;
            let mut plugins = std::mem::take(devices(&mut hosted)?);
            let last = plugins.pop().ok_or("Missing Maximizer")?;
            hosted["project"]["next_id"] = dry["project"]["next_id"].clone();
            if hosted != dry
                || plugins != chain
                || last["name"] != "Ozone 11 Maximizer"
                || last["enabled"] != true
                || last["kind"]["type"] != "vst3"
            {
                return Err("Hosted chain or source mismatch".into());
            }
            chain.push(last);
        }
    }
    let contents = dry["project"]["contents"].as_array_mut().ok_or("Missing contents")?;
    if contents.len() != 12 {
        return Err("Expected twelve stems".into());
    }
    for (index, item) in contents.iter_mut().enumerate() {
        let file = item.pointer_mut("/lanes/0/audio/file").ok_or("Missing audio")?;
        let path = root.join(file.as_str().ok_or("Invalid audio path")?);
        if !path.is_file() {
            return Err("Missing local stem".into());
        }
        // Suhina resolves project audio relative to the session. An absolute
        // Windows path can silently open as a missing clip in a relocated file.
        let ext = path
            .extension()
            .and_then(|v| v.to_str())
            .filter(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_alphanumeric()))
            .ok_or("Invalid stem extension")?;
        let name = format!("{scenario}-stem-{index}.{ext}");
        if fs::copy(&path, staged.join(&name))? == 0 {
            return Err("Empty local stem".into());
        }
        *file = json!(name);
    }
    let mut next = dry["project"]["next_id"].as_u64().ok_or("Missing next id")?;
    for device in &mut chain {
        device["id"] = json!(next);
        next = next.checked_add(1).ok_or("Invalid device id")?;
    }
    dry["project"]["next_id"] = json!(next);
    *devices(&mut dry)? = chain;
    Ok(dry)
}

pub(super) fn prepare(root: &Path, source: Option<&Path>, synthetic: &V, scenario: &str) -> R<PathBuf> {
    let project = if let Some(folder) = source {
        local(folder, scenario, root)?
    } else {
        let mut project = synthetic.clone();
        let count = match scenario {
            "dry" => 0,
            "prechain" => 3,
            "limiter" => 4,
            _ => return Err("Hosted scenario needs local projects".into()),
        };
        for (i, id) in ["eq", "utility", "multiband", "limiter"].into_iter().take(count).enumerate() {
            devices(&mut project)?.push(json!({"id":120+i,"kind":{"type":"builtin","id":id},
                "name":id,"enabled":true,"params":[],"state":null}));
        }
        project["project"]["next_id"] = json!(120 + count);
        project
    };
    let path = root.join(format!("{scenario}.suhina"));
    fs::write(&path, serde_json::to_vec(&project)?)?;
    Ok(path)
}
