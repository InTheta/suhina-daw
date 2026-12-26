// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A proposal owns no live edits. Only a reviewed, successfully rendered snapshot can be committed.
use super::*;
use suhina_session::{ExportData, MasterPlan};
mod demo;
mod export;
mod history;
mod panel;
mod summary;
mod validation;

fn token() -> Result<String, String> {
    let mut b = [0; 16];
    getrandom::fill(&mut b).map_err(|_| "Cannot start a review")?;
    Ok(format!("{:032x}", u128::from_be_bytes(b)))
}

struct Scratch(PathBuf);
impl Drop for Scratch {
    fn drop(&mut self) {
        for name in ["Current.wav", "Proposed.wav"] {
            let _ = std::fs::remove_file(self.0.join(name));
        }
        let _ = std::fs::remove_dir(&self.0);
    }
}

fn render(data: &ExportData, path: &Path) -> Result<(), String> {
    let result = suhina_session::export_from(data, &json!({"path":path,"sampleRate":48000,"bitDepth":"32f"}))
        .map_err(|_| "Could not render this arrangement. Check the source files and device settings.")?;
    if result["warnings"].as_array().is_none_or(|v| !v.is_empty()) || result["misses"].as_u64().unwrap_or_default() > 0
    {
        return Err("Render incomplete. Check missing media, plug-ins and export warnings.".into());
    }
    Ok(())
}

fn stereo(a: &[[f32; 2]], levels: &mut Value) {
    let (mut ll, mut rr, mut lr) = (0., 0., 0.);
    for &[l, r] in a {
        let (x, y) = (f64::from(l), f64::from(r));
        ll += x * x;
        rr += y * y;
        lr += x * y;
    }
    let mid = ll + rr + 2. * lr;
    let side = ll + rr - 2. * lr;
    levels["correlation"] = json!((ll * rr > 0.).then(|| (lr / (ll * rr).sqrt()).clamp(-1., 1.)));
    levels["side_mid_db"] = json!((mid > 0. && side > 0.).then(|| 10. * (side / mid).log10()));
    levels["headroom_db"] = json!(levels["true_peak_dbtp"].as_f64().map(|v| -v));
}

fn snapshot(mut data: ExportData, candidate: Option<suhina_engine::model::Project>) -> Result<Outcome, String> {
    let dir = std::env::temp_dir().join(format!("pressure-review-{}", token()?));
    std::fs::create_dir(&dir).map_err(|_| "Cannot prepare temporary audio")?;
    let scratch = Scratch(dir);
    let current = scratch.0.join("Current.wav");
    render(&data, &current)?;
    if let Some(project) = candidate {
        data.project = project;
        let proposed = scratch.0.join("Proposed.wav");
        render(&data, &proposed)?;
        let pair = analyze(vec![current, proposed])?;
        Ok(Outcome::Pair(Box::new(pair)))
    } else {
        let (audio, rate) = decode(&current)?;
        let mut metrics = levels(&current, &audio, rate, &mut Vec::new())?;
        stereo(&audio, &mut metrics);
        metrics["sample_rate"] = json!(rate);
        Ok(Outcome::Capture(metrics))
    }
}

enum Outcome {
    Capture(Value),
    Advice(Value),
    Pair(Box<Analysis>),
}

#[derive(Default)]
pub(in crate::app::pressure) struct Assistant {
    demo: demo::Review,
    latency: Value,
    record_key: u128,
    validation: validation::Validation,
    export_notice: Option<(u64, String)>,
    revision: Option<(u64, u64)>,
    plan: Option<MasterPlan>,
    ticket: String,
    metrics: Value,
    comment: String,
    provider: String,
    pending: Option<Receiver<Result<Outcome, String>>>,
    phase: &'static str,
    error: Option<String>,
    previous: Option<Master>,
    goal: String,
    claude: bool,
    hosted: Option<(usize, String, f64)>,
}

