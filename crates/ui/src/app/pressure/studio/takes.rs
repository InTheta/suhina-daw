// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Local take selection and cue requests. The library worker probes files, and the
//! importer rechecks the exact file version before adding any tracks.
use super::*;

mod browser;
mod remote;
pub(super) use browser::Library;

const MAX_STEMS: usize = 16;

#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) struct Take {
    full_mix: bool,
    name: String,
}

pub(super) struct TakeFile {
    item: Option<BrowserItem>,
    pub(super) path: Option<PathBuf>,
    pub(super) name: String,
    selected: bool,
    stamp: Option<(u64, SystemTime)>,
    detail: String,
    seconds: f64,
    metadata: Value,
    pub(super) unavailable: Option<String>,
}

fn stamp(row: &Value) -> Option<(u64, SystemTime)> {
    let bytes = row["bytes"].as_u64().filter(|b| *b > 0)?;
    let seconds = row["modified_secs"].as_u64()?;
    let nanos = row["modified_nanos"].as_u64().filter(|n| *n < 1_000_000_000)?;
    let modified = SystemTime::UNIX_EPOCH.checked_add(Duration::new(seconds, nanos as u32))?;
    Some((bytes, modified))
}

impl TakeFile {
    fn read(row: &Value) -> Option<(Take, Self)> {
        let name = row["take"].as_str()?.trim();
        if name.is_empty() {
            return None;
        }
        let full_mix = row["full_mix"].as_bool().unwrap_or(true);
        let take = Take { name: name.into(), full_mix };
        let item = row["path"].as_str().and_then(song_file);
        let path = item.as_ref().and_then(BrowserItem::path);
        let missing = row["missing"] == true;
        let name = match &item {
            Some(item) => item.name.clone(),
            None if missing || row["error"].is_string() => row["name"].as_str().unwrap_or("Unknown file").into(),
            _ => return None,
        };
        let source = row["source"].as_str().unwrap_or("Unknown source");
        let codec = row["codec"].as_str().unwrap_or("Unknown codec");
        let rate = row["sample_rate"].as_u64().unwrap_or_default();
        let seconds = row["duration_seconds"].as_f64().unwrap_or_default();
        let stamp = stamp(row);
        let unavailable = if missing {
            Some("Missing file".into())
        } else if let Some(error) = row["error"].as_str().filter(|e| !e.is_empty()) {
            Some(error.chars().take(180).collect())
        } else if stamp.is_none()
            || path.is_none()
            || rate == 0
            || seconds <= 0.
            || !row["codec"].is_string()
            || !row["full_mix"].is_boolean()
        {
            Some("Incomplete file details. Refresh the library.".into())
        } else {
            None
        };
        let estimate = if row["duration_estimated"] == true { "≈" } else { "" };
        let detail = match &unavailable {
            Some(error) => format!("{source} · {error}"),
            None => format!("{source} · {codec} · {rate} Hz · {estimate}{seconds:.2} s"),
        };
        let metadata = json!({"source":row["source"],"codec":row["codec"],"sample_rate":row["sample_rate"],"duration_estimated":row["duration_estimated"],"missing":row["missing"]});
        Some((take, Self { item, path, name, selected: false, stamp, detail, seconds, metadata, unavailable }))
    }

    fn draw(&self, ui: &mut Ui, cueing: Option<&PathBuf>, cue: &mut Option<Option<PathBuf>>, busy: bool) -> bool {
        let playing = self.path.is_some() && self.path.as_ref() == cueing;
        let reason = self.unavailable.as_deref().or(busy.then_some("Refresh in progress"));
        ui.horizontal(|ui| {
            let width = (ui.available_width() - 34. - ui.spacing().item_spacing.x).max(24.);
            let (id, rect) = ui.allocate_space(egui::vec2(width, HEIGHT));
            let (short, _) = middle_cut(ui.painter(), &self.name, &theme::ui_font(theme::TEXT_SMALL), width - 19.);
            let cell = widgets::cell(ui, rect, reason.is_none());
            let select = widgets::check_box_named(&cell, cell.painter(), rect, id, (&short, &self.name), self.selected)
                .on_hover_text(&self.name)
                .on_disabled_hover_text(reason.unwrap_or_default());
            show_focus(ui, &select);

            let (_, rect) = ui.allocate_space(egui::vec2(34., HEIGHT));
            let cell = widgets::cell(ui, rect, playing || (reason.is_none() && self.path.is_some()));
            let action = if playing { "Stop" } else { "Play" };
            let label = format!("{action} {}", self.name);
            let button = widgets::button_area(&cell, rect, ui.scope_id().with("stem-cue"), &label)
                .on_hover_text(format!("{label} · Preview only"))
                .on_disabled_hover_text(reason.unwrap_or("No local audio"));
            let style = BUTTON.attribute("kind", "preview").response(&button).enter();
            let ink = widgets::hover_face(&cell, cell.painter(), rect, &style, &button, playing, 5.);
            let mid = rect.center();
            if playing {
                cell.painter().rect_filled(egui::Rect::from_center_size(mid, egui::vec2(9., 9.)), 1., ink);
            } else {
                cell.painter().add(egui::Shape::convex_polygon(
                    vec![mid + egui::vec2(-3., -5.), mid + egui::vec2(5., 0.), mid + egui::vec2(-3., 5.)],
                    ink,
                    egui::Stroke::NONE,
                ));
            }
            drop(style);
            show_focus(ui, &button);
            if button.clicked() {
                *cue = Some(if playing { None } else { self.path.clone() });
            }
            select.clicked()
        })
        .inner
    }
}

