// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later
//! A permanent ID claim prevents repeat submissions, even after a process crash.
//! The short journal lock serializes cancellation against final publication.
use super::*;
use validation::Staged;
mod refresh;
mod upload;
mod validation;
pub(super) use upload::review_upload;
pub(super) use validation::validate;

pub(super) enum ResultData {
    Cached(PathBuf),
    Audio(PathBuf, Vec<u8>),
    Submitted(Vec<String>),
    Split(String),
    Video(String),
    Failed(&'static str),
}

pub(super) fn request(v: &V) -> R<bool> {
    if v["confirmed"] != true {
        return Err("Confirmation required".into());
    }
    if v["provider"] == "suno"
        && v.get("audio_id").is_some()
        && v.get("suno").is_none()
        && v.get("prompt").is_none()
        && v.get("operation").is_none()
    {
        uid(&v["audio_id"])?;
        if !v["format"].is_null() && !matches!(v["format"].as_str(), Some("wav" | "mp3")) {
            return Err("Invalid audio format".into());
        }
        return Ok(false);
    }
    if !v["format"].is_null() {
        return Err("Format applies only to downloads.".into());
    }
    if v["provider"] == "lyria"
        && v.get("audio_id").is_none()
        && v.get("suno").is_none()
        && v.get("operation").is_none_or(|op| op == "create")
    {
        prompt(v)?;
    } else {
        create::payload(v, "validation")?;
        if v["operation"] == "upload"
            && (!v["upload_path"].is_string()
                || !v["upload_sha256"]
                    .as_str()
                    .is_some_and(|s| s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit())))
        {
            return Err("Review the selected file first.".into());
        }
    }
    if v["operation"] == "video" && !v["video_credits"].as_f64().is_some_and(|n| n >= 0.0) {
        return Err("Review video pricing first.".into());
    }
    if v["operation"] == "upload" && v["accept_cost"] == true {
        return Err("Uploads require file approval only.".into());
    }
    Ok(v["operation"] != "upload")
}

pub(super) fn quote(v: &V, call: impl FnOnce(&str, V) -> R<V>) -> R<V> {
    if v["operation"] != "video" {
        return Err("Video quote required".into());
    }
    let (tool, mut args) = create::payload(v, &Uuid::new_v4().to_string())?;
    args["dry_run"] = json!(true);
    let data = call(tool, args)?;
    if data["dry_run"] != true || !data["credits"].as_f64().is_some_and(|n| n >= 0.0) {
        return Err("Missing video price".into());
    }
    let item = &data["items"][0];
    Ok(json!({"ok":true,"credits":data["credits"],"model_label":item["model_label"].as_str().map(clean),
        "duration_s":item["duration_s"].as_f64()}))
}

fn video(v: &V, args: V, mut call: impl FnMut(&str, V) -> R<V>) -> R<ResultData> {
    let Ok(price) = quote(v, &mut call) else {
        return Ok(ResultData::Failed("Could not verify the video price. No video started."));
    };
    if price["credits"].as_f64() != v["video_credits"].as_f64() {
        return Ok(ResultData::Failed("Video price changed. Review the new quote before creating."));
    }
    let data = call("video-create", args)?;
    Ok(ResultData::Video(create::provider_id(&data["id"]).ok_or("Missing video ID")?.into()))
}

fn created(data: &V) -> R<ResultData> {
    let mut ids = vec![];
    for key in ["audio_ids", "clip_ids", "clips", "songs", "items"] {
        for item in data[key].as_array().into_iter().flatten().take(24) {
            if let Ok(id) = uid(item.get("audio_id").or_else(|| item.get("id")).unwrap_or(item))
                && !ids.contains(&id)
            {
                ids.push(id);
            }
        }
    }
    if ids.is_empty() {
        ids.push(uid(data.get("audio_id").unwrap_or(&data["id"]))?);
    }
    Ok(ResultData::Submitted(ids))
}

fn provide(root: &Path, id: &str, v: &V) -> R<ResultData> {
    if v["provider"] == "suno" {
        if v.get("audio_id").is_some() && v.get("suno").is_none() {
            return download(&uid(&v["audio_id"])?, v["format"].as_str());
        }
        let (tool, args) = create::payload(v, id)?;
        if tool == "audio-upload-create" {
            return upload::send(v, args, fetch, upload::put);
        }
        if tool == "video-create" {
            return video(v, args, fetch);
        }
        let data = fetch(tool, args)?;
        if tool == "audio-stems-create" {
            return Ok(ResultData::Split(uid(data.get("group_id").unwrap_or(&data["id"]))?));
        }
        return created(&data);
    }
    if key().is_err() {
        return Ok(ResultData::Failed("Set the OpenRouter key before generating."));
    }
    let body = router(json!({"model":"google/lyria-4","messages":[{"role":"user","content":prompt(v)?}],
        "modalities":["text","audio"],"audio":{"format":"mp3"},"stream":true}))?;
    let bytes = music(body.into_reader())?;
    Ok(ResultData::Audio(root.join("Lyria").join(format!("Lyria - {id}.mp3")), bytes))
}

