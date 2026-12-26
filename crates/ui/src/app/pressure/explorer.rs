// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Adapters for Studio's inventory and provider worker. The ordinary Browser owns
//! row rendering, selection, preview decoding, scrubbing and project drag.
use super::{Context, Duration, Instant, Value, json, song_file, studio::Studio};
use crate::App;
use crate::browser::{BrowserState, Place, ResultsMode, Row, StudioRows};
use crate::interaction::drop::{BrowserItem, ItemKind};
use std::collections::{HashMap, HashSet};

#[derive(Default)]
pub(in crate::app) struct Explorer {
    target: Option<(u32, u64)>,
    shown: Option<&'static str>,
    query: String,
    revision: u64,
    awaiting: Option<Value>,
    remote: Remote,
    search_at: Option<Instant>,
    files: HashMap<String, (String, String)>,
    selection: Vec<String>,
    loaded: bool,
    local_pending: bool,
}

#[derive(Default)]
struct Remote {
    location: String,
    folder: String,
    query: String,
    songs: Vec<Value>,
    cursor: Value,
    message: String,
    audio: String,
    group: String,
    failed: bool,
}

impl Remote {
    fn location(&self) -> &str {
        if self.location.is_empty() { "songs" } else { &self.location }
    }
    fn request(&self, next: bool) -> Value {
        let mut p = if self.group.is_empty() {
            json!({"action":"search","source":self.location(),"query":self.query})
        } else {
            json!({"action":"stems","audio_id":self.audio,"group_id":self.group})
        };
        if !self.folder.is_empty() {
            p["folder_id"] = json!(self.folder);
        }
        if next {
            p["cursor"] = self.cursor.clone();
        }
        p
    }
    // A previous query may finish after a new query or folder was chosen and
    // hidden. Compare the request even when the source is no longer visible.
    fn matches(&self, request: &Value) -> bool {
        self.request(!request["cursor"].is_null()) == *request
    }

    fn receive(&mut self, reply: &Value) {
        let request = &reply["request"];
        let append = !request["cursor"].is_null();
        if !append {
            self.songs.clear();
            self.cursor = Value::Null;
        }
        self.failed = reply["ok"] != true;
        if self.failed {
            self.message = reply["message"]
                .as_str()
                .or(reply["error"].as_str())
                .unwrap_or("Library unavailable. Refresh to retry.")
                .chars()
                .take(180)
                .collect();
            return;
        }
        let mut ids: HashSet<_> = self.songs.iter().map(|v| v["id"].clone()).collect();
        for song in reply["songs"].as_array().into_iter().flatten() {
            if self.songs.len() >= 2048 {
                break;
            }
            if song["id"].as_str().is_some_and(|s| !s.is_empty()) && ids.insert(song["id"].clone()) {
                self.songs.push(song.clone());
            }
        }
        self.cursor = reply["next_cursor"].clone();
        if self.cursor == request["cursor"] || self.songs.len() >= 2048 {
            self.cursor = Value::Null;
        }
        self.message = if self.songs.len() >= 2048 {
            "Showing 2048 results. Narrow your search.".into()
        } else {
            reply["message"].as_str().unwrap_or("Right-click a song for options").chars().take(180).collect()
        };
    }

