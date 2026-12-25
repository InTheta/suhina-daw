// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A self-contained, local comparison in a new project. No provider worker.
use super::*;
use crate::{
    App,
    app::{OpenAs, Status},
};
use std::path::{Path, PathBuf};
use suhina_media::write::{AudioFileSpec, WriteMode, write_audio_file};
use suhina_session::{OpenOptions, Projects, blank_project_with};

mod music;
#[cfg(test)]
mod qa;
type Target = (u32, u64);
const COLORS: [[u8; 3]; 6] =
    [[251, 146, 111], [255, 186, 104], [242, 208, 116], [111, 223, 184], [119, 191, 244], [187, 163, 252]];
type Peaks = Vec<(&'static str, Vec<f32>)>;
type Built = Result<(Session, Peaks, Staging), String>;

// The worker owns only this new directory, never a user-supplied path.
// Keep the files only once the editor actually accepts the session.
struct Staging(Option<PathBuf>);
impl Drop for Staging {
    fn drop(&mut self) {
        if let Some(dir) = self.0.take() {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

#[derive(Default)]
pub(super) struct Demo {
    pub(super) requested: bool,
    pending: Option<Receiver<Built>>,
    origin: Option<Target>,
    pub(super) owner: Option<Target>,
    peaks: Peaks,
    error: Option<String>,
}
impl Demo {
    pub(super) fn busy(&self) -> bool {
        self.pending.is_some()
    }
    pub(super) fn active(&self, id: Option<u32>, s: &Session) -> bool {
        self.owner == id.map(|p| (p, s.studio_identity())) && self.owner.is_some()
    }
    pub(super) fn stems(&self, ui: &mut Ui, position: f32) {
        ui.heading("Original stems");
        ui.small("132 BPM    /    16 bars    /    Stereo 48 kHz");

        let ink = ui.visuals().strong_text_color();
        for ((name, values), [r, g, b]) in self.peaks.iter().zip(COLORS) {
            let accent = egui::Color32::from_rgb(r, g, b);
            ui.add_space(5.);
            ui.colored_label(accent, egui::RichText::new(*name).strong());
            let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width().max(1.), 44.), egui::Sense::hover());
            let paint = ui.painter_at(rect);
            paint.rect_filled(rect, 3., ui.visuals().extreme_bg_color);
            let cursor = rect.left() + position.clamp(0., 1.) * rect.width();
            let step = rect.width() / values.len().max(1) as f32;
            let peak = values.iter().copied().fold(0.001f32, f32::max);
            for (i, value) in values.iter().enumerate() {
                let x = rect.left() + (i as f32 + 0.5) * step;
                let height = (value / peak).sqrt() * 19. + 0.5;
                let color = if x < cursor { ink } else { accent };
                paint.vline(
                    x,
                    rect.center().y - height..=rect.center().y + height,
                    egui::Stroke::new((step * 0.78).max(1.), color),
                );
            }
            if position > 0. {
                paint.vline(cursor, rect.y_range(), egui::Stroke::new(1.5, ink));
            }
        }
        ui.small("Open Arrangement to edit individual tracks.");
    }
    pub(super) fn message(&self) -> Option<&str> {
        self.error.as_deref()
    }
}

fn build(dir: &Path) -> Built {
    let staging = Staging(Some(dir.to_path_buf()));
    let stems = music::synthesize();
    let mut peaks = Vec::new();
    let mut paths = Vec::new();
    for (name, audio) in stems {
        let bins = audio
            .chunks(audio.len().div_ceil(256))
            .map(|chunk| chunk.as_flattened().iter().fold(0f32, |m, v| m.max(v.abs())))
            .collect();
        peaks.push((name, bins));
        let path = dir.join(format!("{name}.wav"));
        write_audio_file(
            &path,
            audio.as_flattened(),
            &AudioFileSpec::float_wav(48000),
            WriteMode::Export { overwrite: false },
        )
        .map_err(|e| e.to_string())?;
        paths.push(path);
    }
    let mut s = Session::new(blank_project_with(false));
    let ids = s.project().tracks.iter().map(|t| t.id.0).collect::<Vec<_>>();
    s.execute("transport.setTempo", &json!({"bpm":132})).map_err(|e| e.to_string())?;
    s.execute("clip.addFiles", &json!({"paths":paths,"separate":true,"requireAll":true,"start":0,"warp":"off"}))
        .map_err(|e| e.to_string())?;
    s.execute("track.delete", &json!({"tracks":ids})).map_err(|e| e.to_string())?;
    for ((name, _), [r, g, b]) in peaks.iter().zip(COLORS) {
        let color = format!("#{r:02x}{g:02x}{b:02x}");
        s.execute("track.setColor", &json!({"track":name,"color":color})).map_err(|e| e.to_string())?;
    }
    // Ordinary saves keep absolute fallback paths for relinking. A shareable
    // example only needs the six neighboring WAVs, never a local account name.
    let path = dir.join("Night Signal.suhina");
    let mut project = s.project().clone();
    for lane in project.contents.iter_mut().flat_map(|c| &mut c.lanes) {
        let suhina_engine::model::LaneData::Audio(region) = &mut lane.data else { continue };
        let file = Path::new(&region.file);
        if !paths.iter().any(|p| p == file) {
            return Err("Unexpected demo media".into());
        }
        region.file = file.file_name().and_then(|v| v.to_str()).ok_or("Missing demo media")?.to_owned();
        region.absolute_file = None;
    }
    suhina_project_file::write_file(&path, &project).map_err(|e| e.to_string())?;
    drop(s);
    let (session, warnings) =
        Projects::new().open_path(&path, OpenOptions { audio: true }).map_err(|e| e.to_string())?;
    if !warnings.is_empty() || session.project().tracks.len() != 6 || session.loaded_audio_paths().len() != 6 {
        return Err(format!("Could not reopen all six stems. {}", warnings.join(" ")));
    }
    Ok((session, peaks, staging))
}

fn prepare(root: PathBuf) -> Built {
    use std::fs;
    let mut bytes = [0; 8];
    getrandom::fill(&mut bytes).map_err(|_| "Cannot allocate a demo ID")?;
    fs::create_dir_all(&root).map_err(|e| e.to_string())?;
    let dir = root.join(format!("Night Signal {:016x}", u64::from_le_bytes(bytes)));
    fs::create_dir(&dir).map_err(|e| e.to_string())?;
    for (name, text) in
        [("README.md", include_str!("demo/README.md")), ("LICENSE-CC0.txt", include_str!("demo/LICENSE-CC0.txt"))]
    {
        fs::write(dir.join(name), text).map_err(|e| e.to_string())?;
    }
    build(&dir)
}

impl App {
    fn demo_available(&self) -> Result<(), String> {
        let e = &self.engineer;
        if !self.studio_enabled()
            || self.settings_open
            || self.dialog_holds_actions()
            || e.assistant.locked()
            || e.master.monitor_open()
            || e.cue_owner.is_some()
            || self.browser.preview_pending()
            || self.browser.previewing.is_some()
            || self
                .session()
                .is_some_and(|s| master::blocked(s) || s.player().is_some_and(|p| p.preview_monitor().playing()))
        {
            return Err("Finish playback, previews and open reviews before opening Night Signal.".into());
        }
        self.projects.ensure_output_can_close().map_err(|e| e.to_string())
    }

    fn begin_demo(&mut self) -> Result<(), String> {
        if self.engineer.demo.busy() {
            return Err("Night Signal is already loading".into());
        }
        self.demo_available()?;
        if let Some(owner) = self.engineer.demo.owner
            && self.projects.get(suhina_session::ProjectId(owner.0)).is_some_and(|s| s.studio_identity() == owner.1)
        {
            return Err("Night Signal is already open. Select its tab and choose Mastering.".into());
        }
        let ctx = self.frame_ctx.clone().ok_or("Editor is starting")?;
        let root =
            self.projects.file_library_mut().settings().ok_or("No local settings folder")?.join("Pressure Demos");
        let (tx, rx) = channel();
        std::thread::Builder::new()
            .name("night-signal".into())
            .spawn(move || {
                let _ = tx.send(prepare(root));
                ctx.request_repaint();
            })
            .map_err(|e| e.to_string())?;
        self.engineer.demo = Demo { origin: self.studio_target(), pending: Some(rx), ..Demo::default() };
        Ok(())
    }

    fn finish_demo(&mut self, result: Built) -> Result<(), String> {
        let (s, peaks, mut staging) = result?;
        if self.engineer.demo.origin != self.studio_target() {
            return Err("Tab changed while loading Night Signal".into());
        }
        self.demo_available()?;
        let id = self.open_project(s, &[], OpenAs::NewTab).ok_or("Cannot open a new demo tab")?;
        staging.0 = None;
        self.engineer.demo.peaks = peaks;
        self.engineer.demo.owner = self.studio_target();
        self.engineer.assistant = Default::default();
        self.status = if self.projects.audio_system().is_some() {
            match self.projects.open_output(Some(id)) {
                Ok(Some(n)) => Status::Hint(n),
                Err(e) => Status::Error(e.to_string()),
                _ => Status::Done("Night Signal · 6 stems · 132 BPM".into()),
            }
        } else {
            Status::Done("Night Signal".into())
        };
        self.shown = crate::app::View::Arrangement;
        if let Some(ctx) = self.frame_ctx.clone() {
            self.engineer.show_demo(&ctx);
        }
        Ok(())
    }

    pub(in crate::app) fn poll_demo(&mut self) {
        let result = if std::mem::take(&mut self.engineer.demo.requested) {
            if self.engineer.demo.owner.is_some() && self.engineer.demo.owner == self.studio_target() {
                if let Some(ctx) = self.frame_ctx.clone() {
                    self.engineer.show_demo(&ctx);
                }
                Ok(())
            } else {
                self.begin_demo()
            }
        } else if let Some(rx) = &self.engineer.demo.pending {
            let built = match rx.try_recv() {
                Ok(r) => r,
                Err(std::sync::mpsc::TryRecvError::Empty) => return,
                Err(_) => Err("Demo preparation stopped".into()),
            };
            self.engineer.demo.pending = None;
            self.finish_demo(built)
        } else {
            return;
        };
        if let Err(e) = result {
            self.status = Status::Error(e.clone());
            self.engineer.demo.error = Some(e);
        }
        if let Some(ctx) = &self.frame_ctx {
            ctx.request_repaint();
        }
    }

    #[cfg(test)]
    fn wait_demo(&mut self) {
        let r = self.engineer.demo.pending.take().unwrap().recv().unwrap();
        let (tx, rx) = channel();
        assert!(tx.send(r).is_ok());
        self.engineer.demo.pending = Some(rx);
        self.poll_demo();
    }

    pub(super) fn demo_command(&mut self, target: Target, id: &str, params: &Value) -> Result<Value, String> {
        if id == "studio.demoControl" {
            if self.engineer.demo.owner != Some(target) || !self.engineer.mastering_open() {
                return Err("Open Night Signal in Mastering first".into());
            }
            let s = self.projects.session_mut(None).map_err(|e| e.to_string())?;
            let e = &mut self.engineer;
            e.assistant.poll(s, &mut e.master);
            let mut r = e.assistant.demo_control(s, &mut e.master, params)?;
            r["project"] = json!(target.0);
            if let Some(ctx) = &self.frame_ctx {
                ctx.request_repaint();
            }
            return Ok(r);
        }
        if params != &json!({}) {
            return Err("Use empty parameters".into());
        }
        if id == "studio.demoOpen" {
            self.begin_demo()?;
        }
        let d = &self.engineer.demo;
        let state = if d.busy() {
            "preparing"
        } else if d.owner == Some(target) {
            "ready"
        } else if d.error.is_some() {
            "failed"
        } else {
            "idle"
        };
        Ok(json!({"project":target.0,"state":state,"pending":d.busy(),"error":d.error,"name":"Night Signal"}))
    }
}
