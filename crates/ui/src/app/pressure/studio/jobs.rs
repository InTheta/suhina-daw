// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Generation is staged in the active editor. Only submission reaches a paid endpoint.
use super::*;
mod connections;
mod editor;
mod panel;
#[cfg(test)]
mod suno_qa;
mod writing;

type Worker = (String, Receiver<Result<Value, String>>);
#[derive(Default)]
pub(super) struct Jobs {
    current: Option<Value>,
    history: Vec<Value>,
    suno: bool,
    editor: editor::Editor,
    writing: writing::Writing,
    validating: Option<Value>,
    quoting: Option<Value>,
    library_request: Option<Value>,
    account: Value,
    connections: connections::Connections,
    status_id: Option<Value>,
    video_models: Value,
    picker: Value,
    request: Option<Worker>,
    browse: Option<Worker>,
    result: Value,
    library_update: Option<Value>,
    reveal: Option<&'static str>,
    error: Option<String>,
}

fn fresh(uuid: bool) -> Result<String, String> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).map_err(|_| "Cannot allocate request ID")?;
    bytes[6] = bytes[6] & 15 | 64;
    bytes[8] = bytes[8] & 63 | 128;
    let s = format!("{:032x}", u128::from_be_bytes(bytes));
    Ok(if uuid { format!("{}-{}-{}-{}-{}", &s[..8], &s[8..12], &s[12..16], &s[16..20], &s[20..]) } else { s })
}

fn visible_job(mut v: Value) -> Value {
    if let Some(obj) = v.as_object_mut() {
        obj.remove("path");
    }
    v
}

fn with_op(p: &Value, op: &str) -> Result<Value, String> {
    let mut request = json!({"op":op});
    for (key, value) in p.as_object().ok_or("Expected editor settings")? {
        if !matches!(key.as_str(), "provider" | "prompt" | "suno" | "operation" | "mode" | "audio_id" | "upload_path") {
            return Err("Unexpected draft field".into());
        }
        request[key] = value.clone();
    }
    Ok(request)
}

impl Jobs {
    fn busy(&self) -> bool {
        self.request.is_some()
    }
    fn worker(payload: Value) -> Result<Worker, String> {
        let op = payload["op"].as_str().ok_or("Missing operation")?.to_owned();
        let (tx, rx) = channel();
        std::thread::Builder::new()
            .name("studio-generation".into())
            .spawn(move || {
                let _ = tx.send(review(payload));
            })
            .map_err(|_| "Could not start Studio worker")?;
        Ok((op, rx))
    }
    fn send(&mut self, payload: Value) -> Result<(), String> {
        self.request = Some(Self::worker(payload)?);
        self.result = Value::Null;
        self.error = None;
        Ok(())
    }
}

impl Studio {
    pub(in crate::app::pressure) fn preview_create(&mut self) {
        let _=self.edit_draft(&json!({"provider":"suno","mode":"simple","suno":{"description":"Night train by the coast, muted drums and warm electric piano","controls":{"weirdness":0.45,"style_influence":0.65}}}),false);
    }

    pub(super) fn invalidate_job(&mut self) {
        self.confirmed = false;
        if self.jobs.current.as_ref().is_some_and(|j| matches!(j["state"].as_str(), Some("draft" | "confirmed"))) {
            self.jobs.current = None;
        }
    }

    pub(in crate::app) fn job_action(&mut self, ui: &Ui, command: &str, params: Value) {
        if let Err(message) = self.generation(command, &params, ui.ctx()) {
            self.status = message;
        }
    }

