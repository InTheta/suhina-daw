// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later
//! Full Studio workspaces. All project edits use the session command surface.
use super::*;
use crate::kit::{
    controls::{button, button_if, check_box, choice_word},
    widgets::text_input,
};
use suhina_engine::model::TrackId;

mod calibration;
mod latency;
mod live_rows;
mod preview;
mod remote;
mod tasks;
use tasks::{Receipt, Task};
type Target = (u32, u64);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash)]
enum View {
    #[default]
    Arrangement,
    Generation,
    Agents,
    Mastering,
}

#[derive(Default)]
pub(in crate::app) struct Workspace {
    calibration: calibration::Reading,
    latency: Option<latency::Proposal>,
    pub(super) preview_peak: Option<f32>,
    tab_ids: [Option<egui::Id>; 4],
    view: View,
    pub(in crate::app) create_height: f32,
    open_create: bool,
    goal: String,
    level_draft: Option<(u32, String, f64)>,
    access: bool,
    pending_connections: usize,
    clients: usize,
    probe: Option<Receiver<Result<Value, String>>>,
    last_read: Option<(Instant, Value)>,
    grant: Option<(String, std::time::Instant)>,
    consent: bool,
    task: Option<Task>,
    target: Option<Target>,
    receipts: VecDeque<Receipt>,
    disconnect: Option<u64>,
    current: Option<Target>,
    selected: usize,
    notice: String,
    owner: Option<u32>,
}
impl Workspace {
    pub(super) fn benchmark_view(&mut self, mastering: bool, set: bool) -> bool {
        let target = if mastering { View::Mastering } else { View::Arrangement };
        if set {
            self.view = target;
        }
        self.view == target
    }
    pub(super) fn generation(&self) -> bool {
        self.view == View::Generation
    }
    pub(super) fn full(&self) -> bool {
        matches!(self.view, View::Agents | View::Mastering)
    }
    fn receive(&mut self, ui: &Ui) {
        if let Some(rx) = &self.probe {
            match rx.try_recv() {
                Err(std::sync::mpsc::TryRecvError::Empty) => ui.ctx().request_repaint_after(Duration::from_millis(150)),
                result => {
                    self.last_read = Some((Instant::now(), result.ok().and_then(Result::ok).unwrap_or_default()));
                    self.probe = None;
                    self.grant = None;
                }
            }
        }
        self.receive_task(ui);
    }
    fn connection_panel(&mut self, ui: &mut Ui, s: &mut Session, id: Option<u32>) {
        let title = s.source().and_then(|p| p.file_name()).and_then(|n| n.to_str()).unwrap_or("Unsaved project");
        ui.label(format!("Tab {} · {title}", id.unwrap_or_default()));
        if self.preview_peak.is_some() {
            ui.small("Demo session · No live agent access");
        } else if !self.access {
            ui.small("Editor access off · Enable AI agents in Settings");
        } else if self.pending_connections > 0 {
            ui.small("Waiting for connection approval in the editor");
        } else {
            ui.small(format!("Editor ready · {} MCP clients · External host status unknown", self.clients));
        }
        if button_if(ui, "Check local MCP", self.access && self.probe.is_none() && self.task.is_none() && id.is_some())
            .on_hover_text("Read this tab and local takes once. No provider call or edits.")
            .on_disabled_hover_text(if !self.access {
                "Enable AI agents in Settings to check this project"
            } else {
                "Wait for the current check or task to finish"
            })
            .clicked()
            && let Ok(info) = s.execute("project.info", &json!({}))
        {
            let mut bytes = [0; 16];
            if getrandom::fill(&mut bytes).is_err() {
                self.notice = "Could not create probe key".into();
                return;
            }
            let key = format!("{:032x}", u128::from_le_bytes(bytes));
            let payload = json!({"op":"connection_probe","task_key":key,"target":{"project":id,"identity":info["project_id"],"editor":info["editor_instance"],"source":info["source"]}});
            let (tx, rx) = channel();
            if std::thread::Builder::new()
                .name("studio-probe".into())
                .spawn(move || {
                    let _ = tx.send(review(payload));
                })
                .is_ok()
            {
                self.last_read = None;
                self.target = id.map(|tab| (tab, s.studio_identity()));
                self.probe = Some(rx);
                self.grant = Some((key, Instant::now()));
                ui.ctx().request_repaint();
            }
        }
        if self.probe.is_some() {
            ui.small("Reading local MCP…");
        } else if let Some((at, result)) = &self.last_read {
            let editor =
                if result["checked"] == true { "Tab verified" } else { "Read failed · Check approval or tab" };
            let sources = result["files"]
                .as_u64()
                .map_or_else(|| "Sources unavailable".to_string(), |n| format!("{n} local takes"));
            ui.small(format!("{editor} · {sources} · {}s ago", at.elapsed().as_secs()));
            ui.ctx().request_repaint_after(Duration::from_secs(1));
        }
    }
    fn draft_current(&self, s: &Session) -> bool {
        self.level_draft.as_ref().is_none_or(|(id, name, db)| {
            live_rows::tracks(s.project()).any(|t| t.id.0 == *id && !t.mute && t.name == *name && t.db == *db)
        })
    }