fn set(job: &mut V, state: &str, message: &str) {
    job["state"] = json!(state);
    job["message"] = json!(message);
}

struct Journal {
    dir: PathBuf,
    id: String,
}

impl Journal {
    fn file(&self, ext: &str) -> PathBuf {
        self.dir.join(format!("{}.{ext}", self.id))
    }
    fn guard(&self) -> R<fs::File> {
        let guard =
            fs::OpenOptions::new().create(true).truncate(false).read(true).write(true).open(self.file("lock"))?;
        guard.lock()?;
        Ok(guard)
    }
    fn store(&self, job: &V) -> R<()> {
        let mut tmp = tempfile::NamedTempFile::new_in(&self.dir)?;
        serde_json::to_writer(&mut tmp, job)?;
        tmp.as_file().sync_all()?;
        tmp.persist(self.file("json"))?;
        Ok(())
    }
    fn read(&self) -> R<V> {
        let job: V = serde_json::from_reader(fs::File::open(self.file("json"))?.take(64 * 1024))?;
        if job["id"] != self.id || job["ok"] != true {
            return Err("Invalid journal".into());
        }
        Ok(job)
    }
    fn status(&self, cancel: bool) -> R<V> {
        let _guard = self.guard()?;
        if !self.file("json").try_exists()? {
            let claimed = self.file("claim").try_exists()?;
            if !claimed && !cancel {
                return Err("No submission receipt".into());
            }
            // Cancel can arrive before the submitting process starts. Store a
            // permanent tombstone while holding the same lock that claims IDs.
            let mut receipt = json!({"ok":true,"id":self.id,"provider":null,"paid":null,
                "created":std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_millis()});
            if claimed {
                set(&mut receipt, "unknown", "Previous claim has no receipt. Check provider history.");
            } else {
                set(&mut receipt, "cancelled", "Cancelled before submission.");
            }
            self.store(&receipt)?;
            return Ok(receipt);
        }
        let mut job = self.read()?;
        if job["state"] == "running" {
            let owner = fs::File::open(self.file("claim"))?;
            match owner.try_lock() {
                Ok(()) => set(&mut job, "unknown", "Worker interrupted. Check provider history. No automatic retry."),
                Err(fs::TryLockError::WouldBlock) if cancel => {
                    set(&mut job, "cancelled", "Local publication cancelled. Provider charges may still apply.")
                }
                Err(fs::TryLockError::WouldBlock) => return Ok(job),
                Err(fs::TryLockError::Error(e)) => return Err(e.into()),
            }
            self.store(&job)?;
        }
        Ok(job)
    }
    fn submit(&self, v: &V, send: impl FnOnce() -> R<ResultData>) -> R<V> {
        let paid = request(v)?;
        let guard = self.guard()?;
        if self.file("claim").try_exists()? || self.file("json").try_exists()? {
            drop(guard);
            return self.status(false);
        }
        let owner = fs::File::create_new(self.file("claim"))?;
        owner.lock()?;
        let mut job = json!({"ok":true,"id":self.id,"provider":v["provider"],"paid":paid,"state":"running",
            "message":"Request in progress.","created":std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_millis()});
        job["model"] = json!(match (v["provider"].as_str(), paid) {
            (Some("lyria"), _) => "google/lyria-4",
            (_, true) => v["suno"]["model"].as_str().unwrap_or("Suno default"),
            _ => "Suno unlocked audio",
        });
        for key in ["audio_id", "operation", "format", "video_credits"] {
            if !v[key].is_null() {
                job[key] = v[key].clone();
            }
        }
        self.store(&job)?;
        drop(guard);
        let outcome = send();
        let staged = match outcome {
            Ok(ResultData::Audio(path, bytes)) => Some(Staged::new(path, Some(bytes))),
            Ok(ResultData::Cached(path)) => Some(Staged::new(path, None)),
            Ok(ResultData::Submitted(ids)) => {
                set(&mut job, "submitted", "Suno accepted the request. Prepare an unlocked result separately.");
                job["audio_ids"] = json!(ids);
                None
            }
            Ok(ResultData::Video(id)) => {
                set(&mut job, "submitted", "Video submitted. Check its progress before opening.");
                job["video_id"] = json!(id);
                None
            }
            Ok(ResultData::Split(group)) => {
                set(&mut job, "submitted", "Suno accepted the split. Retrieve the group when ready.");
                job["group_id"] = json!(group);
                if let Some(root) = self.dir.parent() {
                    let _ = browser::remember(root, &uid(&v["audio_id"])?, &group);
                }
                None
            }
            Ok(ResultData::Failed(reason)) => {
                set(&mut job, "failed", reason);
                None
            }
            Err(_) if paid || v["operation"] == "upload" => {
                set(&mut job, "unknown", "No verified response. Check provider history before any new request.");
                None
            }
            Err(_) => {
                set(&mut job, "failed", "Suno preparation failed. Check sign-in and unlock status.");
                None
            }
        };
        let _guard = self.guard()?;
        let current = self.read()?;
        if current["state"] != "running" {
            if current["state"] == "cancelled" && job["state"] == "submitted" {
                let mut receipt = current;
                for key in ["audio_ids", "group_id", "video_id"] {
                    if !job[key].is_null() {
                        receipt[key] = job[key].clone();
                    }
                }
                self.store(&receipt)?;
                return Ok(receipt);
            }
            return Ok(current);
        }
        if let Some(result) = staged {
            match result {
                Ok(file) => {
                    let path = file.path.clone();
                    let seconds = file.seconds;
                    if file.publish().is_ok() {
                        set(&mut job, "complete", "Verified local audio. Preview before adding.");
                        job["path"] = json!(path);
                        job["duration_seconds"] = json!(seconds);
                    } else {
                        set(&mut job, "failed", "Could not publish audio. Check destination and provider history.");
                    }
                }
                Err(_) => {
                    set(&mut job, "failed", "Audio validation failed. Check provider history before another request.")
                }
            }
        }
        self.store(&job)?;
        Ok(job)
    }
}