fn toggle(rows: &mut [TakeFile], index: usize, single: bool) {
    let Some(row) = rows.get(index) else { return };
    if row.unavailable.is_some() {
        return;
    }
    let selected = !row.selected;
    if single {
        for file in rows.iter_mut() {
            file.selected = false;
        }
    }
    if let Some(row) = rows.get_mut(index) {
        row.selected = selected;
    }
}

fn check_selection(rows: &[TakeFile], single: bool) -> Result<usize, &'static str> {
    let count = rows.iter().filter(|r| r.selected).count();
    if count == 0 {
        return Err("Select at least one available file");
    }
    if single && count != 1 {
        return Err("Choose only one full mix");
    }
    if count > MAX_STEMS {
        return Err("Select up to 16 stems at once");
    }
    if rows.iter().any(|r| r.selected && (r.unavailable.is_some() || r.item.is_none() || r.stamp.is_none())) {
        return Err("Selected audio is unavailable. Refresh the library.");
    }
    Ok(count)
}

fn import(rows: &[TakeFile], single: bool) -> Result<TakeImport, &'static str> {
    let count = check_selection(rows, single)?;
    let mut items = Vec::with_capacity(count);
    let mut versions = Vec::with_capacity(count);
    for row in rows.iter().filter(|r| r.selected) {
        let (Some(item), Some(version), None) = (&row.item, row.stamp, &row.unavailable) else {
            return Err("Selected audio is unavailable. Refresh the library.");
        };
        items.push(item.clone());
        versions.push(version);
    }
    Ok((items, versions))
}

impl Studio {
    pub(in crate::app) fn set_destination(&mut self, target: Option<(u32, u64)>, name: &str) {
        if self.destination != target || self.destination_name != name {
            self.jobs = Default::default();
            self.library = Default::default();
            self.prompt.clear();
            self.confirmed = false;
            if self.pending.take().is_some() {
                self.loaded = false;
            }
            self.status.clear();
            self.take_review = None;
            self.stop_cue();
            self.take_import = None;
            for file in self.takes.values_mut().flatten() {
                if file.item.is_some() {
                    file.selected = false;
                }
            }
            self.destination = target;
        }
        if self.destination_name != name {
            self.destination_name = name.into();
        }
    }

    pub(super) fn stop_cue(&mut self) {
        if self.cueing.is_some() || self.cue.as_ref().is_some_and(Option::is_some) {
            self.cue = Some(None);
        }
    }

    pub(super) fn load_takes(&mut self, rows: &[Value], select: Option<&str>) {
        self.stop_cue();
        self.waves = waves::Waves::default();
        self.take_review = None;
        if select.is_some() {
            self.library = Default::default();
        }
        self.revision = self.revision.wrapping_add(1);
        self.takes.clear();
        let mut seen = std::collections::HashSet::new();
        for (take, file) in rows.iter().take(2048).filter_map(TakeFile::read) {
            if let Some(item) = &file.item
                && !seen.insert((take.clone(), item.key.clone()))
            {
                continue;
            }
            self.takes.entry(take).or_default().push(file);
        }
        if let Some(name) = select
            && let Some(take) = self.takes.keys().find(|t| t.name == name)
        {
            self.active = take.clone();
            self.page = Page::Stems;
        }
        if !self.takes.contains_key(&self.active) {
            self.active = self.takes.keys().next().cloned().unwrap_or_default();
        }
    }