impl Assistant {
    fn revision(s: &Session) -> (u64, u64) {
        (s.studio_identity(), s.change_count())
    }
    fn start(
        &mut self,
        phase: &'static str,
        work: impl FnOnce() -> Result<Outcome, String> + Send + 'static,
    ) -> Result<(), String> {
        let (tx, rx) = channel();
        std::thread::Builder::new()
            .name("master-review".into())
            .spawn(move || {
                let _ = tx.send(work());
            })
            .map_err(|_| "Cannot start mastering worker")?;
        self.pending = Some(rx);
        self.phase = phase;
        self.error = None;
        Ok(())
    }
    fn clear(&mut self, deck: &mut Master, phase: &'static str) {
        if let Some(prev) = self.previous.take() {
            *deck = prev;
        }
        self.pending = None;
        self.plan = None;
        self.ticket.clear();
        self.comment.clear();
        self.error = None;
        self.phase = phase;
        self.hosted = None;
    }
    fn stage(&mut self, s: &mut Session, changes: &Value) -> Result<(), String> {
        let plan = s.master_plan(changes)?;
        let mut key = [0; 16];
        getrandom::fill(&mut key).map_err(|_| "Cannot allocate review ID")?;
        self.record_key = u128::from_be_bytes(key);
        self.latency = super::latency(s);
        self.ticket = token()?;
        self.plan = Some(plan);
        self.phase = "staged";
        self.error = None;
        Ok(())
    }
    pub(in crate::app::pressure) fn poll(&mut self, s: &mut Session, deck: &mut Master) {
        if self.revision.is_some_and(|r| r != Self::revision(s)) || self.plan.as_ref().is_some_and(|p| !p.valid(s)) {
            self.dismiss_record(s, deck, true);
            self.clear(deck, "stale");
            self.metrics = Value::Null;
            self.revision = None;
            self.error = Some("Project changed. Measure again before proposing edits.".into());
            return;
        }
        let Some(rx) = self.pending.as_ref() else { return };
        let result = match rx.try_recv() {
            Ok(v) => v,
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(_) => Err("Mastering worker disconnected".into()),
        };
        self.finish(s, deck, result);
    }

    fn finish(&mut self, s: &mut Session, deck: &mut Master, result: Result<Outcome, String>) {
        self.pending = None;
        let result = result.and_then(|v| {
            match v {
                Outcome::Capture(metrics) => {
                    self.metrics = metrics;
                    self.phase = "measured";
                }
                Outcome::Advice(v) => {
                    if v["ok"] != true {
                        return Err(v["message"].as_str().unwrap_or("No verified advice returned").to_owned());
                    }
                    if v["changes"]
                        .as_array()
                        .is_none_or(|a| a.iter().any(|p| p.get("device").is_some() || !p["id"].is_string()))
                    {
                        return Err("Agent suggestions are restricted to native devices".into());
                    }
                    self.stage(s, &v["changes"])?;
                    self.comment = v["comment"].as_str().unwrap_or_default().chars().take(500).collect();
                }
                Outcome::Pair(analysis) => {
                    deck.stop();
                    self.previous = Some(std::mem::take(deck));
                    deck.analysis = Some(*analysis);
                    self.phase = "ready";
                }
            }
            Ok(())
        });
        if let Err(e) = result {
            self.phase = if self.plan.is_some() { "staged" } else { "failed" };
            self.error = Some(e);
        }
    }

    pub(in crate::app::pressure) fn locked(&self) -> bool {
        self.previous.is_some() || self.phase == "rendering"
    }

    fn state(&self, s: &mut Session, deck: &Master) -> Value {
        json!({"state":if self.phase.is_empty(){"idle"}else{self.phase},"pending":self.pending.is_some(),
            "metrics":self.metrics,"chain":s.master_context(),"review":self.plan.as_ref().map(|_|&self.ticket),
            "proposal":self.plan.as_ref().map(MasterPlan::details),"comment":self.comment,"provider":self.provider,
            "review_summary":self.review_summary(deck),"comparison":self.previous.as_ref().map(|_|deck.state()),"error":self.error})
    }