    fn render(&self, view: &mut StudioRows) {
        view.location = if self.group.is_empty() { self.location().to_owned() } else { "stems".into() };
        view.more = !self.cursor.is_null();
        view.message = self.message.clone();
        let folder = matches!(self.location(), "workspaces" | "playlists" | "albums");
        // Pages may overlap or contain distinct IDs with the same short suffix.
        let mut seen = HashSet::new();
        let mut collisions = HashSet::new();
        for label in self.songs.iter().filter_map(|s| s["display_name"].as_str()) {
            if !seen.insert(label) {
                collisions.insert(label);
            }
        }
        for song in &self.songs {
            let Some(id) = song["id"].as_str() else { continue };
            let title = song["title"].as_str().unwrap_or("Untitled");
            if !self.group.is_empty() && !title.to_lowercase().contains(&self.query.to_lowercase()) {
                continue;
            }
            let ready = song["path"].as_str().and_then(song_file);
            let status = match song["status"].as_str() {
                _ if folder => "Open",
                _ if ready.is_some() => "Ready",
                _ if song["can_use"] == false => "Unavailable",
                Some("failed" | "error" | "unavailable") => "Unavailable",
                Some("processing" | "queued" | "pending" | "generating") => "Preparing",
                _ => "Remote",
            };
            let mut item = ready.unwrap_or_else(|| heading(format!("studio:suno:{id}"), title));
            item.name = match song["display_name"].as_str() {
                Some(label) if collisions.contains(label) => format!("{title} · {id}"),
                Some(label) => label.into(),
                None => title.into(),
            };
            if folder {
                view.folders.insert(item.key.clone(), id.into());
            } else {
                view.songs.insert(item.key.clone(), id.into());
                if let Some(group) = song["group_ids"].get(0).and_then(Value::as_str) {
                    view.groups.insert(item.key.clone(), group.into());
                }
                if !self.group.is_empty() && item.kind == ItemKind::Sample {
                    view.stems.insert(item.key.clone(), format!("{}:{}", self.group, song["take"]));
                }
            }
            view.entries.push(row(item, 0, false, status));
        }
    }
}

fn heading(key: String, title: &str) -> BrowserItem {
    BrowserItem { key, name: title.into(), kind: ItemKind::Heading, plugin: false }
}
fn row(item: BrowserItem, depth: usize, opens: bool, status: &str) -> Row {
    Row { item, depth, opens, open: false, context: Some(status.into()), columns: None, node: None }
}

impl Explorer {
    fn rebuild(&mut self, state: &mut BrowserState, studio: &Studio) {
        let view = &mut state.studio;
        view.entries.clear();
        view.songs.clear();
        view.groups.clear();
        view.folders.clear();
        view.stems.clear();
        view.more = false;
        self.files.clear();
        if self.shown == Some("suno") {
            self.remote.render(view);
            if self.awaiting.is_some() || self.search_at.is_some() {
                view.message = "Searching Suno…".into();
            }
        } else {
            let query = self.query.trim().to_lowercase();
            let mut last = String::new();
            let mut header = None;
            let mut count = 0;
            for (take, file, name, mix, source, filename, available) in studio.browser_files() {
                if (self.shown == Some("lyria") && source != "Lyria")
                    || (self.shown == Some("collections") && source != "Local")
                {
                    continue;
                }
                if !query.is_empty()
                    && !name.to_lowercase().contains(&query)
                    && !filename.to_lowercase().contains(&query)
                {
                    continue;
                }
                let group = format!("studio:take:{take}");
                if take != last {
                    let kind = if mix { "Full mix" } else { "Stems" };
                    if !query.is_empty() || source.is_empty() {
                        state.open.insert(group.clone());
                    }
                    header = Some(view.entries.len());
                    view.entries.push(row(heading(group, &name), 0, true, kind));
                    last = take.clone();
                    count += 1;
                }
                let ready = available.is_some();
                let item = available.unwrap_or_else(|| heading(format!("studio:missing:{file}"), &filename));
                if ready {
                    self.files.insert(item.key.clone(), (take.clone(), file));
                    if !mix {
                        view.stems.insert(item.key.clone(), take);
                    }
                } else if let Some(parent) = header.and_then(|i| view.entries.get_mut(i)) {
                    parent.context = Some(if mix { "Missing" } else { "Partial" }.into());
                }
                view.entries.push(row(item, 1, false, if ready { &source } else { "Unavailable" }));
            }
            view.message = if studio.browser_pending() {
                "Reading local audio…".into()
            } else if count == 0 && !studio.browser_message().is_empty() {
                studio.browser_message().chars().take(160).collect()
            } else {
                format!("{count} {} · Ctrl-click to select stems", if count == 1 { "take" } else { "takes" })
            };
        }
        if view.entries.is_empty() && !state.selected.is_empty() && self.awaiting.is_none() && !studio.browser_pending()
        {
            state.select(Vec::new());
        }
        state.invalidate_studio_rows();
    }

