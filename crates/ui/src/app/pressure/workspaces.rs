// SPDX-License-Identifier: GPL-3.0-or-later
//! Full Studio workspaces. All project edits use the session command surface.
use super::*;
use crate::kit::{
    controls::{button, button_if, check_box, choice_word},
    widgets::text_input,
};
use suhina_engine::model::TrackId;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash)]
enum View {
    #[default]
    Arrangement,
    Generation,
    Agents,
    Mastering,
}

#[derive(Default)]
pub(super) struct Workspace {
    view: View,
    goal: String,
    access: bool,
    pending_connections: usize,
    clients: usize,
    probe: Option<Receiver<Result<Value, String>>>,
    last_read: Option<(Instant, Value)>,
    grant: Option<(String, std::time::Instant)>,
    consent: bool,
    task: Option<Receiver<Result<Value, String>>>,
    target: Option<u32>,
    report: String,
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
    pub(super) fn full(&self) -> bool {
        self.view != View::Arrangement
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
        let Some(rx) = &self.task else { return };
        match rx.try_recv() {
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                ui.ctx().request_repaint_after(Duration::from_millis(150));
                return;
            }
            Ok(Ok(v)) => {
                self.report = format!(
                    "{}\n\n{}",
                    v["message"].as_str().unwrap_or("No response"),
                    v["actions"].as_str().unwrap_or("")
                )
            }
            _ => self.report = "Connection interrupted. Check the project before retrying.".into(),
        }
        self.grant = None;
        self.task = None;
    }
    fn connection_panel(&mut self, ui: &mut Ui, s: &mut Session, id: Option<u32>) {
        let title = s.source().and_then(|p| p.file_name()).and_then(|n| n.to_str()).unwrap_or("Unsaved project");
        ui.label(format!("Tab {} · {title}", id.unwrap_or_default()));
        if !self.access {
            ui.small("Editor access off · Enable AI agents in Settings");
        } else if self.pending_connections > 0 {
            ui.small("Waiting for connection approval in the editor");
        } else {
            ui.small(format!("Editor ready · {} MCP clients · External host status unknown", self.clients));
        }
        if button_if(ui, "Check local MCP", self.access && self.probe.is_none() && self.task.is_none() && id.is_some())
            .on_hover_text("Read this tab and local takes once. No provider call or edits.")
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
                self.target = id;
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
    fn control(&mut self, ui: &mut Ui, s: &mut Session, id: Option<u32>, name: &str, ready: bool) {
        ui.heading("Live control");
        ui.label("Describe an edit to this project. Each successful change can be undone in Arrangement.");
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
        }
        ui.small("Shares request, track names, levels, device names and clip timing. Up to 12 edits to mixer, track names, clip enable, built-in effects and transport. Uses your plan or credits.");
        if check_box(ui, "Allow this task", self.consent).clicked() {
            self.consent = !self.consent;
        }
        let can = ready
            && self.access
            && self.probe.is_none()
            && self.consent
            && self.task.is_none()
            && !self.goal.trim().is_empty()
            && id.is_some()
            && !s.comparing_mix();
        if button_if(ui, &format!("Run with {name}"), can).clicked() {
            self.consent = false;
            if let Ok(info) = s.execute("project.info", &json!({})) {
                let main =
                    s.project().main_channel().map(|m| m.devices.iter().map(|d| d.name.clone()).collect::<Vec<_>>());
                let mut bytes = [0; 16];
                if getrandom::fill(&mut bytes).is_err() {
                    self.report = "Could not create a private task key.".into();
                    return;
                };
                let key = format!("{:032x}", u128::from_le_bytes(bytes));
                let payload = json!({"op":"control","task_key":key,"consent":true,"provider":name,"request":self.goal,"project":id,"editor":info["editor_instance"],"identity":info["project_id"],"source":info["source"],"main":main});
                let (tx, rx) = channel();
                if std::thread::Builder::new()
                    .name("studio-controller".into())
                    .spawn(move || {
                        let _ = tx.send(review(payload));
                    })
                    .is_ok()
                {
                    self.grant = Some((key, std::time::Instant::now()));
                    self.target = id;
                    self.task = Some(rx);
                    self.report = "Connecting to this project with one-task MCP access.".into();
                    ui.ctx().request_repaint();
                } else {
                    self.report = "Could not launch agent.".into();
                }
            }
        }
        ui.separator();
        if let Some(tab) = self.target {
            ui.strong(format!("Task record   /   Project {tab}"));
        }
        egui::ScrollArea::vertical().id_salt("live-log").show(ui, |ui| {
            ui.label(&self.report);
        });
    }
    fn chain(&mut self, ui: &mut Ui, s: &mut Session, studio: &mut studio::Studio) {
        ui.heading("Signal chain");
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
        ui.heading("Parameters");
        let Some(d) = s.project().main_channel().and_then(|m| m.devices.get(index)) else {
            ui.small("Select a Main device.");
            return;
        };
        ui.strong(&d.name);
        let Ok(device) = s.execute("device.read", &json!({"track":"main","device":index})) else { return };
        egui::ScrollArea::vertical().id_salt(("parameters",index)).show(ui,|ui|{
            let mut count=0;
            for p in device["params"].as_array().into_iter().flatten(){
                let (Some(id),Some(value))=(p["id"].as_str(),p["normalized"].as_f64()) else {continue};
                count+=1;
                ui.push_id(id,|ui|{
                    ui.label(format!("{}   {:.3} {}",p["name"].as_str().unwrap_or(id),p["value"].as_f64().unwrap_or_default(),p["unit"].as_str().unwrap_or("")));
                    ui.horizontal(|ui|{
                        let step=match p["kind"].as_str(){Some("toggle")=>1.,Some("integer"|"choice")=>1./(p["max"].as_f64().unwrap_or(1.)-p["min"].as_f64().unwrap_or_default()).max(1.),_=>0.01};
                        for (label,delta) in [("−", -step),("+",step)]{
                            if button(ui,label).clicked(){studio.insert=Some(("device.setParam",json!({"track":"main","device":index,"param":id,"normalized":(value+delta).clamp(0.,1.)})));}
                        }
                        meter(ui,value as f32);
                    });
                });
            }
            if count==0{ui.label("Use the device editor in Arrangement for hosted controls.");}
        });
    }
}
fn meter(ui: &mut Ui, fraction: f32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width().max(8.), 6.), egui::Sense::hover());
    ui.painter().rect_filled(rect, 2., ui.visuals().extreme_bg_color);
    let mut active = rect;
    active.max.x = rect.min.x + rect.width() * fraction.clamp(0., 1.);
    ui.painter().rect_filled(active, 2., ui.visuals().selection.bg_fill);
}
mod transport;
use transport::strip;
fn workspace_columns(width: f32) -> usize {
    // Each pane needs room for its input fields, action row and gutter.
    (width / 370.).floor().clamp(1., 3.) as usize
}

