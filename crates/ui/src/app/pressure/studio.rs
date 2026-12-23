// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later
//! Staging and Main inserts for the Pressure workspace.
use super::{BrowserItem, Duration, Receiver, Session, Ui, Value, channel, json, review, song_file};
use crate::kit::{
    controls::{HEIGHT, button, button_if, check_box, choice, choice_word},
    element::BUTTON,
    table::middle_cut,
    theme, widgets,
    widgets::text_input,
};
use std::collections::BTreeMap;

/// Keep custom controls visible when keyboard focus moves inside nested lists.
pub(super) fn show_focus(ui: &Ui, response: &egui::Response) {
    if response.has_focus() {
        ui.painter().rect_stroke(
            response.rect,
            3.,
            egui::Stroke::new(1.5, BUTTON.look().accent()),
            egui::StrokeKind::Inside,
        );
        if response.gained_focus() {
            response.scroll_to_me(None);
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum Action {
    Add,
    Refresh,
    Search,
    Link,
}

impl Action {
    pub(super) const WIDTH: f32 = 30.;

    pub(super) fn draw(self, ui: &mut Ui, enabled: bool) -> egui::Response {
        let (label, hint) = match self {
            Self::Add => ("Add to arrangement", "Add to arrangement at bar 1, one new track per file, warp off"),
            Self::Refresh => ("Refresh", "Refresh local takes"),
            Self::Search => ("Search", "Search Suno songs"),
            Self::Link => ("Link file", "Show or hide the local audio file path"),
        };
        let id = ui.scope_id().with(("source-action", label));
        let (_, rect) = ui.allocate_space(egui::vec2(Self::WIDTH, 26.));
        let cell = widgets::cell(ui, rect, enabled);
        let response = widgets::button_area(&cell, rect, id, label);
        let el = BUTTON.attribute("kind", "push").response(&response).enter();
        let painter = cell.painter();
        let ink = widgets::hover_face(&cell, painter, rect, &el, &response, false, 4.);
        let stroke = egui::Stroke::new(1.6, ink);
        let point = |x, y| rect.center() + egui::vec2(x, y);
        let line = |x, y, u, v| {
            painter.line_segment([point(x, y), point(u, v)], stroke);
        };
        match self {
            Self::Add => {
                line(-7., -5., 4., -5.);
                line(-7., 0., -1., 0.);
                line(-7., 5., -3., 5.);
                line(1., 3., 8., 3.);
                line(4.5, -0.5, 4.5, 6.5);
            }
            Self::Refresh => {
                let arc = (0..=24)
                    .map(|i| {
                        let angle = i as f32 * 0.22;
                        point(5.5 * angle.cos(), 5.5 * angle.sin())
                    })
                    .collect();
                painter.add(egui::Shape::line(arc, stroke));
                line(0., -2., 4., -4.);
                line(4., -4., 3., -8.);
            }
            Self::Search => {
                painter.circle_stroke(point(-1.5, -1.5), 4.5, stroke);
                line(2., 2., 6., 6.);
            }
            Self::Link => {
                for sign in [-1., 1.] {
                    let points = [(0., -4.), (2., -6.), (5., -6.), (6., -5.), (6., -2.), (3., 1.), (1., 1.)];
                    painter.add(egui::Shape::line(points.map(|(x, y)| point(sign * x, sign * y)).to_vec(), stroke));
                }
                line(-2., 2., 2., -2.);
            }
        }
        drop(el);
        show_focus(ui, &response);
        response.on_hover_text(hint)
    }
}

#[derive(Default, Copy, Clone, PartialEq, Eq)]
pub(super) enum Page {
    #[default]
    Stems,
    Suno,
    Create,
    Agents,
    Master,
}

#[derive(Default)]
pub(in crate::app) struct Studio {
    pub(super) page: Page,
    pub(in crate::app) add: Option<Vec<BrowserItem>>,
    pub(in crate::app) insert: Option<(&'static str, Value)>,
    pub(in crate::app) refresh_plugins: bool,
    pub(in crate::app) notice: String,
    effects: Vec<(String, String)>,
    pub(super) filter: String,
    takes: BTreeMap<String, Vec<(bool, BrowserItem)>>,
    active: String,
    prompt: String,
    confirmed: bool,
    pending: Option<Receiver<Result<Value, String>>>,
    loaded: bool,
    status: String,
}
impl Studio {
    /// In-memory preview rows have no file keys and never trigger the initial library request.
    pub(super) fn preview_stems(&mut self) {
        self.loaded = true;
        self.active = "Crossing the Meridian / Extended instrumental session / Alternate take 03".into();
        let rows = [
            "Kick",
            "Snare",
            "Percussion",
            "Bass",
            "Keys",
            "Guitar",
            "Lead vocal",
            "Backing vocals",
            "Strings",
            "Brass",
            "Synth textures",
            "Room microphones",
        ]
        .into_iter()
        .enumerate()
        .map(|(i, part)| {
            let name = format!("{:02} {part} - {}.wav", i + 1, self.active.replace(" / ", " - "));
            (
                true,
                BrowserItem {
                    key: String::new(),
                    name,
                    kind: crate::interaction::drop::ItemKind::Sample,
                    plugin: false,
                },
            )
        })
        .collect();
        self.takes = BTreeMap::from([(self.active.clone(), rows)]);
    }

    pub(super) fn tabs(&mut self, ui: &mut Ui, locked: bool) {
        ui.add_enabled_ui(!locked, |ui| {
            ui.horizontal_wrapped(|ui| {
                for (label, page) in [
                    ("Stems", Page::Stems),
                    ("Suno", Page::Suno),
                    ("Create", Page::Create),
                    ("Agents", Page::Agents),
                    ("Master", Page::Master),
                ] {
                    let tab = choice_word(ui, label, label, self.page == page)
                        .on_disabled_hover_text("Return to the current mix to switch pages");
                    show_focus(ui, &tab);
                    if tab.clicked() {
                        self.page = page;
                        self.confirmed = false;
                        self.notice.clear();
                        if page == Page::Master {
                            self.refresh_plugins = true;
                            self.filter = "Ozone".into();
                        }
                    }
                }
            })
        });
        ui.separator();
        self.poll(ui);
    }
    pub(super) fn poll(&mut self, ui: &mut Ui) {
        if let Some(rx) = &self.pending {
            match rx.try_recv() {
                Ok(Ok(v)) => {
                    self.pending = None;
                    self.receive(&v);
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => ui.ctx().request_repaint_after(Duration::from_millis(150)),
                _ => {
                    self.pending = None;
                    self.status = "Provider disconnected. Check usage before retrying.".into();
                }
            }
        }
    }
    fn submit(&mut self, ui: &Ui, payload: Value) {
        let (tx, rx) = channel();
        if std::thread::Builder::new()
            .name("studio-source".into())
            .spawn(move || {
                let _ = tx.send(review(payload));
            })
            .is_ok()
        {
            self.pending = Some(rx);
            self.status = "Working in the background...".into();
            ui.ctx().request_repaint();
        } else {
            self.status = "Could not start worker.".into();
        }
    }
    fn receive(&mut self, v: &Value) {
        self.status = v["message"].as_str().or(v["error"].as_str()).unwrap_or("No reply").chars().take(300).collect();
        if v["ok"] != true {
            return;
        }
        if let Some(text) = v["draft"].as_str() {
            self.confirmed = false;
            self.prompt = text.chars().take(4000).collect();
        }
        if let Some(rows) = v["files"].as_array() {
            self.takes.clear();
            for row in rows.iter().take(2048) {
                if let (Some(take), Some(item)) = (row["take"].as_str(), row["path"].as_str().and_then(song_file)) {
                    self.takes.entry(take.into()).or_default().push((false, item));
                }
            }
            if let Some(take) = v["select"].as_str() {
                self.active = take.into();
                self.page = Page::Stems;
            }
            if !self.takes.contains_key(&self.active) {
                self.active = self.takes.keys().next().cloned().unwrap_or_default();
            }
            self.loaded = true;
        }
    }
    pub(in crate::app) fn plugins(&mut self, v: Option<Value>) {
        self.effects = v
            .iter()
            .flat_map(|x| x["plugins"].as_array())
            .flatten()
            .filter(|e| e["enabled"] == true && e["type"] == "effect")
            .filter_map(|e| Some((e["name"].as_str()?.to_owned(), e["spec"].as_str()?.to_owned())))
            .collect();
        self.effects.sort();
    }
    pub(super) fn draw(&mut self, ui: &mut Ui, s: &Session) {
        match self.page {
            Page::Master => self.master(ui, s),
            Page::Stems => self.stems(ui),
            Page::Create => self.create(ui),
            _ => {}
        }
    }
    pub(super) fn create(&mut self, ui: &mut Ui) {
        ui.strong("Lyria 4 / OpenRouter");
        ui.small("Uses your OpenRouter key. Set it with OpenRouter key.cmd in StudioLab.");
        if button_if(ui, "Load latest MCP draft", self.pending.is_none())
            .on_disabled_hover_text("Request in progress")
            .clicked()
        {
            self.confirmed = false;
            self.submit(ui, json!({"op":"studio_draft"}));
        }
        ui.label("Describe a song or instrumental. Only this text is sent. Results go to your Music folder.");
        if text_input(
            ui,
            egui::TextEdit::multiline(&mut self.prompt)
                .desired_rows(5)
                .char_limit(4000)
                .hint_text("Tempo, key, instrumentation, arrangement..."),
        )
        .changed()
        {
            self.confirmed = false;
        }
        if check_box(ui, "Authorize one paid generation", self.confirmed).clicked() {
            self.confirmed = !self.confirmed;
        }
        let disabled = if self.pending.is_some() {
            Some("Request in progress")
        } else if self.prompt.trim().is_empty() {
            Some("Describe the music to generate first")
        } else if !self.confirmed {
            Some("Authorize one paid generation before sending this prompt")
        } else {
            None
        };
        if button_if(ui, "Generate audio", disabled.is_none())
            .on_disabled_hover_text(disabled.unwrap_or_default())
            .clicked()
        {
            self.confirmed = false;
            self.submit(ui, json!({"op":"studio_lyria","prompt":self.prompt,"confirmed":true}));
        }
        ui.label(&self.status);
    }
    pub(super) fn stems(&mut self, ui: &mut Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.strong("Local takes");
            if Action::Refresh.draw(ui, self.pending.is_none()).on_disabled_hover_text("Request in progress").clicked()
                || (!self.loaded && self.pending.is_none())
            {
                self.loaded = true;
                self.submit(ui, json!({"op":"studio_files"}));
            }
        });
        ui.small(&self.status);
        ui.small("Prepare songs in Suno or generate in Create. Pick one take below.");
        egui::ScrollArea::vertical().id_salt("take-list").max_height(132.).show(ui, |ui| {
            for (name, items) in &self.takes {
                let count = items.len();
                let unit = if count == 1 { "file" } else { "files" };
                let take = choice(ui, &format!("{count} {unit}  /  {name}"), self.active == *name).on_hover_text(name);
                show_focus(ui, &take);
                if take.clicked() {
                    self.active = name.clone();
                }
            }
        });
        ui.separator();
        if let Some(rows) = self.takes.get_mut(&self.active) {
            ui.add(egui::Label::new(egui::RichText::new(&self.active).strong()).truncate()).on_hover_text(&self.active);
            ui.horizontal_wrapped(|ui| {
                for (label, on) in [("All", true), ("None", false)] {
                    if button(ui, label).clicked() {
                        for (selected, _) in rows.iter_mut() {
                            *selected = on;
                        }
                    }
                }
                let n = rows.iter().filter(|r| r.0).count();
                ui.label(format!("{n} selected"));
                let reason = if n == 0 { "Select at least one file" } else { "Select up to 64 files at once" };
                if Action::Add.draw(ui, (1..=64).contains(&n)).on_disabled_hover_text(reason).clicked() {
                    self.add = Some(rows.iter().filter(|r| r.0).map(|r| r.1.clone()).collect());
                    for (selected, _) in rows.iter_mut() {
                        *selected = false;
                    }
                }
            });
            ui.small("Bar 1 · One track per file · Warp off");
            egui::ScrollArea::vertical().id_salt(("stem-files", &self.active)).show(ui, |ui| {
                for (index, (selected, item)) in rows.iter_mut().enumerate() {
                    ui.push_id(index, |ui| {
                        let (id, rect) = ui.allocate_space(egui::vec2(ui.available_width(), HEIGHT));
                        let (short, _) = middle_cut(
                            ui.painter(),
                            &item.name,
                            &theme::ui_font(theme::TEXT_SMALL),
                            rect.width() - 19.,
                        );
                        let row = widgets::check_box_named(ui, ui.painter(), rect, id, (&short, &item.name), *selected)
                            .on_hover_text(&item.name);
                        show_focus(ui, &row);
                        if row.clicked() {
                            *selected = !*selected;
                        }
                    });
                }
            });
        }
    }
    fn master(&mut self, ui: &mut Ui, s: &Session) {
        let Some(main) = s.project().main_channel() else {
            ui.label("No Main channel.");
            return;
        };
        let track = suhina_engine::model::TrackId::MAIN.0;
        ui.strong("Main / signal order");
        ui.small("Appends one effect. Existing devices stay active.");
        for (i, d) in main.devices.iter().enumerate() {
            ui.label(format!("{}   {}", i + 1, d.name));
        }
        ui.separator();
        self.builtins(ui, track);
        self.hosted(ui, track);
    }
    pub(super) fn builtins(&mut self, ui: &mut Ui, track: u32) {
        ui.strong("Built in");
        ui.horizontal_wrapped(|ui| {
            for (name, id) in
                [("EQ", "eq"), ("Stereo width", "utility"), ("Multiband", "multiband"), ("Limiter", "limiter")]
            {
                if button(ui, name).clicked() {
                    self.insert = Some(("device.add", json!({"track":track,"id":id})));
                }
            }
        });
        ui.label(&self.notice);
        ui.separator();
    }
    pub(super) fn hosted(&mut self, ui: &mut Ui, track: u32) {
        ui.strong("Installed effects");
        text_input(
            ui,
            egui::TextEdit::singleline(&mut self.filter).hint_text("Search scanned effects").char_limit(128),
        );
        let query = self.filter.to_lowercase();
        egui::ScrollArea::vertical().id_salt("master-effects").show(ui, |ui| {
            let mut found = false;
            for (name, spec) in self.effects.iter().filter(|(n, _)| n.to_lowercase().contains(&query)) {
                found = true;
                ui.push_id(spec, |ui| {
                    let (id, rect) = ui.allocate_space(egui::vec2(ui.available_width(), HEIGHT));
                    let insert = widgets::button_with_id(ui, ui.painter(), rect, id, name, name, false)
                        .on_hover_text(format!("{name}\n{spec}"));
                    show_focus(ui, &insert);
                    if insert.clicked() {
                        self.insert = Some(("device.addPlugin", json!({"track":track,"plugin":spec})));
                    }
                });
            }
            if !found {
                ui.label("No matches. Check plug-in settings or clear the search.");
            }
        });
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preview_stems_fit_and_can_be_cleared_without_fetching_files() {
        use egui_kittest::{
            Harness,
            kittest::{NodeT, Queryable},
        };
        let mut studio = Studio::default();
        studio.preview_stems();
        let mut h = Harness::builder()
            .allow_missing_glyphs()
            .with_size(egui::vec2(310., 680.))
            .build_ui_state(|ui, studio: &mut Studio| studio.stems(ui), studio);
        h.run();
        assert!(h.state().pending.is_none());
        let rows = &h.state().takes[&h.state().active];
        assert_eq!(rows.len(), 12);
        for (selected, item) in rows {
            assert!(*selected);
            assert!(h.get_by_label(&item.name).rect().right() <= 310.);
        }
        h.get_by_label("None").click();
        h.run();
        assert!(h.get_by_label("Add to arrangement").accesskit_node().is_disabled());
        assert!(h.state().add.is_none());
    }

    #[test]
    fn add_only_checked_files_from_the_active_take() {
        use egui_kittest::{Harness, kittest::Queryable};
        let mut studio = Studio::default();
        let path = std::env::temp_dir().join("drums.wav");
        let other = std::env::temp_dir().join("bass.wav");
        let take = "Long title ".repeat(20);
        studio.receive(&json!({"ok":true,"files":[
            {"take":take,"path":path},{"take":take,"path":other},{"take":"B","path":other}
        ],"select":take}));
        let mut h = Harness::builder()
            .allow_missing_glyphs()
            .with_size(egui::vec2(246., 540.))
            .build_ui_state(|ui, studio: &mut Studio| studio.stems(ui), studio);
        h.run();
        assert!(h.get_by_label("Add to arrangement").rect().right() <= 246.);
        h.get_by_label("All").click();
        h.run();
        h.get_by_label("bass.wav").click();
        h.run();
        h.get_by_label("Add to arrangement").click();
        h.run();
        assert_eq!(h.state().add, Some(vec![super::super::drop::system_file(&path).unwrap()]));
        assert!(h.state().takes[&take].iter().all(|row| !row.0));
    }

    #[test]
    fn separate_takes_and_filter_effects() {
        let mut st = Studio::default();
        let path = std::env::temp_dir().join("drums.wav");
        st.receive(&json!({"ok":true,"files":[{"take":"a","path":path},{"take":"b","path":path},{"take":"a","path":"bad.wav"}]}));
        assert_eq!(st.takes.len(), 2);
        assert_eq!(st.takes["a"].len(), 1);
        assert!(!st.takes["b"][0].0);
        st.plugins(Some(json!({"plugins":[{"enabled":false,"type":"effect","name":"x","spec":"a"},{"enabled":true,"type":"effect","name":"y","spec":"b"},{"enabled":true,"type":"instrument","name":"z","spec":"c"}]})));
        assert_eq!(st.effects, vec![("y".to_string(), "b".to_string())]);
    }
}