    fn submit(&mut self, studio: &mut Studio, ctx: &Context, next: bool) -> Result<(), String> {
        if next && self.remote.cursor.is_null() {
            return Err("No next page".into());
        }
        let p = self.remote.request(next);
        studio.generation("studio.generationLibrary", &p, ctx)?;
        self.awaiting = Some(p);
        self.search_at = None;
        Ok(())
    }

    fn sync_selection(&mut self, state: &BrowserState, studio: &mut Studio) -> Result<(), String> {
        if self.selection.iter().eq(state.selected.iter().map(|i| &i.key)) {
            return Ok(());
        }
        if state.selected.is_empty() && self.selection.iter().any(|key| self.files.contains_key(key)) {
            studio.take_command("studio.select", &json!({"files":[]}))?;
        }
        self.selection = state.selected.iter().map(|i| i.key.clone()).collect();
        let mut rows = self.selection.iter().filter_map(|k| self.files.get(k));
        let Some((take, file)) = rows.next() else { return Ok(()) };
        let files: Vec<_> = std::iter::once(file).chain(rows.filter(|(t, _)| t == take).map(|(_, id)| id)).collect();
        studio.take_command("studio.take", &json!({"take":take}))?;
        studio.take_command("studio.select", &json!({"files":files}))?;
        Ok(())
    }
}

impl App {
    /// Project-checked Studio commands and the Browser share file IDs. Reflect
    /// the selection without re-dispatching a command or restarting a preview.
    pub(in crate::app) fn reflect_studio_selection(&mut self, reply: &Value) {
        if !self.studio_browser_visible()
            || self.browser.studio_source() == Some("suno")
            || self.engineer.explorer.target != self.studio_target()
            || self.engineer.studio.browser_pending()
        {
            return;
        }
        let Some(take) = reply["take"].as_str() else { return };
        let Some(selected) = reply["selected"].as_array() else { return };
        let e = &mut self.engineer.explorer;
        let state = &mut self.browser;
        let group = format!("studio:take:{take}");
        state.open.insert(group.clone());
        state.invalidate_studio_rows();
        let items: Vec<_> = state
            .studio
            .entries
            .iter()
            .filter(|r| {
                e.files.get(&r.item.key).is_some_and(|(parent, id)| {
                    parent == take && selected.iter().any(|v| v.as_str() == Some(id.as_str()))
                })
            })
            .map(|r| r.item.clone())
            .collect();
        e.selection = items.iter().map(|item| item.key.clone()).collect();
        state.select(items);
        state.selection_changed = false;
        if state.refresh_rows(&mut self.projects).is_ok() {
            let key = e.selection.first().unwrap_or(&group);
            if let Some(i) = state.rows().iter().position(|r| r.item.key == *key) {
                state.scroll = i as f32 * crate::kit::theme::BROWSER_ROW;
            }
        }
    }

    pub(in crate::app) fn studio_browser_visible(&self) -> bool {
        self.settings.browser_open && self.browser.studio_source().is_some()
    }

    pub(in crate::app) fn placement_panel(&mut self, ui: &mut egui::Ui, area: egui::Rect, inside: &mut egui::Rect) {
        if !self.engineer.studio_enabled
            || !matches!(self.browser.studio_source(), Some("takes" | "lyria" | "collections"))
            || self.engineer.studio.has_staged_files()
            || self.engineer.explorer.target != self.studio_target()
            || !self.engineer.studio.matches_selection(&self.browser.selected)
        {
            return;
        }
        let Some(session) = self.projects.active().and_then(|id| self.projects.get(id)) else { return };
        let mut region = *inside;
        let height = if region.width() < 270. { 139. } else { 110. };
        region.max.y = region.min.y + f32::min(height, region.height().max(0.) * 0.4);
        let mut add = false;
        let studio = &mut self.engineer.studio;
        ui.scope_builder(egui::UiBuilder::new().max_rect(region), |ui| {
            ui.shrink_clip_rect(area.intersect(region));
            egui::ScrollArea::vertical().id_salt("arrange-stems").show(ui, |ui| {
                add = studio.place_selection(ui, session, self.pending_drop.is_none());
            });
        });
        inside.min.y = region.bottom();
        if add {
            let params = studio
                .take_command("studio.state", &json!({}))
                .map(|state| json!({"review":state["review"],"start":studio.insert_beat}));
            match params.and_then(|params| studio.take_command("studio.import", &params)) {
                Ok(_) => {
                    self.browser.select(Vec::new());
                    self.browser.stop_preview = true;
                }
                Err(error) => self.browser.studio.message = error,
            }
        }
    }