    pub(in crate::app::pressure) fn command(
        &mut self,
        s: &mut Session,
        deck: &mut Master,
        id: &str,
        p: &Value,
    ) -> Result<Value, String> {
        self.poll(s, deck);
        if matches!(id, "studio.masterValidate" | "studio.masterValidation") {
            return self.validation.request(id == "studio.masterValidate", blocked(s));
        }
        if matches!(id, "studio.masterHistory" | "studio.masterExport") {
            return self.history_command(s, deck, id, p);
        }
        if id == "studio.masterContext" {
            return Ok(self.state(s, deck));
        }
        if self.pending.is_some() && id != "studio.masterDiscard" {
            return Err("Wait for the current request".into());
        }
        if blocked(s) && id != "studio.masterDiscard" {
            return Err("Stop transport and recording first".into());
        }
        if matches!(id, "studio.masterAccept" | "studio.masterDiscard" | "studio.masterAudition") {
            if self.plan.is_none() || p["review"] != self.ticket {
                return Err("Review the current proposal before continuing".into());
            }
        } else if self.plan.is_some() {
            return Err("Accept or discard the current proposal first".into());
        }
        match id {
            "studio.masterCapture" => {
                let data = s.export_data();
                self.metrics = Value::Null;
                self.revision = Some(Self::revision(s));
                self.start("measuring", move || snapshot(data, None))?;
            }
            "studio.masterPropose" | "studio.masterSuggest" => {
                if self.metrics["integrated_lufs"].as_f64().is_none() {
                    return Err("Measure a non-silent arrangement first".into());
                }
                if id == "studio.masterSuggest" {
                    let provider = p["provider"].as_str().ok_or("Select an agent")?;
                    if !matches!(provider, "Codex" | "Claude Code") {
                        return Err("Unsupported agent".into());
                    }
                    let goal = p["goal"].as_str().unwrap_or_default().split_whitespace().collect::<Vec<_>>().join(" ");
                    if goal.is_empty() || goal.chars().count() > 500 {
                        return Err("Describe your goal in 1–500 characters".into());
                    }
                    let request = json!({"op":"master_advice","provider":provider,"context":{"metrics":self.metrics,"chain":s.master_context(),"goal":goal}});
                    self.provider = provider.into();
                    self.start("advising", move || review(request).map(Outcome::Advice))?;
                } else {
                    self.provider = "Manual / MCP".into();
                    self.stage(s, &p["changes"])?;
                }
            }
            "studio.masterAudition" => {
                if self.phase != "staged" || deck.pending.is_some() {
                    return Err("Wait for a staged proposal".into());
                }
                let project = self.plan.as_ref().ok_or("No proposal")?.candidate();
                let data = s.export_data();
                deck.stop();
                self.start("rendering", move || snapshot(data, Some(project)))?;
            }
            "studio.masterAccept" => {
                if self.phase != "ready" || self.previous.is_none() {
                    return Err("Audition the proposed chain first".into());
                }
                if deck.blind {
                    return Err("Reveal the comparison before applying it".into());
                }
                let text = self.record_text(deck, "accepted").ok_or("Missing review measurements")?;
                let plan = self.plan.take().ok_or("No proposal")?;
                let result = plan.apply_reviewed(s, self.record_key, text);
                self.clear(deck, if result.is_ok() { "accepted" } else { "stale" });
                self.metrics = Value::Null;
                self.revision = None;
                result?;
            }
            "studio.masterDiscard" => {
                self.dismiss_record(s, deck, false);
                self.clear(deck, "discarded");
            }
            _ => return Err("Unknown proposal action".into()),
        }
        Ok(self.state(s, deck))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn capture_distinguishes_mono_inverted_and_silent_audio() {
        let mut v = json!({"true_peak_dbtp":-1.5});
        stereo(&[[0.5, 0.5]; 32], &mut v);
        assert_eq!(v["correlation"], 1.);
        assert_eq!(v["headroom_db"], 1.5);
        stereo(&[[0.5, -0.5]; 32], &mut v);
        assert_eq!(v["correlation"], -1.);
        stereo(&[[0., 0.]; 32], &mut v);
        assert!(v["correlation"].is_null() && v["side_mid_db"].is_null());
    }

    #[test]
    fn an_edit_invalidates_a_proposal_and_a_late_response() {
        let mut s = Session::new(suhina_session::blank_project());
        let mut a = Assistant {
            revision: Some(Assistant::revision(&s)),
            metrics: json!({"integrated_lufs":-15.}),
            ..Default::default()
        };
        let mut deck = Master::default();
        let p = json!({"changes":[{"id":"eq","params":{"a2Gain":-0.4}}]});
        let draft = a.command(&mut s, &mut deck, "studio.masterPropose", &p).unwrap();
        let ticket = json!({"review":draft["review"]});
        assert!(a.command(&mut s, &mut deck, "studio.masterAccept", &ticket).is_err());
        assert!(a.command(&mut s, &mut deck, "studio.masterDiscard", &json!({"review":"stale"})).is_err());
        assert!(!s.can_undo());
        let (tx, rx) = channel();
        a.pending = Some(rx);
        tx.send(Ok(Outcome::Capture(json!({"integrated_lufs":-20.})))).unwrap();
        s.execute("device.add", &json!({"track":"main","id":"utility"})).unwrap();
        a.poll(&mut s, &mut deck);
        assert_eq!(a.phase, "stale");
        let rows = a.command(&mut s, &mut deck, "studio.masterHistory", &json!({})).unwrap();
        assert_eq!(rows["reviews"][0]["outcome"], "stale");
        assert_eq!(s.master_reviews().len(), 1);
        let mut other = Session::new(suhina_session::blank_project());
        assert!(
            a.command(&mut other, &mut deck, "studio.masterExport", &json!({"id":rows["reviews"][0]["id"]})).is_err()
        );
        assert!(a.metrics.is_null() && a.plan.is_none() && a.pending.is_none());
        assert!(a.command(&mut s, &mut deck, "studio.masterAccept", &ticket).is_err());
        assert_eq!(s.project().main_channel().unwrap().devices.len(), 1);
    }
}