    fn select_take(&mut self, take: Take) {
        if self.active == take {
            return;
        }
        self.stop_cue();
        if let Some(rows) = self.takes.get_mut(&self.active) {
            for row in rows {
                row.selected = false;
            }
        }
        self.take_review = None;
        self.waves = waves::Waves::default();
        self.active = take;
    }

    pub(in crate::app::pressure) fn preview_stems(&mut self) {
        self.take_preview = true;
        self.loaded = true;
        self.active = Take {
            full_mix: false,
            name: "Crossing the Meridian / Extended instrumental session / Alternate take 03".into(),
        };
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
        .map(|(i, part)| TakeFile {
            item: None,
            path: None,
            name: format!("{:02} {part} - {}.wav", i + 1, self.active.name.replace(" / ", " - ")),
            selected: true,
            seconds: 192.,
            metadata: Value::Null,
            stamp: None,
            detail: "Preview · WAV · 48000 Hz · 192.00 s".into(),
            unavailable: Some("Preview fixture · no audio file".into()),
        })
        .collect();
        self.takes = BTreeMap::from([(self.active.clone(), rows)]);
    }

    pub(in crate::app::pressure) fn stems(&mut self, ui: &mut Ui) {
        if !self.browse_audio(ui) {
            return;
        }
        ui.separator();
        let Some(rows) = self.takes.get_mut(&self.active) else { return };
        ui.add(egui::Label::new(egui::RichText::new(&self.active.name).strong()).truncate())
            .on_hover_text(&self.active.name);
        if self.active.full_mix {
            ui.small("Full mixes · Choose one file only");
        }
        let target = self.destination.map_or_else(
            || "No destination project".into(),
            |(tab, _)| format!("Tab {tab} · {}", self.destination_name),
        );
        ui.add(egui::Label::new(&target).truncate()).on_hover_text(&target);
        ui.small("Bar 1 (beat 0) · One track per file · Warp off");
        let busy = self.pending.is_some();
        ui.horizontal_wrapped(|ui| {
            for (label, on) in [("All", true), ("None", false)] {
                if on && self.active.full_mix {
                    continue;
                }
                let select = button(ui, label);
                show_focus(ui, &select);
                if select.clicked() {
                    self.take_review = None;
                    for row in rows.iter_mut() {
                        row.selected = on && row.unavailable.is_none();
                    }
                }
            }
            let n = rows.iter().filter(|row| row.selected).count();
            ui.label(format!("{n} selected"));
            let batch = if busy {
                Err("Request in progress")
            } else if self.destination.is_none() {
                Err("Open a project first")
            } else {
                check_selection(rows, self.active.full_mix)
            };
            if Action::Add
                .draw(ui, batch.is_ok())
                .on_disabled_hover_text(batch.as_ref().err().copied().unwrap_or_default())
                .clicked()
                && batch.is_ok()
                && let Ok(batch) = import(rows, self.active.full_mix)
            {
                self.take_review = None;
                self.take_import = Some(batch);
                self.cue = Some(None);
                for file in rows.iter_mut() {
                    file.selected = false;
                }
            }
        });
        if rows.iter().filter(|row| row.selected).count() > MAX_STEMS {
            ui.small("Select up to 16 stems at once.");
        }
        ui.small("Click or drag a waveform to listen · Select files with the checkboxes");
        self.waves.update(ui, rows.iter().filter(|r| r.unavailable.is_none()).filter_map(|r| r.path.as_ref()));
        let mut clicked = None;
        egui::ScrollArea::vertical().id_salt(("stem-files", &self.active)).show(ui, |ui| {
            for (index, row) in rows.iter().enumerate() {
                ui.push_id(index, |ui| {
                    let playing = row.path.is_some() && row.path == self.cueing;
                    let tint = match index % 4 {
                        0 => egui::Color32::from_rgb(118, 216, 199),
                        1 => egui::Color32::from_rgb(148, 168, 255),
                        2 => egui::Color32::from_rgb(238, 177, 117),
                        _ => egui::Color32::from_rgb(202, 153, 246),
                    };
                    let fill = if playing { tint.gamma_multiply(0.16) } else { ui.visuals().faint_bg_color };
                    egui::Frame::new()
                        .inner_margin(6)
                        .corner_radius(6)
                        .fill(fill)
                        .stroke(egui::Stroke::new(
                            1.,
                            if playing { tint } else { ui.visuals().widgets.noninteractive.bg_stroke.color },
                        ))
                        .show(ui, |ui| {
                            ui.spacing_mut().item_spacing.y = 3.;
                            if row.draw(ui, self.cueing.as_ref(), &mut self.cue, busy) {
                                clicked = Some(index);
                            }
                            let detail = if playing {
                                egui::RichText::new(format!(
                                    "Listening   {}  /  {}",
                                    waves::clock(self.cue_seconds),
                                    waves::clock(row.seconds)
                                ))
                                .color(tint)
                            } else {
                                egui::RichText::new(&row.detail)
                            };
                            ui.add(egui::Label::new(detail.small()).truncate()).on_hover_text(&row.detail);
                            if row.unavailable.is_none() || self.take_preview {
                                let path = row.path.as_deref();
                                if let Some(offset) = self.waves.strip(
                                    ui,
                                    path,
                                    row.seconds,
                                    playing.then_some(self.cue_seconds),
                                    tint,
                                    self.take_preview,
                                ) && !busy
                                    && let Some(path) = path
                                {
                                    self.seek_from = offset;
                                    self.cue = Some(Some(path.to_owned()));
                                }
                            }
                        });
                });
            }
        });
        if let Some(index) = clicked {
            self.take_review = None;
            toggle(rows, index, self.active.full_mix);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::{
        Harness,
        kittest::{NodeT, Queryable},
    };

    pub(super) fn audio(take: &str, file: &str, full_mix: bool) -> Value {
        json!({"take":take,"path":std::env::temp_dir().join(file),"full_mix":full_mix,
            "source":"Suno","codec":"WAV","duration_seconds":188.5,"sample_rate":48000,
            "bytes":4567,"modified_secs":91,"modified_nanos":500,"missing":false})
    }

    pub(super) fn staged(files: Vec<Value>) -> Studio {
        let mut s = Studio::default();
        s.set_destination(Some((7, 80)), "Studio project");
        s.receive(&json!({"ok":true,"files":files}));
        s
    }

    #[test]
    fn preview_stems_fit_and_can_be_cleared_without_fetching_files() {
        let mut studio = Studio::default();
        studio.preview_stems();
        studio.set_destination(Some((1, 1)), "Preview");
        let mut h = Harness::builder()
            .allow_missing_glyphs()
            .with_size(egui::vec2(310., 1120.))
            .build_ui_state(|ui, s: &mut Studio| s.stems(ui), studio);
        h.run();
        assert!(h.state().pending.is_none());
        let rows = &h.state().takes[&h.state().active];
        assert_eq!(rows.len(), 12);
        for row in rows {
            assert!(row.selected);
            assert!(h.get_by_label(&row.name).rect().right() <= 310.);
        }
        assert!(h.get_by_label("Add to arrangement").accesskit_node().is_disabled());
        h.get_by_label("None").click();
        h.run();
        h.get_by_label("0 selected");
        assert!(h.state().take_import.is_none());
    }

    #[test]
    fn add_only_checked_files_from_the_active_take() {
        let take = "Long title ".repeat(20);
        let studio = staged(vec![
            audio(&take, "drums.wav", false),
            audio(&take, "bass.wav", false),
            audio("Z", "bass.wav", false),
            json!({"take":take,"path":null,"name":"Voice","missing":true,
                "full_mix":false,"source":"Suno"}),
        ]);
        let mut h = Harness::builder()
            .allow_missing_glyphs()
            .with_size(egui::vec2(246., 660.))
            .build_ui_state(|ui, s: &mut Studio| s.stems(ui), studio);
        h.run();
        assert!(h.get_by_label("Add to arrangement").rect().right() <= 246.);
        assert!(h.get_by_label("Play Voice").accesskit_node().is_disabled());
        h.get_by_label("Suno · Missing file");
        h.get_by_label("All").click();
        h.run();
        h.get_by_label("2 selected");
        h.get_by_label("bass.wav").click();
        h.run();
        h.get_by_label("Add to arrangement").click();
        h.run();
        let (items, versions) = h.state().take_import.as_ref().unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].path(), Some(std::env::temp_dir().join("drums.wav")));
        assert_eq!(versions, &[(4567, SystemTime::UNIX_EPOCH + Duration::new(91, 500))]);
        assert!(h.state().takes[&h.state().active].iter().all(|r| !r.selected));
        assert!(h.state().add.is_none());
    }