    pub(in crate::app) fn prepare_explorer(&mut self, ctx: &Context) {
        self.browser.studio.enabled = self.engineer.studio_enabled;
        if !self.engineer.studio_enabled {
            return;
        }
        let target = self.studio_target();
        let e = &mut self.engineer.explorer;
        let state = &mut self.browser;
        let studio = &mut self.engineer.studio;
        if e.target != target {
            *e = Explorer { target, ..Default::default() };
            state.studio.saved.retain(|source, _| source.is_none());
            if state.studio_source().is_some() {
                state.select(Vec::new());
                state.studio.focus = None;
                state.studio.action = None;
                state.drag = None;
                state.stop_preview = true;
                state.search.clear();
                if state.studio_source() == Some("suno") {
                    e.remote.message = "Refresh to load this project's library".into();
                }
            }
        }
        state.switch_source();
        let shown = state.studio_source();
        let changed = e.shown != shown;
        e.shown = shown;
        if shown != Some("suno") {
            e.search_at = None;
        }
        let mut dirty = changed;
        if let Some(reply) = studio.take_library_update() {
            let wanted = e.awaiting.take();
            let request = &reply["request"];
            if wanted.as_ref() == Some(request) {
                if e.remote.matches(request)
                    && e.search_at.is_none()
                    && (shown != Some("suno") || e.remote.query == state.search)
                {
                    e.remote.receive(&reply);
                }
            } else if wanted.is_none() && shown == Some("suno") && e.search_at.is_none() {
                e.remote = Remote {
                    query: request["query"].as_str().unwrap_or_default().into(),
                    location: request["source"].as_str().unwrap_or("songs").into(),
                    folder: request["folder_id"].as_str().unwrap_or_default().into(),
                    group: request["group_id"].as_str().unwrap_or_default().into(),
                    audio: request["audio_id"].as_str().unwrap_or_default().into(),
                    ..Default::default()
                };
                state.search.clone_from(&e.remote.query);
                e.remote.receive(&reply);
            }
            dirty = true;
        }
        let Some(source) = shown else {
            e.search_at = None;
            return;
        };
        if changed {
            e.selection.clear();
        }
        if source == "suno" {
            if state.search != e.remote.query || (changed && e.remote.message.is_empty() && e.awaiting.is_none()) {
                state.select(Vec::new());
                state.scroll = 0.;
                e.remote.query.clone_from(&state.search);
                if e.remote.group.is_empty() {
                    e.remote.message.clear();
                    e.remote.songs.clear();
                }
                e.remote.cursor = Value::Null;
                e.search_at = e
                    .remote
                    .group
                    .is_empty()
                    .then(|| Instant::now() + Duration::from_millis(if changed { 0 } else { 350 }));
                dirty = true;
            }
            if let Some(when) = e.search_at
                && e.awaiting.is_none()
            {
                let wait = when.saturating_duration_since(Instant::now());
                if wait.is_zero() {
                    if let Err(error) = e.submit(studio, ctx, false) {
                        e.search_at = None;
                        e.remote.failed = true;
                        e.remote.message = error;
                    }
                    dirty = true;
                } else {
                    ctx.request_repaint_after(wait);
                }
            }
        } else {
            if !e.loaded
                && studio.browser_revision() == 0
                && !studio.browser_pending()
                && let Err(error) = studio.refresh_browser(ctx)
            {
                state.studio.message = error;
            }
            e.loaded = true;
            if e.revision != studio.browser_revision() {
                e.selection.clear();
            }
            dirty |= e.revision != studio.browser_revision()
                || e.local_pending != studio.browser_pending()
                || state.search != e.query;
            e.revision = studio.browser_revision();
            e.local_pending = studio.browser_pending();
        }
        if dirty {
            e.query.clone_from(&state.search);
            e.rebuild(state, studio);
            ctx.request_repaint();
        }
    }

