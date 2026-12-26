// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Cached observations only. Reading a snapshot never starts a provider or accepts a grant.
use super::panel::action;
use super::*;

#[derive(Default)]
pub(super) struct Connections {
    editor: Option<(bool, usize)>,
    worker: Option<&'static str>,
    suno: Option<&'static str>,
    key: Option<bool>,
}

fn row(code: &str, message: impl Into<String>) -> Value {
    json!({"code":code,"message":message.into()})
}

fn repair(code: &str) -> &'static str {
    match code {
        "worker_missing" => "Restore pressure-runtime beside the editor from the matching Studio package.",
        "worker_interrupted" => "Worker stopped. Check recent jobs before starting a new request.",
        "sign_in_required" => "Sign in to Suno, then check the account again.",
        "provider_missing" => "Connect Suno in Codex, then check the account.",
        "access_denied" => "Check Suno account permissions and access to the selected song.",
        "audio_locked" => "Locked audio. Choose an unlocked song in the Suno browser. No credit used.",
        "format_unavailable" => "Choose an available format in the Suno browser.",
        "quota_exhausted" => "Check usage in Suno and wait for the limit to reset.",
        "key_missing" => "Run pressure-runtime key in the Studio folder, then check the key.",
        "receipt_missing" | "outcome_unknown" => "Check recent jobs and provider history. Do not repeat the request.",
        _ => "Check the provider connection and account usage.",
    }
}

impl Studio {
    pub(in crate::app::pressure) fn editor_access(&mut self, enabled: bool, pending: usize) {
        self.jobs.connections.editor = Some((enabled, pending));
    }

    pub(super) fn observe_connection(&mut self, op: &str, v: &Value) {
        let c = &mut self.jobs.connections;
        c.worker = Some(match v["code"].as_str() {
            Some("worker_missing") => "worker_missing",
            Some("worker_interrupted") if v["ok"] != true => "worker_interrupted",
            _ if v["ok"].is_boolean() => "worker_responded",
            _ => "worker_interrupted",
        });
        if op == "lyria_key" {
            c.key = v["configured"].as_bool();
        }
        if matches!(op, "suno_status" | "suno_login") {
            self.jobs.account = Value::Null;
            c.suno = Some(match v["code"].as_str() {
                _ if v["ok"] == true => "signed_in",
                Some("access_denied") => "access_denied",
                Some("provider_missing") => "provider_missing",
                Some("quota_exhausted") => "quota_exhausted",
                _ => "account_unknown",
            });
        }
        // Historical receipts describe the original request, not today's credentials.
        if op != "generation_status" && (v["needs_login"] == true || v["code"] == "sign_in_required") {
            c.suno = Some("sign_in_required");
            self.jobs.account = Value::Null;
        }
        if op == "generation_submit" && v["code"] == "key_missing" {
            c.key = Some(false);
        }
    }

    pub(super) fn connection_snapshot(&self) -> Value {
        let c = &self.jobs.connections;
        let account = &self.jobs.account;
        let editor = match c.editor {
            Some((false, _)) => row("editor_disabled", "Enable AI agents in Settings for MCP access."),
            Some((true, n)) if n > 0 => row("approval_pending", "Review the pending connection in the editor."),
            Some((true, _)) => row("editor_enabled", "MCP access enabled. Each connection needs approval."),
            None => row("editor_unknown", "Check AI agents in Settings."),
        };
        let project = match self.destination {
            Some((id, _)) if !self.take_preview => {
                row("project_selected", format!("Tab {id} · {}", self.destination_name))
            }
            _ => row("project_required", "Open a project and select its tab."),
        };
        let worker = match c.worker {
            Some("worker_responded") => row("worker_responded", "Last worker replied."),
            Some(code) => row(code, repair(code)),
            None => row("worker_unchecked", "Check the local key or refresh job history to test the worker."),
        };
        let suno = match c.suno {
            Some("signed_in") => row("signed_in", "Account verified at last check."),
            Some(code) => row(code, repair(code)),
            None => row("account_unchecked", "Check Suno to read access and usage."),
        };
        let key = match c.key {
            Some(true) => row("key_present", "Local key found. Access and balance unverified."),
            Some(false) => row("key_missing", repair("key_missing")),
            None => row("key_unchecked", "Check the local OpenRouter key without contacting the provider."),
        };
        let feature = if !self.jobs.suno {
            row("eligibility_unknown", "Lyria access unverified.")
        } else if !account.is_object() {
            row("eligibility_unknown", "Check Suno for current capabilities.")
        } else if let Some(reason) = self.unsupported() {
            row("feature_unavailable", reason)
        } else {
            row("feature_listed", "Selected Suno settings pass cached capability checks.")
        };
        let quota = match (account["credits"].as_f64(), account["downloads"].as_f64()) {
            (None, None) => row("quota_unknown", "Check Suno for credit and download balances."),
            (credits, downloads) => {
                let display = |v: Option<f64>| v.map_or_else(|| "unknown".to_owned(), |n| n.to_string());
                row(
                    if credits == Some(0.) {
                        "credits_empty"
                    } else if downloads == Some(0.) {
                        "downloads_empty"
                    } else {
                        "usage_reported"
                    },
                    format!("{} credits · {} download credits", display(credits), display(downloads)),
                )
            }
        };
        let receipt = self.jobs.current.as_ref().and_then(|j| {
            let code = j["code"].as_str().or_else(|| (j["state"] == "unknown").then_some("outcome_unknown"))?;
            Some(row(code, repair(code)))
        });
        json!({"editor":editor,"project":project,"worker":worker,"suno":suno,"openrouter":key,"feature":feature,"quota":quota,"receipt":receipt})
    }