    fn draft_job(&mut self, p: &Value) -> Result<(), String> {
        let provider = p["provider"].as_str().ok_or("Choose a provider")?;
        let prompt = p["prompt"].as_str().map(str::trim);
        let audio = p["audio_id"].as_str();
        let structured = p["suno"].is_object();
        let upload = p["operation"] == "upload";
        let (model, cost) = match (provider, prompt, audio) {
            ("suno", None, _) if upload => {
                ("Audio upload", "Send this file to Suno only if you have permission to upload it. No song generation.")
            }
            ("suno", None, _) if p["operation"] == "video" => (
                p["suno"]["model"].as_str().unwrap_or("Suno Video"),
                "Request a quote to send the prompt to Suno without starting a render.",
            ),
            ("suno", None, _) if structured => (
                p["suno"]["model"].as_str().unwrap_or("Suno default"),
                "One paid Suno request. Check current credit costs before confirming.",
            ),
            ("suno", None, Some(_)) => ("Unlocked audio", "Cached or unlocked audio only. No credit purchase."),
            ("suno", Some(_), None) => {
                ("Suno default", "One paid request for two songs. Check Suno costs before confirming.")
            }
            ("lyria", Some(_), None) => ("google/lyria-4", "One paid OpenRouter request. Final cost unknown."),
            _ => return Err("Choose a prompt or an existing Suno audio ID".into()),
        };
        if prompt.is_some_and(|s| s.is_empty() || s.chars().count() > 4000) {
            return Err("Enter 1–4000 characters".into());
        }
        let id = fresh(true)?;
        let review = fresh(false)?;
        if structured {
            self.edit_draft(p, false)?;
        } else if let Some(text) = prompt {
            self.edit_draft(&json!({"provider":provider,"prompt":text}), false)?;
        }
        self.confirmed = false;

        self.jobs.current = Some(json!({"id":id,"review":review,"provider":provider,"model":model,
            "names":if structured {self.review_names()} else {json!({})},
            "destination":self.destination_name,"target":self.destination,"state":"draft","paid":!upload && (prompt.is_some() || structured),"upload_path":p["upload_path"],
            "format":p["format"],"operation":p["operation"],"suno":p["suno"],"mode":p["mode"],
            "credit_impact":cost,"prompt":prompt,"audio_id":audio,"message":"Review the request before confirming."}));
        self.jobs.error = None;
        self.jobs.result = Value::Null;
        self.status = "Draft ready. Nothing sent.".into();
        Ok(())
    }

    fn match_job(&self, p: &Value) -> Result<Value, String> {
        self.jobs
            .current
            .as_ref()
            .filter(|j| j["id"] == p["id"])
            .cloned()
            .ok_or_else(|| "Check the current generation job ID".into())
    }

    fn change_job(&mut self, command: &str, p: &Value) -> Result<(), String> {
        let mut j = self.match_job(p)?;
        let state = j["state"].as_str().unwrap_or_default();
        if command == "studio.generationCancel" {
            match state {
                "draft" | "confirmed" => {
                    j["state"] = json!("cancelled");
                    j["message"] = json!("Cancelled before submission.");
                }
                "running" | "unknown" => {
                    self.jobs.send(json!({"op":"generation_cancel","id":p["id"]}))?;
                    j["message"] = json!("Checking cancellation. Provider charges may still apply.");
                }
                _ => return Err("This job cannot be cancelled".into()),
            }
        } else {
            if j["target"] != json!(self.destination)
                || j["destination"] != self.destination_name
                || !self.matches_editor(&j)
            {
                return Err("Inputs changed. Prepare a fresh draft.".into());
            }
            if j["suno"].is_object()
                && let Some(reason) = self.unsupported()
            {
                return Err(reason.into());
            }
            if command == "studio.generationConfirm" {
                if j["operation"] == "video" && !j["video_credits"].is_number() {
                    return Err("Request the video price first".into());
                }
                if state != "draft" || j["review"] != p["review"] || p["accept_cost"] != j["paid"] {
                    return Err("Review the current draft and its credit impact".into());
                }
                j["state"] = json!("confirmed");
                j["message"] = json!("Confirmed. Ready for one submission.");
            } else {
                if state != "confirmed" {
                    return Err("Confirm this draft once before submitting".into());
                }
                let mut request =
                    json!({"op":"generation_submit","id":j["id"],"provider":j["provider"],"confirmed":true});
                for key in [
                    "prompt",
                    "audio_id",
                    "format",
                    "suno",
                    "operation",
                    "mode",
                    "upload_path",
                    "upload_sha256",
                    "video_credits",
                ] {
                    if !j[key].is_null() {
                        request[key] = j[key].clone();
                    }
                }
                self.jobs.send(request)?;
                j["state"] = json!("running");
                j["message"] = json!("Submitted once. Check status before any further action.");
            }
        }
        j.as_object_mut().ok_or("Invalid generation draft")?.remove("review");
        self.status = j["message"].as_str().unwrap_or_default().into();
        self.jobs.current = Some(j);
        self.confirmed = false;
        Ok(())
    }

