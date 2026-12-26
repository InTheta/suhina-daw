// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later
//! Validate the same bounded snapshot that is approved and sent. Never journal a storage URL.
use super::*;
use sha2::{Digest, Sha256};

fn snapshot(v: &V, overview: Option<&mut Vec<f32>>) -> R<(Vec<u8>, String, f64)> {
    let path = Path::new(v["upload_path"].as_str().ok_or("Missing file")?);
    if !path.is_absolute() {
        return Err("Invalid file".into());
    }
    #[cfg(windows)]
    if !matches!(path.components().next(), Some(std::path::Component::Prefix(p)) if matches!(p.kind(), std::path::Prefix::Disk(_)))
        || path.to_string_lossy().matches(':').count() != 1
    {
        return Err("Choose a local file".into());
    }
    if path.is_symlink() || !path.is_file() {
        return Err("Invalid file".into());
    }
    let ext = path.extension().and_then(|s| s.to_str()).unwrap_or_default().to_ascii_lowercase();
    if !matches!(ext.as_str(), "wav" | "mp3") {
        return Err("Unsupported format".into());
    }
    let mut file = fs::File::open(path)?;
    let len = usize::try_from(file.metadata()?.len())?;
    if !(45..=400_000_000).contains(&len) {
        return Err("Invalid file size".into());
    }
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(len)?;
    bytes.resize(len, 0);
    file.read_exact(&mut bytes)?;
    if file.read(&mut [0])? != 0 {
        return Err("Audio changed".into());
    }
    let hash = format!("{:x}", Sha256::digest(&bytes));
    let mut tmp = tempfile::NamedTempFile::new()?;
    tmp.write_all(&bytes)?;
    let seconds = validation::decode(tmp.path(), &ext, overview)?;
    Ok((bytes, hash, seconds))
}

pub(in crate::library) fn review_upload(v: &V) -> V {
    let mut peaks = Vec::new();
    match snapshot(v, Some(&mut peaks)) {
        Ok((bytes, hash, seconds)) => json!({"ok":true,"upload_sha256":hash,"upload_bytes":bytes.len(),
            "waveform":peaks,"duration_seconds":seconds,"message":"Audio verified locally. Review before uploading."}),
        Err(_) => json!({"ok":false,"message":"Select a readable local WAV or MP3 up to 400 MB."}),
    }
}

pub(super) fn put(url: &str, bytes: &[u8]) -> R<()> {
    // Fresh agent, platform TLS, no redirects or credentials. Do not propagate HTTP diagnostics.
    let response = http().put(url).send(bytes).map_err(|_| "Upload transfer interrupted")?;
    if !response.status().is_success() {
        return Err("Upload transfer failed".into());
    }
    Ok(())
}

pub(super) fn send(
    v: &V,
    args: V,
    mut call: impl FnMut(&str, V) -> R<V>,
    transfer: impl FnOnce(&str, &[u8]) -> R<()>,
) -> R<ResultData> {
    let Ok((bytes, hash, _)) = snapshot(v, None) else {
        return Ok(ResultData::Failed("Audio unavailable or invalid. Choose the file again."));
    };
    if v["upload_sha256"] != hash {
        return Ok(ResultData::Failed("Audio changed since review. Nothing uploaded."));
    }
    let session = call("audio-upload-create", args)?;
    let id = uid(&session["id"])?;
    let url = session["upload_url"].as_str().ok_or("Missing upload URL")?;
    let uri = url.parse::<ureq::http::Uri>().map_err(|_| "Invalid upload URL")?;
    if uri.scheme_str() != Some("https")
        || uri.authority().is_none_or(|a| a.as_str().contains('@'))
        || uri.host().is_none_or(|h| !h.contains('.') || h.parse::<std::net::IpAddr>().is_ok())
    {
        return Err("Invalid upload destination".into());
    }
    transfer(url, &bytes)?;
    let result = call("audio-upload-complete", json!({"id":id}))?;
    if uid(result.get("audio_id").unwrap_or(&result["id"]))? != id {
        return Err("Unexpected uploaded clip".into());
    }
    Ok(ResultData::Submitted(vec![id]))
}