    pub(in crate::app) fn finish_explorer(&mut self, ctx: &Context) {
        let Some(source) = self.browser.studio_source() else { return };
        if self.engineer.explorer.shown != Some(source) {
            ctx.request_repaint();
            return;
        }
        if let Some((action, key)) = self.browser.studio.action.take() {
            let view = &self.browser.studio;
            let song = view.songs.get(&key).cloned().unwrap_or_default();
            let title =
                view.entries.iter().find(|r| r.item.key == key).map(|r| r.item.name.clone()).unwrap_or_default();
            let result = match action {
                "refresh" | "next" => self
                    .explorer_command("studio.browser.open", &json!({"source":source,"next":action=="next"}))
                    .map(|_| ()),
                "songs" | "liked" | "workspaces" | "albums" | "playlists" | "folder" => {
                    let location = if action == "folder" { view.location.trim_end_matches('s') } else { action };
                    let p = json!({"source":"suno","location":location,"folder_id":view.folders.get(&key),"query":""});
                    self.explorer_command("studio.browser.open", &p).map(|_| ())
                }
                "stems" => {
                    let e = &mut self.engineer.explorer;
                    let group = view.groups.get(&key).cloned().unwrap_or_default();
                    e.remote = Remote { audio: song, group, ..Default::default() };
                    self.browser.search.clear();
                    let result = e.submit(&mut self.engineer.studio, ctx, false);
                    e.rebuild(&mut self.browser, &self.engineer.studio);
                    result
                }
                _ => self
                    .engineer
                    .studio
                    .create_from_browser(&song, &title, action)
                    .map(|_| self.open_studio_create(ctx, None)),
            };
            if let Err(error) = result {
                self.browser.studio.message = error;
            }
            ctx.request_repaint();
        } else if let Err(error) = self.engineer.explorer.sync_selection(&self.browser, &mut self.engineer.studio) {
            self.browser.studio.message = error;
        }
    }