    fn draft_level(&mut self, track: u32, name: String, db: f64) {
        self.level_draft = Some((track, name, db));
        self.goal = format!(
            "Lower track ID {track} by 1 dB relative to its current level. Verify the new level. Leave everything else unchanged."
        );
        self.consent = false;
    }

    fn control(&mut self, ui: &mut Ui, s: &mut Session, id: Option<u32>, name: &str, ready: bool) {
        section_heading(ui, "Edit with an agent");
        ui.small("Write a request or start with a track below. Nothing runs until you approve.");
        if self.goal.trim().is_empty() && self.task.is_none() {
            ui.horizontal_wrapped(|ui| {
                let mut choices: Vec<_> = live_rows::tracks(s.project()).filter(|t| !t.mute && t.db > -149.).collect();
                if let Some(index) = choices.iter().position(|t| Some(t.id) == s.selected_track()) {
                    choices[..=index].rotate_right(1);
                }
                for track in choices.into_iter().take(4) {
                    let title: String = track.name.chars().take(21).collect();
                    ui.push_id(track.id.0, |ui| {
                        let b = button(ui, &format!("−1 dB · {title}"))
                            .on_hover_text("Draft a level change for this track");
                        show_focus(ui, &b);
                        if b.clicked() {
                            self.draft_level(track.id.0, track.name, track.db);
                        }
                    });
                }
            });
        }
        if text_input(
            ui,
            egui::TextEdit::multiline(&mut self.goal)
                .desired_width(ui.available_width())
                .desired_rows(6)
                .char_limit(1500)
                .hint_text("Lower bass by 1 dB, pan hats slightly right and add EQ to Main."),
        )
        .changed()
        {
            self.consent = false;
            self.level_draft = None;
        }
        let stale = !self.draft_current(s);
        if let Some((id, track, db)) = &self.level_draft {
            ui.label(format!("Proposed change: {track} (ID {id})   {db:.2} dB to {:.2} dB", db - 1.));
            if stale {
                self.consent = false;
                ui.label("The track changed. Clear this draft and pick the track again.");
            }
            if self.task.is_none() && button(ui, "Clear draft").clicked() {
                self.level_draft = None;
                self.goal.clear();
                self.consent = false;
            }
        }
        ui.small(format!(
            "{name} receives the request, track and device names, levels and clip timing. Uses your plan or credits."
        ));
        ui.small("Up to 12 edits. Cancelling stops future edits and keeps completed ones.");
        if check_box(ui, "Allow this task", self.consent).clicked() {
            self.consent = !self.consent;
        }
        let reason = if self.task.is_some() || self.probe.is_some() {
            Some("Wait for the current check or task to finish")
        } else if !self.access {
            Some("Enable AI agents in Settings")
        } else if !ready {
            Some("Connect the selected provider first")
        } else if id.is_none() || s.comparing_mix() {
            Some("Return to the current project before editing")
        } else if stale {
            Some("Review the changed track first")
        } else if self.goal.trim().is_empty() {
            Some("Describe an edit to this project")
        } else if !self.consent {
            Some("Select Allow this task to authorize this request")
        } else {
            None
        };
        let run = button_if(ui, &format!("Run with {name}"), reason.is_none())
            .on_disabled_hover_text(reason.unwrap_or_default());
        show_focus(ui, &run);
        if run.clicked() {
            self.consent = false;
            if let Some(tab) = id {
                match self.start_task(s, tab, name) {
                    Ok(()) => ui.ctx().request_repaint(),
                    Err(error) => self.notice = error,
                }
            }
        }
        ui.separator();
        self.task_panel(ui, id.map(|tab| (tab, s.studio_identity())));
    }
    fn chain(&mut self, ui: &mut Ui, s: &mut Session, studio: &mut studio::Studio) {
        section_heading(ui, "Signal chain");
        let Some(main) = s.project().main_channel() else { return };
        if main.devices.is_empty() {
            ui.label("Choose a processor to add it to Main.");
        }
        self.selected = self.selected.min(main.devices.len().saturating_sub(1));
        egui::ScrollArea::vertical().id_salt("main-chain").max_height(ui.available_height() * 0.48).show(ui, |ui| {
            for (index, d) in main.devices.iter().enumerate() {
                ui.push_id(index, |ui| {
                    ui.horizontal(|ui| {
                        if check_box(ui, "On", d.enabled).clicked() {
                            studio.insert = Some((
                                "device.setEnabled",
                                json!({"track":"main","device":index,"enabled":!d.enabled}),
                            ));
                        }
                        if choice_word(ui, &format!("{:02}   {}", index + 1, d.name), &d.name, self.selected == index)
                            .clicked()
                        {
                            self.selected = index;
                        }
                    })
                });
            }
        });
        ui.separator();
        studio.builtins(ui, TrackId::MAIN.0);
    }
    fn parameters(&mut self, ui: &mut Ui, s: &mut Session, studio: &mut studio::Studio) {
        let index = self.selected;
        section_heading(ui, "Parameters");
        live_rows::show_parameters(ui, s, index, studio);
    }
}
fn section_heading(ui: &mut Ui, title: &str) {
    ui.horizontal_wrapped(|ui| {
        let (r, _) = ui.allocate_exact_size(egui::vec2(3., 15.), egui::Sense::hover());
        ui.painter().rect_filled(r, 1., crate::kit::element::accent_ink());
        ui.strong(title);
    });
}
fn meter(ui: &mut Ui, fraction: f32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width().max(8.), 6.), egui::Sense::hover());
    ui.painter().rect_filled(rect, 2., ui.visuals().extreme_bg_color);
    let mut active = rect;
    active.max.x = rect.min.x + rect.width() * fraction.clamp(0., 1.);
    ui.painter().rect_filled(active, 2., crate::kit::element::accent_ink());
}
mod transport;
use transport::strip;
fn workspace_columns(width: f32) -> usize {
    // Each pane needs room for its input fields, action row and gutter.
    (width / 370.).floor().clamp(1., 3.) as usize
}