pub(super) fn dispatch(root: &Path, v: &V) -> R<V> {
    let dir = root.join("GenerationJobs");
    fs::create_dir_all(&dir)?;
    if v["op"] == "generation_list" {
        let mut jobs = vec![];
        for item in fs::read_dir(&dir)?.flatten().take(12288) {
            let path = item.path();
            if path.extension().is_none_or(|x| x != "json") || path.is_symlink() {
                continue;
            }
            let Some(id) = path.file_stem().and_then(|s| s.to_str()).and_then(|s| Uuid::parse_str(s).ok()) else {
                continue;
            };
            if let Ok(job) = (Journal { dir: dir.clone(), id: id.to_string() }).status(false) {
                jobs.push(job);
            }
        }
        jobs.sort_by_key(|j| std::cmp::Reverse(j["created"].as_u64()));
        jobs.truncate(128);
        return Ok(json!({"ok":true,"jobs":jobs}));
    }
    let journal = Journal { dir, id: uid(&v["id"])? };
    match v["op"].as_str() {
        Some("generation_submit") => journal.submit(v, || provide(root, &journal.id, v)),
        Some("generation_status") if v["refresh"] == true => refresh::poll(&journal, fetch),
        Some("generation_status") => journal.status(false),
        Some("generation_cancel") => journal.status(true),
        _ => Err("Invalid operation".into()),
    }
}