    pub(in crate::app) fn generation(
        &mut self,
        command: &str,
        p: &Value,
        ctx: &egui::Context,
    ) -> Result<Value, String> {
        self.poll_jobs(ctx);
        if self.destination.is_none() || self.take_preview {
            return Err("Select a live project".into());
        }
        let browsing =
            command == "studio.generationLibrary" && matches!(p["action"].as_str(), Some("search" | "stems"));
        let op = self.jobs.request.as_ref().map(|(op, _)| op.as_str());
        if op.is_some()
            && !browsing
            && command != "studio.generationStatus"
            && !(command == "studio.generationCancel" && op == Some("generation_submit"))
        {
            return Err("Wait for the pending generation operation".into());
        }
        match command {
            "studio.generationWrite" => self.request_writing(p)?,
            "studio.generationQuote" => {
                let j = self.match_job(p)?;
                if j["operation"] != "video" || j["state"] != "draft" || !self.matches_editor(&j) {
                    return Err("Review a video draft first".into());
                }
                let mut request = with_op(&self.editor_request(), "generation_quote")?;
                request["id"] = j["id"].clone();
                self.jobs.send(request)?;
                self.jobs.quoting = Some(j["id"].clone());
                self.status = "Checking Suno video price…".into();
            }
            "studio.generationDraft" => {
                if self
                    .jobs
                    .current
                    .as_ref()
                    .is_some_and(|j| matches!(j["state"].as_str(), Some("running" | "unknown")))
                {
                    return Err("Check the previous job before starting another".into());
                }
                if p.get("suno").is_some() {
                    self.edit_draft(p, false)?;
                    if let Some(reason) = self.unsupported() {
                        return Err(reason.into());
                    }
                    let request = self.editor_request();
                    self.jobs.send(with_op(&request, "generation_validate")?)?;
                    self.jobs.validating = Some(request);
                    self.status = "Checking settings before review...".into();
                } else {
                    self.draft_job(p)?;
                }
            }
            "studio.editDraft" => self.edit_draft(p, false)?,
            "studio.saveDraft" | "studio.savePreset" => {
                let request =
                    if p.as_object().is_some_and(|o| o.is_empty()) { self.editor_request() } else { p.clone() };
                if request.get("upload_path").is_some() {
                    return Err("Upload paths cannot be saved".into());
                }
                let op = if command == "studio.saveDraft" { "studio_save_draft" } else { "studio_save_preset" };
                self.jobs.send(with_op(&request, op)?)?;
            }
            "studio.loadDraft" | "studio.loadPreset" => {
                let op = if command == "studio.loadDraft" { "studio_load_draft" } else { "studio_load_preset" };
                let mut request = json!({"op":op});
                if let Some(id) = p.get("id") {
                    request["id"] = id.clone();
                }
                self.jobs.send(request)?;
            }
            "studio.generationConfirm" | "studio.generationSubmit" | "studio.generationCancel" => {
                self.change_job(command, p)?
            }
            "studio.generationStatus" => {
                if let Some(id) = p.get("id") {
                    if self.jobs.current.as_ref().is_some_and(|j| {
                        &j["id"] == id
                            && j["state"] != "unknown"
                            && j["state"] != "running"
                            && !(p["refresh"] == true && j["state"] == "submitted")
                    }) {
                        // Local drafts and terminal results need no worker round trip.
                    } else if self.jobs.busy() {
                        self.match_job(p)?;
                    } else {
                        if self
                            .jobs
                            .current
                            .as_ref()
                            .is_some_and(|j| matches!(j["state"].as_str(), Some("draft" | "confirmed")))
                        {
                            return Err("Cancel the current draft before loading history".into());
                        }
                        let mut request = json!({"op":"generation_status","id":id});
                        if p["refresh"] == true {
                            request["refresh"] = json!(true);
                        }
                        self.jobs.send(request)?;
                        self.jobs.status_id = Some(id.clone());
                    }
                }
            }
            "studio.generationList" => self.jobs.send(json!({"op":"generation_list"}))?,
            "studio.generationPreview" => {
                let j = self.match_job(p)?;
                if j["state"] != "complete" || !j["path"].is_string() || self.pending.is_some() {
                    return Err("Wait for verified local audio and the take library".into());
                }
                self.jobs.send(json!({"op":"studio_files"}))?;
            }
            "studio.generationLibrary" => {
                let op = match p["action"].as_str() {
                    Some("status") => "suno_status",
                    Some("lyria_key") => "lyria_key",
                    Some("video_models") => "suno_video_models",
                    Some("costs") => "suno_costs",
                    Some("search" | "workspaces" | "voices" | "models") => "suno_library",
                    Some("stems") => "suno_stems",
                    Some("analysis") => "suno_analysis",
                    Some("draft") => "studio_draft",
                    _ => return Err("Unknown library action".into()),
                };
                let mut request = p.clone();
                let o = request.as_object_mut().ok_or("Expected library request")?;
                o.remove("action");
                if matches!(p["action"].as_str(), Some("workspaces" | "voices" | "models")) {
                    o.insert("source".into(), p["action"].clone());
                }
                o.insert("op".into(), json!(op));
                if matches!(op, "suno_library" | "suno_stems") {
                    if self.jobs.browse.is_some() {
                        return Err("Wait for the current library page".into());
                    }
                    self.jobs.browse = Some(Jobs::worker(request)?);
                    self.jobs.library_request = Some(p.clone());
                    self.jobs.error = None;
                    self.jobs.result = Value::Null;
                } else {
                    self.jobs.send(request)?;
                }
            }
            _ => return Err("Unknown generation action".into()),
        }
        ctx.request_repaint();
        Ok(self.generation_snapshot())
    }

