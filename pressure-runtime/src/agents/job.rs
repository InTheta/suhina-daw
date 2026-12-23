// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later
//! Public progress and cancellation live outside the private MCP scope and journal.
use super::*;

pub(super) struct Job(PathBuf);

impl Job {
    pub fn open(v: &V) -> R<Self> {
        let path = PathBuf::from(v["job_dir"].as_str().ok_or("Missing task directory")?);
        let id = v["request_id"].as_str().ok_or("Missing request ID")?;
        let root = env::temp_dir();
        if id.len() != 32
            || !id.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            || !path.is_absolute()
            || path != root.join(format!("pressure-task-{id}"))
            || !path.symlink_metadata()?.is_dir()
            || path.canonicalize()? != root.canonicalize()?.join(format!("pressure-task-{id}"))
        {
            return Err("Invalid task directory".into());
        }
        Ok(Self(path))
    }
    pub fn cancelled(&self) -> bool {
        !self.0.is_dir() || self.0.join("cancel").try_exists().unwrap_or(true)
    }
    pub fn progress(&self, state: &str) -> R<()> {
        let name = self.0.file_name().ok_or("Missing job path")?;
        if !self.0.symlink_metadata()?.is_dir() || self.0.canonicalize()? != env::temp_dir().canonicalize()?.join(name)
        {
            return Err("Task path changed".into());
        }
        // Never open an existing progress file for writing. Replace the directory entry.
        let mut file = tempfile::NamedTempFile::new_in(&self.0)?;
        file.write_all(state.as_bytes())?;
        file.persist(self.0.join("progress"))?;
        Ok(())
    }
}

pub(super) fn report(v: &V, base: &Path, cancelled: bool, result: R<String>) -> V {
    let raw = fs::read_to_string(base.join("actions"));
    let mut bad = base.join("failed").exists() || base.join("pending").exists() || !base.join("read").exists();
    let mut records = Vec::new();
    match raw {
        Ok(text) => {
            for line in text.lines() {
                match serde_json::from_str::<V>(line) {
                    Ok(item) => {
                        bad |= item["outcome"] != "verified"
                            || !item["id"].is_string()
                            || !item["before"].as_array().is_some_and(|rows| !rows.is_empty())
                            || item["before"].as_array().map(Vec::len) != item["after"].as_array().map(Vec::len)
                            || ["request_id", "provider", "project"].iter().any(|&key| item[key] != v[key]);
                        records.push(item);
                    }
                    Err(_) => bad = true,
                }
            }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(_) => bad = true,
    }
    let pending = base.join("pending");
    if pending.exists() {
        let mut entry = fs::read(&pending)
            .ok()
            .and_then(|raw| serde_json::from_slice::<V>(&raw).ok())
            .filter(V::is_object)
            .unwrap_or_else(|| json!({}));
        entry["outcome"] = json!("uncertain");
        records.push(entry);
    }
    let concurrent = base.join("concurrent").exists() || records.iter().any(|r| r["outcome"] == "concurrent");
    bad |= concurrent;
    let answer = result.ok().and_then(|raw| model_json(&raw).ok());
    let complete =
        answer.as_ref().is_some_and(|a| a["complete"] == true && a["count"].as_u64() == Some(records.len() as u64));
    let verified = records.iter().filter(|r| r["outcome"] == "verified").count();
    let edits = if verified == 1 { "edit" } else { "edits" };
    let (status, message) = if cancelled {
        (
            "cancelled",
            format!("Cancelled. {verified} verified {edits} retained. Check any uncertain edits before retrying."),
        )
    } else if !bad && complete && !records.is_empty() {
        ("complete", format!("{verified} {edits} verified against the project."))
    } else if records.is_empty() && !bad && answer.is_some() {
        ("read_only", "Project read. No edits were verified.".into())
    } else if !records.is_empty() {
        ("partial", format!("Task incomplete. {verified} {edits} verified. Inspect the project before retrying."))
    } else {
        ("failed", "Task incomplete. Check approval, connection and active project. No edits were verified.".into())
    };
    let mut actions = records.iter().map(receipt::line).collect::<Vec<_>>().join("\n");
    if concurrent {
        actions
            .push_str("\nConcurrent changes detected outside the requested edit. Check the project before continuing.");
    }
    json!({"status":status,"message":message,"actions":actions,"ok":status=="complete","receipts":records,
        "provider":v["provider"],"project":v["project"],"request_id":v["request_id"]})
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_direct_random_temp_children_are_allowed() -> R<()> {
        let id = Uuid::new_v4().simple().to_string();
        let path = env::temp_dir().join(format!("pressure-task-{id}"));
        fs::create_dir(&path)?;
        let v = json!({"request_id":id,"job_dir":path});
        let job = Job::open(&v)?;
        job.progress("Reading")?;
        assert_eq!(fs::read_to_string(path.join("progress"))?, "Reading");
        fs::write(path.join("cancel"), "")?;
        assert!(job.cancelled());
        assert!(Job::open(&json!({"request_id":id,"job_dir":path.join("nested")})).is_err());
        assert!(Job::open(&json!({"request_id":"../escape","job_dir":path})).is_err());
        fs::remove_dir_all(path)?;
        Ok(())
    }
    #[test]
    fn incomplete_cancelled_or_unreadable_tasks_cannot_claim_success() -> R<()> {
        let d = tempfile::tempdir()?;
        let base = d.path();
        let response =
            |cancelled| report(&json!({}), base, cancelled, Ok(json!({"complete":true,"count":1}).to_string()));
        fs::write(base.join("read"), "1")?;
        fs::write(
            base.join("actions"),
            json!({"id":"track.setMute","outcome":"verified","before":[{"value":false}],"after":[{"value":true}]})
                .to_string(),
        )?;
        assert_eq!(response(false)["ok"], true);
        assert_eq!(response(true)["status"], "cancelled");
        assert_eq!(
            report(&json!({}), base, false, Ok(json!({"complete":true,"count":2}).to_string()))["status"],
            "partial"
        );
        assert_eq!(report(&json!({}), base, false, Ok("Done".into()))["status"], "partial");
        fs::write(base.join("pending"), "{}")?;
        assert_eq!(response(false)["status"], "partial");
        assert_eq!(response(true)["receipts"][1]["outcome"], "uncertain");
        fs::remove_file(base.join("pending"))?;
        fs::write(base.join("failed"), "1")?;
        assert_eq!(response(false)["ok"], false);
        Ok(())
    }
}