#[cfg(test)]
mod media_tests;

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn journal(root: &Path) -> Journal {
        Journal { dir: root.to_owned(), id: Uuid::new_v4().to_string() }
    }
    fn paid() -> V {
        json!({"provider":"lyria","prompt":"test prompt","confirmed":true})
    }
    pub(super) fn wav() -> Vec<u8> {
        let mut bytes = io::Cursor::new(Vec::new());
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: 48000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut w = hound::WavWriter::new(&mut bytes, spec).unwrap();
        for i in 0..4800 {
            w.write_sample((i % 128) as i16).unwrap();
        }
        w.finalize().unwrap();
        bytes.into_inner()
    }
    fn mp3_stream() -> Vec<u8> {
        // MPEG-1 Layer III silence at 48 kHz and 128 kb/s.
        let mut frame = [0u8; 384];
        frame[..4].copy_from_slice(&[0xff, 0xfb, 0x94, 0]);
        let data = STANDARD.encode(frame.repeat(8));
        format!("data: {}\n\ndata: [DONE]\n", json!({"choices":[{"delta":{"audio":{"data":data}}}]})).into_bytes()
    }
    #[test]
    fn lyria_stream_decodes_once_and_disconnect_never_resubmits() {
        let root = tempfile::tempdir().unwrap();
        let j = journal(root.path());
        let path = root.path().join("output.mp3");
        let result =
            j.submit(&paid(), || Ok(ResultData::Audio(path.clone(), music(mp3_stream().as_slice())?))).unwrap();
        assert_eq!(result["state"], "complete", "{result}");
        assert!(path.is_file());
        assert_eq!(j.submit(&paid(), || panic!("duplicate completion")).unwrap(), result);
        assert_eq!(j.status(true).unwrap(), result);
        let disconnected = journal(root.path());
        let receipt = disconnected.submit(&paid(), || Err("disconnected".into())).unwrap();
        assert_eq!(receipt["state"], "unknown");
        assert_eq!(disconnected.submit(&paid(), || panic!("resubmitted")).unwrap(), receipt);
        assert!(!fs::read_to_string(j.file("json")).unwrap().contains("test prompt"));
    }
    #[test]
    fn suno_creation_and_unlocked_download_are_separate() {
        let root = tempfile::tempdir().unwrap();
        let j = journal(root.path());
        let id = Uuid::new_v4().to_string();
        let mut v = paid();
        v["provider"] = json!("suno");
        let submitted = j.submit(&v, || created(&json!({"clips":[{"id":id},{"id":id}]}))).unwrap();
        assert_eq!(submitted["state"], "submitted");
        assert_eq!(submitted["audio_ids"], json!([id]));
        assert!(submitted["path"].is_null());
        assert_eq!(j.submit(&v, || panic!("second submission")).unwrap(), submitted);
        assert!(created(&json!({"clips":[{"id":"invalid"}]})).is_err());
        let prep = journal(root.path());
        let path = root.path().join("unlocked.wav");
        let v = json!({"provider":"suno","confirmed":true,"audio_id":id});
        let result = prep.submit(&v, || Ok(ResultData::Audio(path.clone(), wav()))).unwrap();
        assert_eq!(result["state"], "complete", "{result}");
        assert_eq!(result["paid"], false);
        assert_eq!(result["duration_seconds"], 0.1);
        assert!(path.is_file());
    }
    #[test]
    fn split_receipt_survives_restart_and_cancellation() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("GenerationJobs");
        fs::create_dir_all(&dir).unwrap();
        let j = journal(&dir);
        let source = Uuid::new_v4().to_string();
        let group = Uuid::new_v4().to_string();
        let v = json!({"provider":"suno","confirmed":true,"audio_id":source,"operation":"split","suno":{"mode":"two"}});
        let result = j
            .submit(&v, || {
                j.status(true)?;
                Ok(ResultData::Split(group.clone()))
            })
            .unwrap();
        assert_eq!(result["state"], "cancelled");
        assert_eq!(result["group_id"], group);
        assert_eq!(result["audio_id"], source);
        assert!(root.path().join("SunoSplits").join(source).join(group).exists());
        assert_eq!(j.submit(&v, || panic!("resubmitted")).unwrap(), result);
        assert_eq!(dispatch(root.path(), &json!({"op":"generation_status","id":j.id})).unwrap(), result);
    }
    #[test]
    fn cancel_racing_submission_discards_local_result() {
        let root = tempfile::tempdir().unwrap();
        let j = journal(root.path());
        let path = root.path().join("cancelled.wav");
        let result = j
            .submit(&paid(), || {
                assert_eq!(j.status(false)?["state"], "running");
                assert_eq!(j.status(true)?["state"], "cancelled");
                Ok(ResultData::Audio(path.clone(), wav()))
            })
            .unwrap();
        assert_eq!(result["state"], "cancelled");
        assert!(!path.exists());
        assert_eq!(j.submit(&paid(), || panic!("retried cancellation")).unwrap(), result);
    }
    #[test]
    fn early_cancel_blocks_a_late_submit_and_is_listed() {
        let root = tempfile::tempdir().unwrap();
        let id = Uuid::new_v4().to_string();
        let receipt = dispatch(root.path(), &json!({"op":"generation_cancel","id":id})).unwrap();
        assert_eq!(receipt["state"], "cancelled");
        let j = Journal { dir: root.path().join("GenerationJobs"), id };
        assert_eq!(j.submit(&paid(), || panic!("submitted despite early cancellation")).unwrap(), receipt);
        assert_eq!(dispatch(root.path(), &json!({"op":"generation_list"})).unwrap()["jobs"][0], receipt);
    }
    #[test]
    fn bad_audio_crash_and_unconfirmed_input_cannot_publish() {
        let root = tempfile::tempdir().unwrap();
        let j = journal(root.path());
        let mut invalid = paid();
        invalid["confirmed"] = json!(false);
        assert!(j.submit(&invalid, || panic!("not authorized")).is_err());
        assert!(!j.file("claim").exists());
        let path = root.path().join("broken.mp3");
        let result = j.submit(&paid(), || Ok(ResultData::Audio(path.clone(), b"ID3".repeat(500)))).unwrap();
        assert_eq!(result["state"], "failed");
        assert!(!path.exists());
        let interrupted = journal(root.path());
        fs::File::create_new(interrupted.file("claim")).unwrap();
        interrupted.store(&json!({"id":interrupted.id,"provider":"lyria","state":"running","ok":true})).unwrap();
        let receipt = interrupted.submit(&paid(), || panic!("unclaimed retry")).unwrap();
        assert_eq!(receipt["state"], "unknown");
    }
}
