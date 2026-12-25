// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Text suggestions stay separate from the reviewed song until applied.
use super::*;
use panel::action;

#[derive(Default)]
pub(super) struct Writing {
    expanded: bool,
    brief: String,
    field: String,
    suggestion: String,
}

impl Studio {
    pub(super) fn request_writing(&mut self, p: &Value) -> Result<(), String> {
        let brief = p["brief"].as_str().unwrap_or("").trim();
        let field = p["field"].as_str().unwrap_or("");
        if p["accept_cost"] != true
            || !matches!(field, "lyrics" | "style")
            || brief.is_empty()
            || brief.chars().count() > 2000
        {
            return Err("Enter a brief and authorize one OpenRouter text request".into());
        }
        self.jobs.send(json!({"op":"studio_writing","field":field,"brief":brief,"accept_cost":true}))?;
        self.jobs.writing =
            Writing { expanded: true, brief: brief.into(), field: field.into(), suggestion: String::new() };
        self.status = "Drafting a suggestion…".into();
        Ok(())
    }

    pub(super) fn finish_writing(&mut self, v: &Value) -> Result<(), String> {
        let w = &mut self.jobs.writing;
        let text = v["text"].as_str().filter(|s| !s.trim().is_empty()).ok_or("No suggestion returned")?;
        w.suggestion = text.into();
        self.jobs.result = json!({"field":w.field,"text":text});
        self.status = "Suggestion ready. Your song is unchanged.".into();
        Ok(())
    }

    pub(super) fn writing_panel(&mut self, ui: &mut Ui) {
        let mut draft = self.editor_request();
        if draft["mode"] != "custom" || draft.get("operation").is_some() {
            return;
        }
        let w = &mut self.jobs.writing;
        let toggle = choice_word(ui, "Writing assistant", "Writing assistant", w.expanded);
        show_focus(ui, &toggle);
        if toggle.clicked() {
            w.expanded = !w.expanded;
        }
        if !w.expanded {
            return;
        }
        ui.small("OpenRouter · Each request costs credits. Only this brief is shared.");
        text_input(
            ui,
            egui::TextEdit::multiline(&mut w.brief)
                .desired_width(ui.available_width())
                .desired_rows(2)
                .char_limit(2000)
                .hint_text("Theme, mood, language or instruments…"),
        );
        let mut generate = None;
        ui.horizontal_wrapped(|ui| {
            for (field, label) in [("lyrics", "Suggest lyrics"), ("style", "Suggest styles")] {
                if action(ui, label, w.brief.trim().is_empty().then_some("Enter a brief first")) {
                    generate = Some(field);
                }
            }
        });
        if let Some(field) = generate {
            let p = json!({"brief":w.brief,"field":field,"accept_cost":true});
            self.job_action(ui, "studio.generationWrite", p);
            return;
        }
        if w.suggestion.is_empty() {
            return;
        }
        ui.label(&w.suggestion);
        let label = if w.field == "lyrics" { "Replace lyrics" } else { "Replace styles" };
        if action(ui, label, None) {
            draft["suno"][&w.field] = json!(w.suggestion);
            if w.field == "lyrics"
                && let Some(song) = draft["suno"].as_object_mut()
            {
                song.remove("instrumental");
            }
            self.job_action(ui, "studio.editDraft", draft);
        } else if action(ui, "Discard suggestion", None) {
            w.suggestion.clear();
            self.jobs.result = Value::Null;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn suggestions_do_not_change_a_reviewed_song() {
        let mut studio = Studio::default();
        studio.set_destination(Some((1, 1)), "Song");
        studio.draft_job(&json!({"provider":"suno","mode":"custom","suno":{"style":"folk"}})).unwrap();
        let before = studio.editor_request();
        assert!(studio.request_writing(&json!({"brief":"summer","field":"style"})).is_err());
        studio.jobs.writing.field = "style".into();
        studio.finish_job("studio_writing", json!({"ok":true,"text":"piano"})).unwrap();
        assert_eq!(studio.editor_request(), before);
        assert_eq!(studio.generation_snapshot()["result"]["text"], "piano");
        assert_eq!(studio.jobs.current.unwrap()["state"], "draft");
    }
}