fn workspace_sections(ui: &mut Ui, view: View, mut draw: impl FnMut(&mut Ui, usize)) {
    let height = ui.available_height().max(320.);
    // Scrollbar visibility can change between frames. Base the breakpoints on the viewport.
    let columns = workspace_columns(ui.available_width());
    let layout = egui::Layout::top_down(egui::Align::Min);
    ui.with_layout(layout, |ui| {
        ui.spacing_mut().item_spacing = egui::vec2(8., 6.);
        egui::ScrollArea::vertical().id_salt(("studio-page", view)).auto_shrink([false, false]).show(ui, |ui| {
            if !ui.ctx().text_edit_focused() {
                let pages = ui.input_mut(|i| {
                    i.count_and_consume_key(egui::Modifiers::NONE, egui::Key::PageDown) as f32
                        - i.count_and_consume_key(egui::Modifiers::NONE, egui::Key::PageUp) as f32
                });
                if pages != 0. {
                    let clip = ui.clip_rect();
                    ui.scroll_to_rect(
                        clip.translate(egui::vec2(0., pages * clip.height() * 0.85)),
                        Some(egui::Align::Min),
                    );
                }
            }
            for first in (0..3).step_by(columns) {
                if first > 0 {
                    ui.separator();
                }
                let count = columns.min(3 - first);
                let gap = ui.spacing().item_spacing.x;
                let width = ui.available_width();
                let pane = ((width - gap * (count - 1) as f32) / count as f32).max(1.);
                let origin = ui.available_rect_before_wrap().min;
                let mut used = 0_f32;
                for offset in 0..count {
                    let section = first + offset;
                    let pos = origin + egui::vec2(offset as f32 * (pane + gap), 0.);
                    // Bound nested lists to one viewport, but let forms grow the page vertically.
                    let rect = egui::Rect::from_min_size(pos, egui::vec2(pane, height));
                    let mut child =
                        ui.new_child(egui::UiBuilder::new().id_salt((view, section)).layout(layout).max_rect(rect));
                    // Only oversized single controls (e.g. a long file name) need local horizontal scrolling.
                    egui::ScrollArea::horizontal().auto_shrink([false, true]).show(&mut child, |ui| {
                        draw(ui, section);
                        if let Some(id) = ui.memory(|m| m.focused())
                            && let Some(response) = ui.ctx().read_response(id)
                            && response.gained_focus()
                            && ui.min_rect().contains(response.rect.center())
                        {
                            ui.scroll_to_rect(response.rect, None);
                        }
                    });
                    used = used.max(child.min_rect().height());
                }
                ui.allocate_space(egui::vec2(width, used));
            }
        });
    });
}

