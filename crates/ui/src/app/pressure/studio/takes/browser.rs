// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Shared filters and staged local files. Picking a file never edits a project.
use super::*;
use crate::App;

#[derive(Default)]
pub(in crate::app::pressure::studio) struct Library {
    query: String,
    kind: String,
    source: String,
    pub(super) picker: Option<bool>,
    staged: Option<Selection>,
}

struct Selection {
    stems: bool,
    paths: Vec<PathBuf>,
    name: String,
}

impl Library {
    pub(super) fn reset_filters(&mut self) {
        self.query.clear();
        self.source.clear();
        self.kind.clear();
    }
    pub(super) fn matches(&self, take: &Take, rows: &[TakeFile]) -> bool {
        if (self.kind == "stems" && take.full_mix) || (self.kind == "tracks" && !take.full_mix) {
            return false;
        }
        let needle = self.query.trim().to_lowercase();
        let title = needle.is_empty() || take.name.to_lowercase().contains(&needle);
        rows.iter().any(|r| {
            (self.source.is_empty() || r.metadata["source"] == self.source)
                && (title || r.name.to_lowercase().contains(&needle))
        })
    }

    pub(super) fn filters(&self) -> Value {
        json!({"kind":if self.kind.is_empty(){"all"}else{&self.kind},
               "source":if self.source.is_empty(){"all"}else{&self.source},"query":self.query})
    }

    fn filter_bar(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            let width = (ui.available_width() - 58.).max(56.);
            text_input(
                ui,
                egui::TextEdit::singleline(&mut self.query)
                    .desired_width(width)
                    .hint_text("Search takes or filenames")
                    .char_limit(200),
            );
            if button(ui, "Reset").clicked() {
                self.query.clear();
                self.source.clear();
                self.kind.clear();
            }
        });
        ui.horizontal_wrapped(|ui| {
            for (id, label) in [("", "All audio"), ("stems", "Stems"), ("tracks", "Full tracks")] {
                let r = choice_word(ui, label, label, self.kind == id);
                show_focus(ui, &r);
                if r.clicked() {
                    self.kind = id.into();
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            for (id, label) in [("", "All sources"), ("Suno", "Suno"), ("Lyria", "Lyria"), ("Local", "Local")] {
                let r = choice_word(ui, label, &format!("Source {label}"), self.source == id);
                show_focus(ui, &r);
                if r.clicked() {
                    self.source = id.into();
                }
            }
        });
    }
}

impl App {
    /// The desktop owns the system chooser. MCP uses approved paths instead.
    pub fn take_studio_audio_picker(&mut self) -> Option<bool> {
        self.engineer.studio.library.picker.take()
    }
    pub fn stage_studio_audio(&mut self, stems: bool, paths: Vec<PathBuf>) {
        let studio = &mut self.engineer.studio;
        if paths.is_empty() {
            return;
        }
        if paths.len() > 64 {
            studio.status = "Choose up to 64 files at a time.".into();
            return;
        }
        let name = paths
            .first()
            .and_then(|p| if paths.len() == 1 && !stems { p.file_stem() } else { p.parent()?.file_name() })
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .chars()
            .take(80)
            .collect();
        studio.library.staged = Some(Selection { stems, paths, name });
    }
}

impl Studio {
    pub(in crate::app) fn library_command(
        &mut self,
        id: &str,
        p: &Value,
        ctx: &egui::Context,
    ) -> Result<Value, String> {
        if self.take_preview {
            return Err("Preview fixtures cannot change the library".into());
        }
        match id {
            "studio.browse" => {
                let filter = |key: &str| p[key].as_str().filter(|s| *s != "all").unwrap_or_default().to_owned();
                self.library.kind = filter("kind");
                self.library.source = filter("source");
                self.library.query = p["query"].as_str().unwrap_or_default().into();
            }
            "studio.collect" => {
                if self.pending.is_some() || self.library.staged.is_some() || self.take_import.is_some() {
                    return Err("Finish the current library request first".into());
                }
                self.start_collection(ctx, p["kind"] == "stems", p["name"].as_str().unwrap_or_default(), &p["paths"]);
                if self.pending.is_none() {
                    return Err("Could not start collection worker".into());
                }
            }
            _ => return Err("Unknown library operation".into()),
        }
        ctx.request_repaint();
        self.take_command("studio.state", &json!({}))
    }

    fn start_collection(&mut self, ctx: &egui::Context, stems: bool, name: &str, paths: &Value) {
        self.stop_cue();
        self.take_review = None;
        self.notice.clear();
        let kind = if stems { "stems" } else { "tracks" };
        self.submit_ctx(ctx, json!({"op":"studio_collect","kind":kind,"name":name.trim(),"paths":paths}));
        if self.pending.is_some() {
            self.status = "Checking audio and copying to the library…".into();
        }
    }

    pub(in crate::app) fn has_staged_files(&self) -> bool {
        self.library.staged.is_some()
    }

