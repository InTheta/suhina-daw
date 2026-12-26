// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later
//! Session-only audit events. No project serialization, paths or audio assets.
use super::{MasterPlan, Session};
use std::{
    collections::VecDeque,
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Clone)]
pub(crate) struct Record {
    prefix: u128,
    text: Arc<str>,
}

/// One completed review or a later undo/redo of precisely that edit.
pub struct MasterReview {
    pub id: String,
    pub unix_seconds: u64,
    pub outcome: &'static str,
    pub text: Arc<str>,
}
#[derive(Default)]
pub(crate) struct Reviews {
    events: VecDeque<MasterReview>,
    serial: u32,
}
impl Reviews {
    pub(crate) fn append(&mut self, record: &Record, outcome: &'static str) {
        self.serial = self.serial.wrapping_add(1);
        self.events.push_front(MasterReview {
            id: format!("{:024x}{:08x}", record.prefix >> 32, self.serial),
            unix_seconds: SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs(),
            outcome,
            text: record.text.clone(),
        });
        self.events.truncate(32);
    }
}
impl Session {
    /// Most recent first, scoped to this open document.
    pub fn master_reviews(&self) -> impl ExactSizeIterator<Item = &MasterReview> {
        self.history.reviews.events.iter()
    }
    /// Close an unapplied proposal without touching the undo stack.
    pub fn dismiss_master_review(&mut self, prefix: u128, text: String, stale: bool) {
        self.history.reviews.append(&Record { prefix, text: text.into() }, if stale { "stale" } else { "discarded" });
    }
}
impl MasterPlan {
    /// Attach the redacted review only after successfully committing the proposal.
    pub fn apply_reviewed(self, s: &mut Session, prefix: u128, text: String) -> Result<(), String> {
        self.apply(s)?;
        let record = Record { prefix, text: text.into() };
        if let Some(step) = s.history.undo.last_mut() {
            step.review = Some(record.clone());
        }
        s.history.reviews.append(&record, "accepted");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn only_undoing_the_reviewed_step_adds_an_event() {
        let mut s = Session::new(crate::blank_project());
        let plan = s.master_plan(&json!([{"id":"eq","params":{"a2Gain":-1.}}])).unwrap();
        plan.apply_reviewed(&mut s, 1, "report".into()).unwrap();
        s.execute("device.add", &json!({"track":"main","id":"utility"})).unwrap();
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(s.master_reviews().len(), 1);
        s.execute("edit.undo", &json!({})).unwrap();
        s.execute("edit.redo", &json!({})).unwrap();
        assert_eq!(s.master_reviews().map(|r| r.outcome).collect::<Vec<_>>(), ["redone", "undone", "accepted"]);
        let ids = s.master_reviews().map(|r| r.id.clone()).collect::<std::collections::BTreeSet<_>>();
        assert_eq!(ids.len(), 3);
        assert!(s.master_reviews().all(|e| &*e.text == "report"));
    }
    #[test]
    fn bounded_history_is_separate_from_edits_and_other_documents() {
        let mut s = Session::new(crate::blank_project());
        let revision = s.change_count();
        for i in 0..35 {
            s.dismiss_master_review(i, i.to_string(), false);
        }
        assert_eq!(s.master_reviews().len(), 32);
        assert_eq!(&*s.master_reviews().last().unwrap().text, "3");
        assert!(!s.can_undo());
        assert_eq!(s.change_count(), revision);
        assert_eq!(Session::new(crate::blank_project()).master_reviews().len(), 0);
    }
}