    #[test]
    fn local_picker_and_track_filters_are_reachable_in_a_narrow_panel() {
        let studio = staged(vec![audio("A", "kick.wav", false), audio("B", "song.wav", true)]);
        let mut h = Harness::builder()
            .allow_missing_glyphs()
            .with_size(egui::vec2(260., 700.))
            .build_ui_state(|ui, s: &mut Studio| s.stems(ui), studio);
        h.run();
        h.get_by_label("Load stems…").click();
        h.run();
        assert_eq!(h.state_mut().library.picker.take(), Some(true));
        h.get_by_label("Load tracks…").click();
        h.run();
        assert_eq!(h.state_mut().library.picker.take(), Some(false));
        h.get_by_label("Full tracks").click();
        h.run();
        assert!(h.query_by_label("Play kick.wav").is_none());
        h.get_by_label("Suno · Track   B").click();
        h.run();
        assert!(h.state().active.full_mix);
        assert!(h.state().take_import.is_none());
        assert!(h.get_by_label("Play song.wav").rect().right() <= 260.);
    }

    #[test]
    fn play_and_stop_only_request_a_cue_and_never_import() {
        let studio = staged(vec![audio("A", "drums.wav", false)]);
        let mut h = Harness::builder()
            .allow_missing_glyphs()
            .with_size(egui::vec2(310., 560.))
            .build_ui_state(|ui, s: &mut Studio| s.stems(ui), studio);
        h.run();
        h.get_by_label("Suno · WAV · 48000 Hz · 188.50 s");
        h.get_by_label("Tab 7 · Studio project");
        h.get_by_label("Play drums.wav").click();
        h.run();
        let path = std::env::temp_dir().join("drums.wav");
        assert_eq!(h.state_mut().cue.take(), Some(Some(path.clone())));
        h.state_mut().cueing = Some(path);
        h.run();
        h.get_by_label("Stop drums.wav").click();
        h.run();
        assert_eq!(h.state().cue, Some(None));
        assert!(h.state().take_import.is_none());
    }