    pub(in crate::app) fn review_files(&mut self, ui: &mut Ui) {
        let Some(files) = self.library.staged.as_mut() else { return };
        let mut save = false;
        let mut cancel = false;
        ui.group(|ui| {
            ui.set_max_width(ui.available_width());
            ui.strong(format!(
                "{} {}",
                files.paths.len(),
                if files.stems { "stems · one set" } else { "full tracks · separate takes" }
            ));
            text_input(
                ui,
                egui::TextEdit::singleline(&mut files.name)
                    .hint_text("Collection name")
                    .char_limit(80)
                    .desired_width(ui.available_width()),
            );
            egui::ScrollArea::vertical().id_salt("picked-audio").max_height(86.).show(ui, |ui| {
                for path in &files.paths {
                    ui.add(egui::Label::new(path.file_name().unwrap_or_default().to_string_lossy()).truncate())
                        .on_hover_text(path.display().to_string());
                }
            });
            ui.small("Copies to Music / Pressure / Local. Your originals stay in place.");
            ui.horizontal_wrapped(|ui| {
                save = button_if(ui, "Save to library", self.pending.is_none()).clicked();
                cancel = button_if(ui, "Cancel", self.pending.is_none()).clicked();
            });
        });
        if cancel {
            self.library.staged = None;
        } else if save {
            let name = files.name.clone();
            let paths = json!(files.paths);
            let stems = files.stems;
            self.start_collection(ui.ctx(), stems, &name, &paths);
        }
    }

    pub(in crate::app) fn load_buttons(&mut self, ui: &mut Ui) {
        ui.horizontal_wrapped(|ui| {
            self.file_buttons(ui);
        });
    }

    fn file_buttons(&mut self, ui: &mut Ui) {
        let enabled = self.pending.is_none() && self.library.staged.is_none() && !self.take_preview;
        for (stems, label, help) in [
            (true, "Load stems…", "Choose WAV or MP3 files to group as one stem set"),
            (false, "Load tracks…", "Choose full songs or mixes to audition separately"),
        ] {
            let r = button_if(ui, label, enabled).on_hover_text(help);
            show_focus(ui, &r);
            if r.clicked() {
                self.library.picker = Some(stems);
            }
        }
    }

    pub(super) fn browse_audio(&mut self, ui: &mut Ui) -> bool {
        ui.horizontal_wrapped(|ui| {
            self.file_buttons(ui);
            if Action::Refresh.draw(ui, self.pending.is_none() && !self.take_preview).clicked()
                || (!self.loaded && self.pending.is_none())
            {
                self.stop_cue();
                self.take_review = None;
                self.waves = waves::Waves::default();
                self.takes.clear();
                self.loaded = true;
                self.submit(ui, json!({"op":"studio_files"}));
            }
        });
        self.review_files(ui);
        if !self.status.is_empty() {
            ui.small(&self.status);
        }
        if !self.notice.is_empty() {
            ui.label(&self.notice);
        }
        self.library.filter_bar(ui);
        let mut chosen = None;
        let matches: Vec<_> = self.takes.iter().filter(|(t, r)| self.library.matches(t, r)).collect();
        if matches.is_empty() {
            if self.pending.is_none() {
                ui.label(if self.takes.is_empty() {
                    "Load a stem set or a full track to get started."
                } else {
                    "No matches. Reset the filters or try another filename."
                });
            }
            return false;
        }
        ui.small(format!("{} of {} takes", matches.len(), self.takes.len()));
        let active = matches.iter().any(|(t, _)| **t == self.active);
        egui::ScrollArea::vertical()
            .id_salt(("take-list", &self.library.query, &self.library.kind, &self.library.source))
            .max_height(155.)
            .show_rows(ui, HEIGHT, matches.len(), |ui, range| {
                for index in range {
                    let (take, files) = matches[index];
                    let source = files.first().and_then(|f| f.metadata["source"].as_str()).unwrap_or("Preview");
                    let kind = if take.full_mix { "Track".into() } else { format!("{} stems", files.len()) };
                    let name = take.label(files);
                    let title = name.strip_prefix("Full mix / ").unwrap_or(name);
                    let label = format!("{source} · {kind}   {title}");
                    let r = choice(ui, &label, self.active == *take).on_hover_text(&label);
                    show_focus(ui, &r);
                    if r.clicked() {
                        chosen = Some(take.clone());
                    }
                }
            });
        if let Some(t) = chosen {
            self.select_take(t);
            true
        } else {
            active
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn browse_by_source_kind_and_filename_without_losing_a_selection() {
        let mut s = super::super::tests::staged(vec![
            super::super::tests::audio("Kit", "Kick.wav", false),
            super::super::tests::audio("Song", "Final.wav", true),
        ]);
        let ctx = egui::Context::default();
        s.takes.get_mut(&s.active).unwrap()[0].selected = true;
        let r = s
            .library_command("studio.browse", &json!({"kind":"tracks","query":"final","source":"Suno"}), &ctx)
            .unwrap();
        assert_eq!(r["matches"].as_array().unwrap().len(), 1);
        assert_eq!(r["matches"][0]["name"], "Song");
        assert_eq!(r["selected_count"], 1);
        let r = s.library_command("studio.browse", &json!({"source":"Local"}), &ctx).unwrap();
        assert_eq!(r["matches"], json!([]));
        assert!(s.take_import.is_none());
    }
}