    pub(in crate::app) fn explorer_command(&mut self, id: &str, p: &Value) -> Result<Value, String> {
        let ctx = self.frame_ctx.clone().unwrap_or_default();
        if id == "studio.browser.open" {
            let source = match p["source"].as_str() {
                Some("native") => None,
                Some("closed") => {
                    self.set_browser_open(false);
                    return Ok(json!({"open":false}));
                }
                Some("suno") => Some("suno"),
                Some("takes") => Some("takes"),
                Some("lyria") => Some("lyria"),
                Some("collections") => Some("collections"),
                _ => return Err("Unknown browser source".into()),
            };
            let location = p["location"].as_str();
            let folder = p["folder_id"].as_str().unwrap_or_default();
            if let Some(place) = location
                && (!matches!(
                    place,
                    "songs" | "liked" | "workspaces" | "albums" | "playlists" | "workspace" | "playlist" | "album"
                ) || (matches!(place, "workspace" | "playlist" | "album") && folder.is_empty()))
            {
                return Err("Choose a valid Suno location and folder".into());
            }
            let next = p["next"] == true;
            if next && (p.get("location").is_some() || p.get("query").is_some() || p.get("folder_id").is_some()) {
                return Err("Request the next page without changing the search".into());
            }
            if next && (source != Some("suno") || self.engineer.explorer.remote.cursor.is_null()) {
                return Err("No next page".into());
            }
            self.set_browser_open(true);
            self.browser.place = source.map(Place::Studio);
            self.browser.mode = ResultsMode::List;
            self.browser.switch_source();
            if !next && (p["location"].is_string() || p["query"].is_string()) {
                self.browser.scroll = 0.;
                self.browser.select(Vec::new());
            }
            if let Some(query) = p["query"].as_str() {
                self.browser.search = query.chars().take(300).collect();
            }
            if source == Some("suno") {
                let target = self.studio_target();
                let e = &mut self.engineer.explorer;
                if e.target != target {
                    *e = Explorer { target, ..Default::default() };
                }
                if e.awaiting.is_some() && next {
                    return Err("Wait for the current page".into());
                }
                if !next {
                    if let Some(place) = location {
                        e.remote = Remote { location: place.into(), folder: folder.into(), ..Default::default() };
                    }
                    e.remote.query.clone_from(&self.browser.search);
                    e.remote.songs.clear();
                    e.remote.cursor = Value::Null;
                    e.remote.message.clear();
                }
                e.shown = source;
                if e.awaiting.is_some() {
                    e.search_at = Some(Instant::now());
                } else {
                    e.submit(&mut self.engineer.studio, &ctx, next)?;
                }
                e.rebuild(&mut self.browser, &self.engineer.studio);
            } else if source.is_some() && !self.engineer.studio.browser_pending() {
                self.engineer.studio.refresh_browser(&ctx)?;
            }
        } else if !matches!(id, "studio.browser.list" | "studio.browser.select") {
            return Err("Unknown browser command".into());
        }
        if id != "studio.browser.list" || !(self.dialog_holds_actions() || self.settings_open) {
            self.prepare_explorer(&ctx);
        }
        let state = &mut self.browser;
        let Some(source) = state.studio_source() else {
            return Ok(json!({"open":self.settings.browser_open,"source":"native"}));
        };
        let e = &mut self.engineer.explorer;
        let mut rows = Vec::new();
        let mut selected = None;
        let mut parent = None;
        for (i, r) in state.studio.entries.iter().enumerate() {
            let key = &r.item.key;
            let local = e.files.get(key);
            let remote = state.studio.songs.get(key).or_else(|| state.studio.folders.get(key));
            let row_id = local.map(|(_, file)| file.as_str()).or_else(|| remote.map(String::as_str)).unwrap_or(key);
            if r.opens {
                parent = Some(key.clone());
            }
            if id == "studio.browser.select" && p["id"] == row_id {
                selected = Some((i, r.item.clone(), parent.clone()));
            }
            rows.push(json!({"id":row_id,"name":r.item.name,"status":r.context,"depth":r.depth,
                "available":r.item.kind==ItemKind::Sample,"take":local.map(|(take,_)|take),
                "group_id":state.studio.groups.get(key),"selected":state.selected.iter().any(|s|s.key==*key)}));
        }
        if id == "studio.browser.select" {
            let (index, item, parent) = selected.ok_or("Choose a listed browser ID")?;
            if let Some(group) = parent {
                state.open.insert(group);
                state.invalidate_studio_rows();
            }
            state.select(vec![item.clone()]);
            state.refresh_rows(&mut self.projects)?;
            if let Some(i) = state.rows().iter().position(|r| r.item.key == item.key) {
                state.scroll = i as f32 * crate::kit::theme::BROWSER_ROW;
            }
            e.sync_selection(state, &mut self.engineer.studio)?;
            for (i, r) in rows.iter_mut().enumerate() {
                r["selected"] = json!(i == index);
            }
        }
        let pending = if source == "suno" {
            e.awaiting.is_some() || e.search_at.is_some()
        } else {
            self.engineer.studio.browser_pending()
        };
        let error = if source == "suno" && e.remote.failed && !pending {
            let text = e.remote.message.as_str();
            Some(if text.contains(['/', '\\']) { "See Studio for details" } else { text })
        } else {
            None
        };
        Ok(
            json!({"source":source,"open":self.settings.browser_open,"location":state.studio.location,"query":state.search,
            "rows":rows,"more":state.studio.more,"pending":pending,"error":error,
            "group_id":(source=="suno"&&!e.remote.group.is_empty()).then_some(&e.remote.group),
            "folder_id":(source=="suno"&&!e.remote.folder.is_empty()).then_some(&e.remote.folder)}),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_search_text_and_selection_never_become_a_provider_query() {
        let mut b = BrowserState::default();
        let sample = heading("local".into(), "Private");
        b.search = "private folder".into();
        b.selected = vec![sample.clone()];
        b.scroll = 42.;
        b.place = Some(Place::Studio("suno"));
        b.switch_source();
        assert!(b.search.is_empty() && b.selected.is_empty());
        b.search = "provider query".into();
        b.place = None;
        b.switch_source();
        assert_eq!(b.search, "private folder");
        assert_eq!(b.selected, vec![sample]);
        assert_eq!(b.scroll, 42.);
        b.place = Some(Place::Studio("suno"));
        b.switch_source();
        assert_eq!(b.search, "provider query");
    }

    #[test]
    fn pages_deduplicate_ids_and_preserve_duplicate_titles_without_inventing_local_files() {
        let mut remote = Remote::default();
        remote.receive(
            &json!({"ok":true,"songs":[{"id":"a","title":"Same","group_ids":["group"]}],"next_cursor":"next"}),
        );
        let page = remote.request(true);
        assert_eq!(page["cursor"], "next");
        remote.receive(&json!({"ok":true,"request":page,"songs":[{"id":"a","title":"Same"},{"id":"b","title":"Same","path":"relative.wav"}]}));
        let mut view = StudioRows::default();
        remote.render(&mut view);
        assert_eq!(view.songs.len(), 2);
        assert_eq!(view.groups["studio:suno:a"], "group");
        assert!(!view.more);
        assert!(view.entries.iter().all(|r| r.item.path().is_none()));
    }

    #[test]
    fn remote_labels_disambiguate_suffix_collisions_across_pages() {
        let mut remote = Remote::default();
        remote.receive(&json!({"ok":true,"songs":[{"id":"a","title":"Twin","display_name":"Twin · #12345678"}],"next_cursor":"next"}));
        let mut view = StudioRows::default();
        remote.render(&mut view);
        assert_eq!(view.entries[0].item.name, "Twin · #12345678");
        let page = remote.request(true);
        remote.receive(
            &json!({"ok":true,"request":page,"songs":[{"id":"b","title":"Twin","display_name":"Twin · #12345678"}]}),
        );
        let mut view = StudioRows::default();
        remote.render(&mut view);
        assert_eq!(view.entries[0].item.name, "Twin · a");
        assert_eq!(view.entries[1].item.name, "Twin · b");
        assert_eq!(view.songs["studio:suno:b"], "b");
    }

    #[test]
    fn only_one_take_can_be_dragged_as_a_stem_group() {
        let mut b = BrowserState::default();
        b.place = Some(Place::Studio("takes"));
        b.switch_source();
        let stem =
            |key: &str| BrowserItem { key: key.into(), name: "Same".into(), kind: ItemKind::Sample, plugin: false };
        let (a, bass, c, mix) = (stem("a"), stem("bass"), stem("c"), stem("mix"));
        b.studio.stems =
            HashMap::from([("a".into(), "one".into()), ("bass".into(), "one".into()), ("c".into(), "two".into())]);
        assert!(b.studio_group(&[a.clone(), bass.clone()]));
        assert!(!b.studio_group(&[a.clone(), c.clone()]));
        b.select(vec![a.clone(), bass, c.clone()]);
        assert_eq!(b.selected, vec![c]);
        b.select(vec![a, mix.clone()]);
        assert_eq!(b.selected, vec![mix]);
        assert!(!b.studio_group(&b.selected));
    }

    #[test]
    fn a_late_reply_belongs_only_to_its_original_search_and_folder() {
        let mut remote =
            Remote { location: "album".into(), folder: "a".into(), query: "old".into(), ..Default::default() };
        let req = remote.request(false);
        assert!(remote.matches(&req));
        remote.query = "new".into();
        assert!(!remote.matches(&req));
        remote.query = "old".into();
        remote.folder = "b".into();
        assert!(!remote.matches(&req));
    }

    #[test]
    fn split_discovery_uses_both_identifiers_and_stays_read_only() {
        let r = Remote { audio: "song".into(), group: "group".into(), ..Default::default() };
        assert_eq!(r.request(false), json!({"action":"stems","audio_id":"song","group_id":"group"}));
    }
}