const TABS: [(View, &str); 4] = [
    (View::Arrangement, "Arrangement"),
    (View::Generation, "Generation"),
    (View::Agents, "Agents"),
    (View::Mastering, "Mastering"),
];

use super::studio::show_focus;

impl crate::app::App {
    pub(in crate::app) fn open_studio_create(&mut self, ctx: &Context, audio_id: Option<&str>) {
        self.engineer.open_workspace(ctx, View::Generation);
        self.engineer.workspace.open_create = false;
        self.detail_open = true;
        self.set_browser_open(true);
        if let Some(id) = audio_id {
            let _ = self.engineer.studio.create_from_browser(id, "", "create");
        }
        ctx.request_repaint();
    }

    pub(in crate::app) fn studio_navigation(&mut self, ui: &mut Ui, project: &str, timing: &str) {
        self.engineer.navigation(ui, project, timing);
        if std::mem::take(&mut self.engineer.workspace.open_create) {
            self.open_studio_create(ui.ctx(), None);
        }
        if !self.engineer.full() || self.projects.len() < 2 || self.dialog_holds_actions() {
            return;
        }
        // The normal project bar is inside the Arrangement layout. Reuse its switch command
        // and Ctrl+Tab chooser here, without adding a second close/unsaved-changes path.
        if !ui.ctx().text_edit_focused() {
            let direction = ui.input_mut(|i| {
                if i.consume_key(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, egui::Key::Tab) {
                    Some("project.previous")
                } else if i.consume_key(egui::Modifiers::COMMAND, egui::Key::Tab) {
                    Some("project.next")
                } else {
                    None
                }
            });
            if let Some(action) = direction {
                self.do_action(action, &mut Vec::new());
            }
        }
        let mut selected = None;
        egui::Panel::top("studio-projects").exact_size(34.).show(ui, |ui| {
            ui.spacing_mut().item_spacing = egui::vec2(6., 4.);
            egui::ScrollArea::horizontal().id_salt("studio-project-scroll").show(ui, |ui| {
                ui.horizontal_centered(|ui| {
                    for id in self.projects.ids() {
                        let name = self.projects.name(id).unwrap_or("Untitled");
                        let active = Some(id) == self.projects.active();
                        let label = format!("Tab {} · {name}", id.0);
                        let response =
                            choice_word(ui, &label, &label, active).on_hover_text("Switch project (Ctrl+Tab)");
                        show_focus(ui, &response);
                        if response.clicked() && !active {
                            selected = Some(id);
                        }
                    }
                });
            });
        });
        if let Some(id) = selected {
            self.run(&crate::kit::widgets::Action::new("project.switch", json!({"project":id.0})));
            self.engineer.check_task_target(self.studio_target(), self.settings.agents);
        }
    }
}