fn workspace_sections(ui: &mut Ui, view: View, mut draw: impl FnMut(&mut Ui, usize)) {
    let height = ui.available_height().max(320.);
    let layout = egui::Layout::top_down(egui::Align::Min);
    ui.with_layout(layout, |ui| {
        ui.spacing_mut().item_spacing = egui::vec2(8., 6.);
        egui::ScrollArea::vertical().id_salt(("studio-page", view)).auto_shrink([false, false]).show(ui, |ui| {
            let columns = workspace_columns(ui.available_width());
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
                    });
                    used = used.max(child.min_rect().height());
                }
                ui.allocate_space(egui::vec2(width, used));
            }
        });
    });
}

impl Engineer {
    pub(in crate::app) fn connection_state(&mut self, enabled: bool, pending: usize, clients: usize) {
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
    pub(in crate::app) fn consume_task(&mut self, key: &str, active: Option<u32>) -> bool {
        let w = &mut self.workspace;
        (w.task.is_some() || w.probe.is_some())
            && w.target.is_some()
            && w.target == active
            && w.grant.take_if(|(expected, issued)| expected == key && issued.elapsed().as_secs() < 220).is_some()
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
        self.workspace.receive(ui);
        egui::Panel::top("studio-nav").exact_size(34.).show(ui, |ui| {
            ui.spacing_mut().item_spacing = egui::vec2(6., 4.);
            egui::ScrollArea::horizontal().id_salt("studio-tabs").show(ui, |ui| {
                ui.horizontal_centered(|ui| {
                    if ui.available_width() >= 560. {
                        ui.strong("Pressure Studio");
                        ui.separator();
                    }
                    for (page, title) in [
                        (View::Arrangement, "Arrangement"),
                        (View::Generation, "Generation"),
                        (View::Agents, "Agents"),
                        (View::Mastering, "Mastering"),
                    ] {
                        if choice_word(ui, title, title, self.workspace.view == page).clicked() {
                            if visible(ui.ctx()) {
                                toggle(ui.ctx());
                            }
                            self.workspace.view = page;
                            self.workspace.consent = false;
                            if page == View::Mastering {
                                self.studio.refresh_plugins = true;
                                self.studio.filter.clear();
                            }
                        }
                    }
                    if self.workspace.task.is_some() {
                        ui.label("MCP active");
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
                });
            })
        });
    }
    pub(super) fn full_page(
        &mut self,
        ui: &mut Ui,
        s: &mut Session,
        id: Option<u32>,
        drag: &mut Option<Vec<BrowserItem>>,
    ) -> bool {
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
        self.studio.poll(ui);
        self.suno.poll(ui.ctx());
        let mut changed = strip(ui, s, &mut self.workspace);
        if s.arrangement_versions().1.is_some() {
            ui.label("Return to Current in F10 to resume editing.");
            return changed;
        }
        ui.add_space(6.);
        let view = self.workspace.view;
        workspace_sections(ui, view, |ui, section| match (view, section) {
            (View::Generation, 0) => {
                ui.heading("Suno library");
                self.suno.draw(ui, drag, &mut self.studio.add);
            }
            (View::Generation, 1) => {
                ui.heading("Stem import");
                self.studio.stems(ui);
            }
            (View::Generation, 2) => {
                ui.heading("Create audio");
                self.studio.create(ui);
            }
            (View::Agents, 0) => {
                ui.heading("Agent connection");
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
                ui.heading("Project tracks");
                if let Ok(tracks) = s.execute("project.tracks", &json!({})) {
                    egui::ScrollArea::vertical().id_salt("studio-tracks").show(ui, |ui| {
                        for track in tracks.as_array().into_iter().flatten() {
                            ui.strong(format!("{}   {}", track["id"], track["name"].as_str().unwrap_or("Track")));
                            ui.small(format!(
                                "{:.1} dB   /   {} clips   {} {}",
                                track["volume_db"].as_f64().unwrap_or(-150.),
                                track["arrangement_clips"],
                                if track["mute"] == true { "Muted" } else { "" },
                                if track["solo"] == true { "Solo" } else { "" }
                            ));
                            ui.separator();
                        }
                    });
                }
            }
            (View::Agents, 2) => {
                ui.heading("Mix review");
                changed |= self.mix_review(ui, s, self.identity, false);
            }
            (View::Mastering, 0) => {
                self.workspace.chain(ui, s, &mut self.studio);
            }
            (View::Mastering, 1) => {
                self.workspace.parameters(ui, s, &mut self.studio);
            }
            (View::Mastering, 2) => {
                ui.heading("Plug-in library");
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

    #[test]
    fn studio_task_requires_active_project_and_fresh_single_use_grant() {
        let mut engineer = Engineer::default();
        let (_tx, rx) = channel();
        engineer.workspace.task = Some(rx);
        engineer.workspace.target = Some(7);
        engineer.workspace.grant = Some(("secret".into(), std::time::Instant::now()));
        assert!(!engineer.consume_task("wrong", Some(7)));
        assert!(!engineer.consume_task("secret", Some(9)));
        assert!(engineer.consume_task("secret", Some(7)));
        assert!(!engineer.consume_task("secret", Some(7)));
        engineer.workspace.grant = Some(("old".into(), std::time::Instant::now() - Duration::from_secs(221)));
        assert!(!engineer.consume_task("old", Some(7)));
        engineer.workspace.task = None;
        assert!(!engineer.consume_task("old", Some(7)));
    }
}
