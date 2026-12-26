// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Export only editor-generated review text. Keep local paths out of command responses.
use std::fs;
use std::io::{ErrorKind, Write};
use std::path::Path;

const FOLDER_ERROR: &str = "Cannot open Music/Pressure/Reviews safely.";
const WRITE_ERROR: &str = "Could not save the review.";

pub(super) fn save(id: &str, text: &str) -> Result<String, String> {
    let home = std::env::home_dir().ok_or(FOLDER_ERROR)?;
    save_in(&home, id, text)
}

fn save_in(home: &Path, id: &str, text: &str) -> Result<String, String> {
    if id.len() != 32 || !id.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()) {
        return Err("Invalid review ID.".into());
    }
    if !home.is_absolute() {
        return Err(FOLDER_ERROR.into());
    }
    let mut folder = home.to_owned();
    for part in ["Music", "Pressure", "Reviews"] {
        folder.push(part);
        if let Err(e) = fs::create_dir(&folder)
            && e.kind() != ErrorKind::AlreadyExists
        {
            return Err(FOLDER_ERROR.into());
        }
        // Check each parent before creating anything beneath it, including Windows junctions.
        let meta = fs::symlink_metadata(&folder).map_err(|_| FOLDER_ERROR)?;
        if !meta.is_dir() {
            return Err(FOLDER_ERROR.into());
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
            if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                return Err(FOLDER_ERROR.into());
            }
        }
    }
    let name = format!("review-{id}.txt");
    let path = folder.join(&name);
    let mut file = fs::File::create_new(&path).map_err(|e| match e.kind() {
        ErrorKind::AlreadyExists => "This review has already been exported.",
        _ => WRITE_ERROR,
    })?;
    if file.write_all(text.as_bytes()).and_then(|_| file.sync_all()).is_err() {
        drop(file);
        let _ = fs::remove_file(path);
        return Err(WRITE_ERROR.into());
    }
    Ok(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "0123456789abcdef0123456789abcdef";

    fn with_home(test: impl FnOnce(&Path)) {
        let home = std::env::temp_dir().join(format!("pressure-export-{}", super::super::token().unwrap()));
        fs::create_dir(&home).unwrap();
        test(&home);
        fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn exports_utf8_once_without_returning_local_paths() {
        with_home(|home| {
            let text = "A · Current\nB · Proposed";
            let name = save_in(home, ID, text).unwrap();
            assert_eq!(name, format!("review-{ID}.txt"));
            assert!(save_in(home, ID, "replacement").is_err());
            assert_eq!(fs::read_to_string(home.join("Music/Pressure/Reviews").join(name)).unwrap(), text);
        });
    }

    #[test]
    fn invalid_ids_and_blocked_directories_fail_without_exposing_paths() {
        with_home(|home| {
            for bad in ["../report", "0123456789abcdef0123456789abcde/", &ID.to_uppercase(), ""] {
                assert!(save_in(home, bad, "text").is_err());
            }
            assert!(!home.join("Music").exists());
            fs::write(home.join("Music"), "original").unwrap();
            assert_eq!(save_in(home, ID, "text").unwrap_err(), FOLDER_ERROR);
            assert_eq!(fs::read_to_string(home.join("Music")).unwrap(), "original");
        });
    }

    #[cfg(unix)]
    #[test]
    fn rejects_linked_parent_before_creating_subfolders() {
        with_home(|home| {
            std::os::unix::fs::symlink(home, home.join("Music")).unwrap();
            assert_eq!(save_in(home, ID, "text").unwrap_err(), FOLDER_ERROR);
            assert!(!home.join("Pressure").exists());
        });
    }
}