impl Engineer {
    pub(in crate::app) fn studio_keyboard(&self, ctx: &Context) -> bool {
        self.studio_enabled
            && (self.full() || ctx.memory(|m| m.focused()).is_some_and(|id| self.workspace.tab_ids.contains(&Some(id))))
    }

    pub(super) fn show_demo(&mut self, ctx: &Context) {
        self.open_workspace(ctx, View::Mastering);
        self.studio.refresh_plugins = false;
    }
    fn open_workspace(&mut self, ctx: &Context, page: View) {
        if visible(ctx) {
            toggle(ctx);
        }
        self.workspace.view = page;
        self.workspace.open_create = page == View::Generation;
        self.workspace.consent = false;
        if page == View::Mastering {
            self.studio.refresh_plugins = true;
            self.studio.filter.clear();
        }
    }
    pub(in crate::app) fn connection_state(&mut self, enabled: bool, pending: usize, clients: usize) {
        self.studio.editor_access(enabled, pending);
        let w = &mut self.workspace;
        w.access = enabled;
        w.pending_connections = pending;
        w.clients = clients;
        if !enabled {
            w.grant = None;
            w.consent = false;
            w.last_read = None;
        }
    }
    pub(in crate::app) fn consume_task(&mut self, key: &str, active: Option<Target>, connection: u64) -> bool {
        let w = &mut self.workspace;
        if (w.task.is_some() || w.probe.is_some())
            && w.target.is_some()
            && w.target == active
            && w.grant.take_if(|(expected, issued)| expected == key && issued.elapsed().as_secs() < 220).is_some()
        {
            if let Some(task) = &mut w.task {
                task.connection = Some(connection);
            }
            true
        } else {
            false
        }
    }