    pub(in crate::app) fn generation_snapshot(&self) -> Value {
        json!({"connections":self.connection_snapshot(),"editor":self.editor_request(),"job":self.jobs.current.clone().map(visible_job),"pending":self.jobs.busy()||self.jobs.browse.is_some(),"browsing":self.jobs.browse.is_some(),
            "jobs":self.jobs.history,"result":self.jobs.result,"error":self.jobs.error,"project":self.destination.map(|d|d.0)})
    }

    pub(in crate::app) fn requested_source(&mut self) -> Option<&'static str> {
        self.jobs.reveal.take()
    }
    pub(in crate::app) fn take_library_update(&mut self) -> Option<Value> {
        self.jobs.library_update.take()
    }

    pub(in crate::app) fn poll_jobs(&mut self, ctx: &egui::Context) {
        for browsing in [true, false] {
            let slot = if browsing { &mut self.jobs.browse } else { &mut self.jobs.request };
            let Some((op, rx)) = slot.take() else { continue };
            let v = match rx.try_recv() {
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    *slot = Some((op, rx));
                    ctx.request_repaint_after(Duration::from_millis(120));
                    continue;
                }
                Ok(Ok(v)) => v,
                Ok(Err(e)) if e == "Could not launch reviewer" || e == "Could not locate Studio" => {
                    json!({"ok":false,"code":"worker_missing","message":"Cannot start pressure-runtime. Restore the matching Studio package."})
                }
                _ => {
                    json!({"ok":false,"code":"worker_interrupted","message":"The worker stopped before replying. Check recent jobs."})
                }
            };
            self.observe_connection(&op, &v);
            if let Err(e) = self.finish_job(&op, v) {
                if matches!(op.as_str(), "generation_submit" | "generation_cancel")
                    && let Some(j) = &mut self.jobs.current
                {
                    j["state"] = json!("unknown");
                    j["code"] = json!("receipt_missing");
                    j["message"] = json!("Outcome unknown. Check job history and usage before another request.");
                }
                self.status = e.clone();
                self.jobs.error = Some(e);
            }
        }
    }

    fn finish_job(&mut self, op: &str, mut v: Value) -> Result<(), String> {
        if op == "generation_status"
            && let Some(expected) = self.jobs.status_id.take()
            && v["ok"] == true
            && v["id"] != expected
        {
            return Err("Receipt does not match the requested job. Check history.".into());
        }
        let listing = if matches!(op, "suno_library" | "suno_stems") { self.jobs.library_request.take() } else { None };
        let picker =
            listing.as_ref().is_some_and(|p| matches!(p["action"].as_str(), Some("workspaces" | "voices" | "models")));
        if matches!(op, "suno_library" | "suno_stems") && !picker {
            let mut raw = if v.is_object() { v.clone() } else { json!({"ok":false,"message":"Library disconnected"}) };
            raw["request"] = json!(listing);
            self.jobs.library_update = Some(raw);
        }
        if v["ok"] != true {
            if op == "generation_validate" {
                self.jobs.validating = None;
            }
            return Err(v["message"].as_str().unwrap_or("No verified response. Check history before retrying.").into());
        }
        match op {
            "generation_validate" => {
                let draft = self.jobs.validating.take().ok_or("No pending draft")?;
                if draft != self.editor_request() {
                    return Err("Settings changed. Review again.".into());
                }
                let upload = draft["operation"] == "upload";
                if upload
                    && !v["upload_sha256"]
                        .as_str()
                        .is_some_and(|s| s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit()))
                {
                    return Err("Missing upload fingerprint".into());
                }
                self.draft_job(&draft)?;
                if upload && let Some(j) = self.jobs.current.as_mut() {
                    for key in ["upload_sha256", "upload_bytes", "duration_seconds", "waveform"] {
                        j[key] = v[key].clone();
                    }
                }
            }
            "studio_writing" => self.finish_writing(&v)?,
            "generation_quote" => {
                let id = self.jobs.quoting.take().ok_or("No pending quote")?;
                let mut j = self.match_job(&json!({"id":id}))?;
                if j["state"] != "draft"
                    || j["operation"] != "video"
                    || !self.matches_editor(&j)
                    || !v["credits"].as_f64().is_some_and(|c| c >= 0.)
                {
                    return Err("Video draft changed or price unavailable".into());
                }
                j["video_credits"] = v["credits"].clone();
                if v["model_label"].is_string() {
                    j["model"] = v["model_label"].clone();
                }
                j["duration_s"] = v["duration_s"].clone();
                j["review"] = json!(fresh(false)?);
                j["credit_impact"] = json!(format!("{} Suno Visuals credits for this render.", v["credits"]));
                self.status = "Price ready. Review before rendering.".into();
                self.jobs.current = Some(j);
            }
            "generation_list" => {
                self.jobs.history =
                    v["jobs"].as_array().ok_or("Missing history")?.iter().take(100).cloned().map(visible_job).collect();
                self.status = format!("{} recent generation jobs", self.jobs.history.len());
            }
            "generation_submit" | "generation_status" | "generation_cancel" => {
                if !v["id"].is_string() || !v["state"].is_string() {
                    return Err("Missing job receipt".into());
                }
                if let Some(prev) = &self.jobs.current
                    && prev["id"] == v["id"]
                {
                    for field in ["destination", "model", "credit_impact", "audio_id", "paid"] {
                        if v[field].is_null() {
                            v[field] = prev[field].clone();
                        }
                    }
                } else if op != "generation_status" {
                    return Err("Unexpected job ID".into());
                }
                if op == "generation_submit" && v["state"] == "complete" && v["path"].is_string() {
                    self.jobs.reveal = Some(if v["provider"] == "lyria" { "lyria" } else { "takes" });
                }
                self.status = v["message"].as_str().unwrap_or("Job updated").into();
                self.confirmed = false;
                self.jobs.current = Some(v);
            }
            "studio_files" => {
                let path = self
                    .jobs
                    .current
                    .as_ref()
                    .and_then(|j| j["path"].as_str())
                    .map(PathBuf::from)
                    .ok_or("No published audio")?;
                let rows = v["files"].as_array().ok_or("Missing take inventory")?;
                self.library = Default::default();
                self.load_takes(rows, None);
                self.loaded = true;
                let (take, index, row) = self
                    .takes
                    .iter()
                    .find_map(|(t, rows)| {
                        rows.iter()
                            .enumerate()
                            .find(|(_, r)| r.path.as_ref() == Some(&path) && r.unavailable.is_none())
                            .map(|(index, r)| (t.clone(), index, r))
                    })
                    .ok_or("Published file unavailable in the take library")?;
                let name = row.name.clone();
                self.active = take;
                self.page = Page::Stems;
                let state = self.take_command("studio.state", &json!({}))?;
                let file = &state["files"][index]["id"];
                self.take_command("studio.cue", &json!({"file":file}))?;
                self.jobs.result = json!({"preview":name,"file":file});
                self.status = format!("Preview · {name}");
            }
            _ => {
                if op == "studio_draft" {
                    self.invalidate_job();
                    self.jobs.suno = false;
                    self.receive(&v);
                }
                if op == "suno_video_models" {
                    self.jobs.video_models = v["models"].clone();
                }
                if matches!(op, "suno_status" | "suno_login") {
                    self.jobs.account = v.clone();
                }
                if op == "studio_load_draft" || op == "studio_load_preset" {
                    self.edit_draft(&v, op == "studio_load_preset")?;
                }
                if picker {
                    self.jobs.picker = v.clone();
                    self.jobs.picker["request"] = json!(listing);
                }
                if let Some(rows) = v["songs"].as_array_mut() {
                    for row in rows {
                        if let Some(obj) = row.as_object_mut() {
                            obj.remove("path");
                        }
                    }
                    // The stem response mirrors songs with local paths.
                    if op == "suno_stems" {
                        v["data"]["stems"] = v["songs"].clone();
                    }
                }
                self.status = v["message"].as_str().unwrap_or("Library updated").into();
                self.jobs.result = v;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn generation_approval_is_bound_to_contents_and_destination() {
        let mut studio = Studio::default();
        studio.set_destination(Some((1, 1)), "First");
        studio.draft_job(&json!({"provider":"lyria","prompt":"acoustic"})).unwrap();
        let mut p = studio.jobs.current.clone().unwrap();
        p["accept_cost"] = json!(false);
        assert!(studio.change_job("studio.generationConfirm", &p).is_err());
        p["accept_cost"] = json!(true);
        studio.change_job("studio.generationConfirm", &p).unwrap();
        assert!(studio.change_job("studio.generationConfirm", &p).is_err());
        studio.prompt.push('x');
        assert!(studio.change_job("studio.generationSubmit", &p).is_err());
        studio.set_destination(Some((2, 2)), "Second");
        assert!(studio.jobs.current.is_none());
        assert!(studio.change_job("studio.generationSubmit", &p).is_err());
    }
    #[test]
    fn simultaneous_search_and_validation_keep_separate_requests() {
        let mut s = Studio::default();
        s.set_destination(Some((1, 1)), "One");
        s.edit_draft(&json!({"provider":"suno","suno":{"description":"draft"}}), false).unwrap();
        let draft = s.editor_request();
        s.jobs.validating = Some(draft.clone());
        let query = json!({"action":"search","query":"local"});
        s.jobs.library_request = Some(query.clone());
        let (tx, rx) = channel();
        s.jobs.browse = Some(("suno_library".into(), rx));
        tx.send(Ok(json!({"ok":false,"message":"offline"}))).unwrap();
        let (tx, rx) = channel();
        s.jobs.request = Some(("generation_validate".into(), rx));
        tx.send(Ok(json!({"ok":true}))).unwrap();
        s.poll_jobs(&egui::Context::default());
        assert_eq!(s.take_library_update().unwrap()["request"], query);
        assert_eq!(s.jobs.current.as_ref().unwrap()["suno"], draft["suno"]);
        assert!(!s.jobs.busy());
    }
    #[test]
    fn remote_library_results_update_the_picker_once_and_keep_paths_local() {
        let mut s = Studio::default();
        s.finish_job("suno_library", json!({"ok":true,"songs":[{"title":"Mix","path":"private"}]})).unwrap();
        assert!(s.generation_snapshot()["result"]["songs"][0]["path"].is_null());
        assert_eq!(s.take_library_update().unwrap()["songs"][0]["path"], "private");
        assert!(s.take_library_update().is_none());
    }

    #[test]
    fn a_late_result_cannot_follow_the_user_to_another_tab() {
        let mut s = Studio::default();
        s.set_destination(Some((1, 1)), "First");
        let (tx, rx) = channel();
        s.jobs.request = Some(("studio_draft".into(), rx));
        tx.send(Ok(json!({"ok":true,"draft":"wrong tab"}))).unwrap();
        s.set_destination(Some((2, 2)), "Second");
        s.poll_jobs(&egui::Context::default());
        assert!(s.prompt.is_empty());
        assert!(!s.jobs.busy());
        assert!(s.jobs.current.is_none());
    }

    #[test]
    fn cancelled_drafts_and_lost_receipts_never_resubmit() {
        let mut s = Studio::default();
        s.set_destination(Some((3, 3)), "Third");
        s.draft_job(&json!({"provider":"suno","prompt":"beat"})).unwrap();
        let p = s.jobs.current.clone().unwrap();
        s.change_job("studio.generationCancel", &p).unwrap();
        assert!(s.change_job("studio.generationSubmit", &p).is_err());
        let (tx, rx) = channel();
        drop(tx);
        s.jobs.request = Some(("generation_submit".into(), rx));
        s.poll_jobs(&egui::Context::default());
        assert_eq!(s.jobs.current.as_ref().unwrap()["state"], "unknown");
        assert!(s.change_job("studio.generationSubmit", &p).is_err());
        assert!(!s.jobs.busy());
    }
}