    #[test]
    fn full_mix_is_exclusive_and_shares_no_selection_with_the_stems() {
        let mut s =
            staged(vec![audio("A", "mix.wav", true), audio("A", "mix2.wav", true), audio("A", "bass.wav", false)]);
        assert_eq!(s.takes.len(), 2);
        assert!(!s.active.full_mix);
        s.cueing = Some(std::env::temp_dir().join("bass.wav"));
        s.select_take(Take { name: "A".into(), full_mix: true });
        assert_eq!(s.cue.take(), Some(None));
        let rows = s.takes.get_mut(&s.active).unwrap();
        toggle(rows, 0, true);
        toggle(rows, 1, true);
        assert!(!rows[0].selected && rows[1].selected);
        s.take_import = Some(import(rows, true).unwrap());
        rows[0].selected = true;
        assert!(import(rows, true).is_err());
        s.set_destination(Some((7, 81)), "Studio project");
        assert!(s.take_import.is_none());
        assert!(s.takes.values().flatten().all(|r| !r.selected));
        assert_eq!(s.cue, Some(None));
    }

    #[test]
    fn malformed_versions_and_excess_files_block_an_entire_batch() {
        let mut s = staged((0..17).map(|i| audio("A", &format!("file{i}.wav"), false)).collect());
        let rows = s.takes.get_mut(&s.active).unwrap();
        for r in rows.iter_mut() {
            r.selected = true;
        }
        assert!(import(rows, false).is_err());
        rows.pop();
        assert!(import(rows, false).is_ok());
        rows[0].stamp = None;
        assert!(import(rows, false).is_err());
        let mut invalid = audio("A", "file.wav", false);
        invalid["modified_nanos"] = json!(1_000_000_000);
        assert!(stamp(&invalid).is_none());
    }

    #[test]
    fn separate_takes_and_filter_effects() {
        let mut st = staged(vec![
            audio("a", "drums.wav", false),
            audio("b", "drums.wav", false),
            json!({"take":"a","path":"bad.wav"}),
        ]);
        assert_eq!(st.takes.len(), 2);
        assert!(st.takes.values().all(|rows| rows.len() == 1 && !rows[0].selected));
        st.plugins(Some(json!({"plugins":[{"enabled":false,"type":"effect","name":"x","spec":"a"},{"enabled":true,"type":"effect","name":"y","spec":"b"},{"enabled":true,"type":"instrument","name":"z","spec":"c"}]})));
        assert_eq!(st.effects, vec![("y".to_string(), "b".to_string())]);
    }
}