    pub(super) fn mastering_open(&self) -> bool {
        self.workspace.view == View::Mastering
    }
    pub(in crate::app) fn creating(&self) -> bool {
        self.studio_enabled && self.workspace.generation()
    }
    pub(in crate::app) fn full(&self) -> bool {
        self.workspace.full()
    }
    pub(in crate::app) fn show_arrangement(&mut self) {
        self.workspace.view = View::Arrangement;
        self.workspace.consent = false;
    }
    pub(in crate::app) fn navigation(&mut self, ui: &mut Ui, project: &str, timing: &str) {
        if !self.studio_enabled {
            return;
        }
        let task_row = self.workspace.task.is_some() && ui.available_width() < 810.;
        egui::Panel::top("studio-nav").exact_size(if task_row { 64. } else { 34. }).show(ui, |ui| {
            ui.spacing_mut().item_spacing = egui::vec2(6., 4.);
            egui::ScrollArea::horizontal().id_salt("studio-tabs").show(ui, |ui| {
                ui.allocate_ui_with_layout(
                    egui::vec2(ui.available_width(), 26.),
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        if ui.available_width() >= 560. {
                            ui.strong("Pressure Studio");
                            ui.separator();
                        }
                        let mut focus = None;
                        if !ui.ctx().text_edit_focused() {
                            let current = ui
                                .memory(|m| m.focused())
                                .and_then(|id| self.workspace.tab_ids.iter().position(|entry| *entry == Some(id)));
                            if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::F6)) {
                                focus = Some(self.workspace.view);
                            } else if let Some(index) = current {
                                let (left, right) = ui.input_mut(|i| {
                                    (
                                        i.count_and_consume_key(egui::Modifiers::NONE, egui::Key::ArrowLeft),
                                        i.count_and_consume_key(egui::Modifiers::NONE, egui::Key::ArrowRight),
                                    )
                                });
                                if left != 0 || right != 0 {
                                    let next =
                                        (index + TABS.len() + right % TABS.len() - left % TABS.len()) % TABS.len();
                                    if let Some(&(page, _)) = TABS.get(next) {
                                        focus = Some(page);
                                        self.open_workspace(ui.ctx(), page);
                                    }
                                }
                            }
                        }
                        for (index, (page, title)) in TABS.into_iter().enumerate() {
                            let response = choice_word(ui, title, title, self.workspace.view == page)
                                .on_hover_text("F6 focuses workspaces. Left and Right switch views.");
                            if let Some(id) = self.workspace.tab_ids.get_mut(index) {
                                *id = Some(response.id);
                            }
                            if focus == Some(page) {
                                response.request_focus();
                            }
                            if response.has_focus() {
                                ui.memory_mut(|m| {
                                    m.set_focus_lock_filter(
                                        response.id,
                                        egui::EventFilter { horizontal_arrows: true, ..Default::default() },
                                    )
                                });
                            }
                            show_focus(ui, &response);
                            if response.clicked() {
                                self.open_workspace(ui.ctx(), page);
                            }
                        }
                        let label = if self.demo.busy() { "Preparing…" } else { "2 min demo" };
                        let entry = button_if(ui, label, !self.demo.busy())
                            .on_hover_text("Open Night Signal in a new tab · six local stems · no sign-in");
                        if entry.clicked() {
                            self.demo.requested = true;
                        }
                        if let Some(message) = self.demo.message() {
                            entry.on_hover_text(message);
                        }
                        if !task_row {
                            self.workspace.task_button(ui);
                        }
                        if ui.available_width() > 180. {
                            ui.separator();
                            ui.small(timing);
                            let rect = ui.available_rect_before_wrap();
                            crate::kit::widgets::text_in(
                                ui.painter(),
                                rect,
                                egui::Align2::LEFT_CENTER,
                                project,
                                crate::kit::theme::ui_font(crate::kit::theme::TEXT),
                                ui.visuals().strong_text_color(),
                            );
                            ui.allocate_rect(rect, egui::Sense::hover()).on_hover_text(project);
                        }
                    },
                );
            });
            if task_row {
                ui.horizontal(|ui| self.workspace.task_button(ui));
            }
        });
    }
    pub(super) fn full_page(&mut self, ui: &mut Ui, s: &mut Session, id: Option<u32>) -> bool {
        if self.workspace.owner != id {
            self.workspace.owner = id;
            self.workspace.probe = None;
            self.workspace.last_read = None;
            self.workspace.grant = None;
            self.workspace.selected = 0;
            self.workspace.consent = false;
            self.workspace.notice.clear();
            self.studio.notice.clear();
        }
        let mut changed = strip(ui, s, &mut self.workspace);
        if s.arrangement_versions().1.is_some() {
            ui.label("Return to Current in F10 to resume editing.");
            return changed;
        }
        ui.add_space(6.);
        let view = self.workspace.view;
        let demo = self.demo.active(id, s);
        workspace_sections(ui, view, |ui, section| match (view, section) {
            (View::Mastering, 0) if demo => {
                self.assistant.poll(s, &mut self.master);
                changed |= self.assistant.demo_panel(ui, s, &mut self.master);
                ui.small("All audio and analysis stay on this computer.");
            }
            (View::Mastering, 1) if demo => {
                let position = if self.assistant.locked() {
                    self.master.cursor() * 132. / (60. * 64.)
                } else {
                    s.player().map_or(0., |p| p.monitor().beat() / 64.)
                };
                self.demo.stems(ui, position as f32);
            }
            (View::Mastering, 2) if demo => {
                ui.heading("Listening notes");
                ui.label("Listen for the space between the kick and the bass. Then follow the hi-hats as the groove changes.");
                ui.separator();
                ui.strong("What changes");
                ui.label("The preview cuts 2 dB at 200 Hz and lifts the high shelf by 3 dB at 5 kHz.");
                ui.label("Both sides play at matched loudness. The level correction stays out of the saved mix.");
                ui.separator();
                ui.heading("Main");
                if let Some(main) = s.project().main_channel() {
                    if main.devices.is_empty() {
                        ui.label("Original · no processing");
                    }
                    for d in &main.devices {
                        ui.label(&d.name);
                    }
                }
                ui.small("Original music · CC0 · synthesized locally");
            }
            (View::Agents, 0) => {
                section_heading(ui, "Agent connection");
                self.workspace.connection_panel(ui, s, id);
                let before = self.provider;
                self.providers(ui);
                if before != self.provider {
                    self.workspace.consent = false;
                }
                let name = PROVIDERS.get(self.provider).copied().unwrap_or("Codex");
                let ready =
                    self.status.as_ref().is_some_and(|v| v[name].as_str().is_some_and(|t| t.starts_with("Connected")));
                let w = &mut self.workspace;
                w.control(ui, s, id, name, ready);
            }
            (View::Agents, 1) => {
                section_heading(ui, "Project tracks");
                egui::ScrollArea::vertical().id_salt("studio-tracks").show(ui, |ui| {
                    for track in live_rows::tracks(s.project()) {
                        ui.strong(&track.name);
                        meter(ui, ((track.db + 60.) / 66.) as f32);
                        ui.small(format!("Track {} · Fader level", track.id.0));
                        ui.small(format!(
                            "{:.1} dB   /   {} clips   {} {}",
                            track.db,
                            track.clips,
                            if track.mute { "Muted" } else { "" },
                            if track.solo { "Solo" } else { "" }
                        ));
                        ui.separator();
                    }
                });
            }
            (View::Agents, 2) => {
                section_heading(ui, "Mix review");
                changed |= self.mix_review(ui, s, self.identity, false);
            }
            (View::Mastering, 0) => {
                self.assistant.poll(s, &mut self.master);
                self.workspace.audio_panel(ui, s, id);
                self.master.panel(ui, s, self.assistant.locked());
                self.workspace.chain(ui, s, &mut self.studio);
            }
            (View::Mastering, 1) => {
                self.workspace.parameters(ui, s, &mut self.studio);
            }
            (View::Mastering, 2) => {
                changed |= self.assistant.panel(ui, s, &mut self.master);
                section_heading(ui, "Plug-in library");
                self.health.draw(ui);
                self.studio.hosted(ui, TrackId::MAIN.0);
            }
            _ => {}
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::{Harness, kittest::Queryable};

    #[test]
    fn track_shortcuts_only_draft_and_reset_permission() {
        let mut w = Workspace { consent: true, ..Default::default() };
        w.draft_level(42, "Bass".into(), -4.);
        assert_eq!(w.level_draft, Some((42, "Bass".into(), -4.)));
        assert!(!w.consent && w.task.is_none());
        assert!(w.goal.contains("ID 42"));
    }

    #[test]
    fn panes_reflow_without_overlap_on_both_sides_of_each_breakpoint() {
        for (width, expected) in [
            (310., 1),
            (480., 1),
            (739., 1),
            (740., 2),
            (741., 2),
            (777., 2),
            (1109., 2),
            (1110., 3),
            (1111., 3),
            (1440., 3),
        ] {
            let mut h =
                Harness::builder().allow_missing_glyphs().with_size(egui::vec2(width + 32., 440.)).build_ui_state(
                    move |ui, rects: &mut Vec<egui::Rect>| {
                        ui.set_width(width);
                        rects.clear();
                        workspace_sections(ui, View::Agents, |ui, _| {
                            let (rect, _) =
                                ui.allocate_exact_size(egui::vec2(ui.available_width(), 100.), egui::Sense::hover());
                            rects.push(rect);
                        });
                    },
                    Vec::new(),
                );
            h.run();
            let rects = h.state();
            assert_eq!(rects.len(), 3);
            let top = rects.iter().map(|r| r.top()).fold(f32::INFINITY, f32::min);
            assert_eq!(rects.iter().filter(|r| (r.top() - top).abs() < 1.).count(), expected, "{width}: {rects:?}");
            for (index, rect) in rects.iter().enumerate() {
                assert!(rect.is_positive() && rect.width() <= width + 1.);
                assert!(rects.iter().take(index).all(|other| !rect.intersects(*other)), "{width}: {rects:?}");
            }
        }
    }

    #[test]
    fn workspace_keys_wrap_and_leave_text_editing_alone() {
        let mut h = Harness::builder().allow_missing_glyphs().with_size(egui::vec2(480., 230.)).build_ui_state(
            |ui, engineer: &mut Engineer| {
                engineer.navigation(ui, "Long name", "120 BPM");
                let edit = text_input(ui, egui::TextEdit::singleline(&mut engineer.workspace.goal).hint_text("Draft"));
                edit.widget_info(|| egui::WidgetInfo::labeled(egui::Role::TextInput, true, "Draft"));
            },
            Engineer { studio_enabled: true, ..Default::default() },
        );
        h.run();
        h.key_press(egui::Key::F6);
        h.run();
        h.key_press(egui::Key::ArrowLeft);
        h.run();
        assert_eq!(h.state().workspace.view, View::Mastering);
        h.key_press(egui::Key::ArrowRight);
        h.run();
        assert_eq!(h.state().workspace.view, View::Arrangement);
        h.get_by_label("Agents").focus();
        h.run();
        h.key_press(egui::Key::Enter);
        h.run();
        assert_eq!(h.state().workspace.view, View::Agents);
        h.get_by_label("Draft").focus();
        h.run();
        h.key_press(egui::Key::F6);
        h.run();
        h.key_press(egui::Key::ArrowRight);
        h.run();
        assert_eq!(h.state().workspace.view, View::Agents);
    }

    #[test]
    fn switch_projects_without_leaving_the_current_workspace() {
        use crate::app::{App, OpenAs};
        let mut app = App::new();
        let first = app.open_project(Session::new(suhina_session::blank_project()), &[], OpenAs::NewTab).unwrap();
        let second = app.open_project(Session::new(suhina_session::blank_project()), &[], OpenAs::NewTab).unwrap();
        assert_eq!(app.projects.active(), Some(second));
        let label = format!("Tab {} · {}", first.0, app.projects.name(first).unwrap());
        app.engineer.studio_enabled = true;
        app.engineer.workspace.view = View::Agents;
        let mut h = Harness::builder()
            .allow_missing_glyphs()
            .with_size(egui::vec2(480., 230.))
            .build_ui_state(|ui, app: &mut App| app.studio_navigation(ui, "Test", "120 BPM"), app);
        h.run();
        h.get_by_label(&label).click();
        h.run();
        assert_eq!(h.state().projects.active(), Some(first));
        assert_eq!(h.state().engineer.workspace.view, View::Agents);
    }

    #[test]
    fn page_keys_reach_lower_workspace_rows() {
        let mut h = Harness::builder().allow_missing_glyphs().with_size(egui::vec2(480., 300.)).build_ui_state(
            |ui, top: &mut f32| {
                workspace_sections(ui, View::Generation, |ui, section| {
                    if section == 0 {
                        *top = ui.available_rect_before_wrap().top();
                    }
                    ui.allocate_space(egui::vec2(100., 280.));
                });
            },
            0.,
        );
        h.run();
        let initial = *h.state();
        h.key_press(egui::Key::PageDown);
        h.run();
        assert!(*h.state() < initial);
        let lower = *h.state();
        h.key_press(egui::Key::PageUp);
        h.run();
        assert!(*h.state() > lower);
    }

    #[test]
    fn studio_task_requires_active_project_and_fresh_single_use_grant() {
        let mut engineer = Engineer::default();
        let (_tx, rx) = channel();
        engineer.workspace.probe = Some(rx);
        engineer.workspace.target = Some((7, 100));
        engineer.workspace.grant = Some(("secret".into(), std::time::Instant::now()));
        assert!(!engineer.consume_task("wrong", Some((7, 100)), 1));
        assert!(!engineer.consume_task("secret", Some((9, 100)), 2));
        assert!(!engineer.consume_task("secret", Some((7, 101)), 3));
        assert!(engineer.consume_task("secret", Some((7, 100)), 4));
        assert!(!engineer.consume_task("secret", Some((7, 100)), 4));
        engineer.workspace.grant = Some(("old".into(), std::time::Instant::now() - Duration::from_secs(221)));
        assert!(!engineer.consume_task("old", Some((7, 100)), 4));
        engineer.workspace.probe = None;
        assert!(!engineer.consume_task("old", Some((7, 100)), 4));
    }
}
