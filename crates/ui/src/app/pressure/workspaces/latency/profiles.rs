// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Local output presets. A name is never a path; a preset never grants permission.
use super::*;
use std::{
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
};

const MAX_BYTES: u64 = 128 * 1024;
const MAX_PROFILES: usize = 32;

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Saved {
    pub name: String,
    pub host: String,
    pub device: String,
    pub format: Profile,
}

pub(super) fn name(value: &Value) -> Result<&str, String> {
    value
        .as_str()
        .filter(|s| {
            !s.is_empty()
                && s.len() <= 48
                && s.trim() == *s
                && s.bytes().all(|c| c.is_ascii_alphanumeric() || b" -_".contains(&c))
        })
        .ok_or_else(|| "Use 1–48 letters (A–Z), digits, spaces, hyphens or underscores for the profile name".into())
}

pub(super) fn label(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 1024
        && s.chars().count() <= 256
        && s.trim() == s
        && !s.chars().any(|c| c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
}

impl Saved {
    pub fn value(&self) -> Value {
        json!({"name": self.name, "host":self.host,"device":self.device,
            "sampleRate": self.format.rate,"bufferFrames": self.format.frames})
    }
}

fn can_add(rows: &[Saved], n: &str) -> Result<(), String> {
    if rows.len() >= MAX_PROFILES {
        return Err("Up to 32 profiles can be saved".into());
    }
    if rows.iter().any(|r| r.name.eq_ignore_ascii_case(n)) {
        return Err("That audio profile name is already taken".into());
    }
    Ok(())
}

fn decode(bytes: &[u8]) -> Result<Vec<Saved>, String> {
    let bad = "Invalid audio profile file";
    if bytes.len() as u64 > MAX_BYTES {
        return Err(bad.into());
    }
    let root: Value = serde_json::from_slice(bytes).map_err(|_| bad)?;
    if root["version"] != 1 || root.as_object().is_none_or(|o| o.len() != 2) {
        return Err(bad.into());
    }
    let mut rows = Vec::new();
    for row in root["profiles"].as_array().ok_or(bad)? {
        if row.as_object().is_none_or(|o| o.len() != 5) {
            return Err(bad.into());
        }
        let n = name(&row["name"])?;
        can_add(&rows, n)?;
        let field = |k: &str| row[k].as_str().filter(|s| label(s)).map(String::from).ok_or(bad);
        rows.push(Saved {
            name: n.into(),
            host: field("host")?,
            device: field("device")?,
            format: Profile::parse(row)?,
        });
    }
    Ok(rows)
}

fn read(path: &Path) -> Result<Vec<Saved>, String> {
    let unavailable = "Could not read audio profiles";
    let file = match File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(_) => return Err(unavailable.into()),
    };
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1).read_to_end(&mut bytes).map_err(|_| unavailable)?;
    decode(&bytes)
}

impl App {
    fn profile_path(&mut self) -> Result<PathBuf, String> {
        let dir = self.projects.file_library_mut().settings().map(Path::to_owned);
        Ok(dir.ok_or("Audio profile storage unavailable")?.join("studio-audio-profiles.json"))
    }

    pub(super) fn profiles(&mut self) -> Result<Vec<Saved>, String> {
        read(&self.profile_path()?)
    }

    pub(super) fn check_save(&mut self, n: &str) -> Result<(), String> {
        can_add(&self.profiles()?, n)
    }

    pub(super) fn save_profile(&mut self, row: &Saved) -> Result<(), String> {
        let path = self.profile_path()?;
        let directory = path.parent().ok_or("Missing settings folder")?;
        let failed = "Could not save audio profile";
        fs::create_dir_all(directory).map_err(|_| failed)?;
        // Serialize concurrent editors, then re-read before adding. Never replace a corrupt catalog.
        let lock = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(path.with_extension("lock"))
            .map_err(|_| failed)?;
        lock.try_lock().map_err(|_| "Another editor is saving profiles")?;
        let mut rows = read(&path)?;
        can_add(&rows, &row.name)?;
        rows.push(row.clone());
        let bytes =
            serde_json::to_vec(&json!({"version":1,"profiles":rows.iter().map(Saved::value).collect::<Vec<_>>()}))
                .map_err(|_| failed)?;
        decode(&bytes)?;
        let mut random = [0; 16];
        getrandom::fill(&mut random).map_err(|_| failed)?;
        let temp = path.with_extension(format!("{:032x}.tmp", u128::from_le_bytes(random)));
        let mut file = File::create_new(&temp).map_err(|_| failed)?;
        let result = file.write_all(&bytes).and_then(|_| file.sync_all());
        drop(file);
        if result.and_then(|_| fs::rename(&temp, &path)).is_err() {
            let _ = fs::remove_file(temp);
            return Err(failed.into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reject_corrupt_ambiguous_and_oversized_catalogs() {
        let row = json!({"name":"Mix","host":"WASAPI","device":"Speakers","sampleRate":48000,"bufferFrames":480});
        let mut duplicate = row.clone();
        duplicate["name"] = json!("mix");
        for root in [
            json!({"version":2,"profiles":[]}),
            json!({"version":1,"profiles":[row,duplicate]}),
            json!({"version":1,"profiles":[{}]}),
            json!({"version":1,"profiles":"bad"}),
        ] {
            assert!(decode(root.to_string().as_bytes()).is_err());
        }
        assert!(decode(&vec![b' '; MAX_BYTES as usize + 1]).is_err());
        for bad in [json!(""), json!(" x"), json!("x/../y"), json!("x\ny"), json!("z".repeat(49)), json!(false)] {
            assert!(name(&bad).is_err());
        }
    }
}