    pub(super) fn connection_summary(&mut self, ui: &mut Ui) {
        egui::CollapsingHeader::new("Connections").show(ui, |ui| {
            let rows = self.connection_snapshot();
            for (label, key) in [
                ("Editor", "editor"),
                ("Project", "project"),
                ("Worker", "worker"),
                ("Suno", "suno"),
                ("Suno usage", "quota"),
                ("OpenRouter", "openrouter"),
                ("Feature", "feature"),
                ("Job", "receipt"),
            ] {
                if let Some(message) = rows[key]["message"].as_str() {
                    ui.small(format!("{label} · {message}"))
                        .on_hover_text(rows[key]["code"].as_str().unwrap_or_default());
                }
            }
            let wait = self.jobs.busy().then_some("Wait for the current operation");
            ui.horizontal_wrapped(|ui| {
                if action(ui, "Check Suno", wait) {
                    self.job_action(ui, "studio.generationLibrary", json!({"action":"status"}));
                }
                if action(ui, "Check local key", wait) {
                    self.job_action(ui, "studio.generationLibrary", json!({"action":"lyria_key"}));
                }
                if rows["suno"]["code"] == "sign_in_required" && action(ui, "Sign in to Suno", wait) {
                    self.status = match self.jobs.send(json!({"op":"suno_login"})) {
                        Ok(()) => "Complete sign-in in your browser…".into(),
                        Err(e) => e,
                    };
                    ui.ctx().request_repaint();
                }
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn reply(s: &mut Studio, op: &str, result: Result<Value, String>) -> Value {
        let (tx, rx) = channel();
        s.jobs.request = Some((op.into(), rx));
        tx.send(result).unwrap();
        let snapshot = s.generation("studio.generationStatus", &json!({}), &egui::Context::default()).unwrap();
        assert_eq!(snapshot["connections"], s.connection_snapshot());
        assert!(!s.jobs.busy());
        snapshot["connections"].clone()
    }
    #[test]
    fn native_and_mcp_share_recovery_codes_and_clear_stale_grants() {
        let mut s = Studio::default();
        s.set_destination(Some((3, 17)), "Demo");
        s.editor_access(false, 0);
        s.jobs.suno = true;
        let d = reply(&mut s, "lyria_key", Err("Could not launch reviewer".into()));
        assert_eq!(d["editor"]["code"], "editor_disabled");
        assert_eq!(d["worker"]["code"], "worker_missing");
        s.editor_access(true, 1);
        let d = reply(&mut s, "suno_status", Ok(json!({"ok":true,"tools":[],"features":[],"credits":0,"downloads":5})));
        assert_eq!(d["editor"]["code"], "approval_pending");
        assert_eq!(d["feature"]["code"], "feature_unavailable");
        assert_eq!(d["quota"]["code"], "credits_empty");
        let d = reply(&mut s, "suno_status", Ok(json!({"ok":false,"needs_login":true})));
        assert_eq!(d["suno"]["code"], "sign_in_required");
        assert_eq!(d["quota"]["code"], "quota_unknown");
        let d = reply(&mut s, "suno_status", Ok(json!({"ok":false,"code":"access_denied"})));
        assert_eq!(d["suno"]["code"], "access_denied");
        let d = reply(&mut s, "lyria_key", Ok(json!({"ok":true,"configured":false})));
        assert_eq!(d["openrouter"]["code"], "key_missing");
        s.set_destination(Some((3, 18)), "Demo");
        assert_eq!(s.connection_snapshot()["suno"]["code"], "account_unchecked");
    }
    #[test]
    fn never_replace_job_with_a_different_receipt() {
        let mut s = Studio::default();
        s.set_destination(Some((3, 17)), "Demo");
        s.jobs.current = Some(json!({"id":"one","state":"unknown"}));
        s.jobs.status_id = Some(json!("one"));
        let d = reply(&mut s, "generation_status", Ok(json!({"ok":true,"id":"two","state":"complete"})));
        assert_eq!(d["receipt"]["code"], "outcome_unknown");
        assert_eq!(s.jobs.current.as_ref().unwrap()["id"], "one");
        s.jobs.status_id = Some(json!("one"));
        let d = reply(
            &mut s,
            "generation_status",
            Ok(json!({"ok":true,"id":"one","state":"failed","code":"audio_locked"})),
        );
        assert_eq!(d["receipt"]["code"], "audio_locked");
    }
}
