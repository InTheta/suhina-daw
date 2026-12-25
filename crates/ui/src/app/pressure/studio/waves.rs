// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Per-take overview. Only the compact envelope crosses the worker boundary.
use super::*;
use egui::{Color32, Pos2, Rect, Stroke, vec2};
use std::path::Path;

const BINS: usize = 768;
type Wave = (PathBuf, Vec<f32>);

#[derive(Default)]
pub(super) struct Waves {
    reader: Option<Receiver<Wave>>,
    peaks: BTreeMap<PathBuf, Vec<f32>>,
    started: bool,
    last_seek: Option<std::time::Instant>,
}

fn envelope(samples: &[f32], channels: usize) -> Vec<f32> {
    let count = samples.len() / channels.max(1);
    if count == 0 || channels == 0 {
        return Vec::new();
    }
    let bins = count.min(BINS);
    let mut data = Vec::with_capacity(bins);
    for i in 0..bins {
        let lo = i * count / bins * channels;
        let hi = (i + 1) * count / bins * channels;
        data.push(samples[lo..hi].iter().fold(0f32, |high, v| high.max(v.abs())));
    }
    let top = data.iter().copied().fold(0f32, f32::max).max(0.0001);
    for v in &mut data {
        *v = (*v / top).clamp(0., 1.);
    }
    data
}

impl Waves {
    pub(super) fn update<'a>(&mut self, ui: Option<&Ui>, paths: impl Iterator<Item = &'a PathBuf>) {
        if !self.started {
            self.started = true;
            let files: Vec<_> = paths.take(128).cloned().collect();
            if !files.is_empty() {
                // The caller can disconnect after one MCP request. A worker must be
                // able to finish without another frame draining its bounded results.
                let (send, receive) = std::sync::mpsc::sync_channel(files.len());
                if std::thread::Builder::new()
                    .name("studio-waveforms".into())
                    .spawn(move || {
                        for file in files {
                            let data = suhina_media::decode_file(&file)
                                .map(|a| envelope(&a.samples, usize::from(a.channels)))
                                .unwrap_or_default();
                            if send.send((file, data)).is_err() {
                                break;
                            }
                        }
                    })
                    .is_ok()
                {
                    self.reader = Some(receive);
                }
            }
        }
        if let Some(reader) = &self.reader {
            loop {
                match reader.try_recv() {
                    Ok((file, peaks)) => {
                        self.peaks.insert(file, peaks);
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => {
                        if let Some(ui) = ui {
                            ui.ctx().request_repaint_after(Duration::from_millis(60));
                        }
                        break;
                    }
                    Err(_) => {
                        self.reader = None;
                        break;
                    }
                }
            }
        }
    }

    #[cfg(test)]
    pub(super) fn drain_test(&mut self) {
        if let Some(rx) = self.reader.take() {
            self.peaks.extend(rx);
        }
    }

    pub(super) fn get(&self, path: &Path) -> Option<&[f32]> {
        self.peaks.get(path).map(Vec::as_slice)
    }

    pub(super) fn strip(
        &mut self,
        ui: &mut Ui,
        file: Option<&Path>,
        seconds: f64,
        playing: Option<f64>,
        color: Color32,
        demo: bool,
    ) -> Option<f64> {
        let (rect, response) = ui.allocate_exact_size(
            vec2(ui.available_width().max(1.), 32.),
            if file.is_some() { egui::Sense::click_and_drag() } else { egui::Sense::hover() },
        );
        if !ui.is_rect_visible(rect) {
            return None;
        }
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 4., Color32::from_rgb(21, 23, 29));
        let area = rect.shrink2(vec2(5., 3.));
        let progress = playing.map(|s| (s / seconds.max(0.001)).clamp(0., 1.) as f32);
        let peaks = file.and_then(|path| self.get(path));
        let count = (area.width() / 2.5).clamp(1., BINS as f32) as usize;
        let mid = area.center().y;
        let base = color.gamma_multiply(if playing.is_some() { 0.68 } else { 0.9 });
        if demo || peaks.is_some_and(|p| !p.is_empty()) {
            for i in 0..count {
                let fraction = (i as f32 + 0.5) / count as f32;
                let x = area.left() + area.width() * fraction;
                let peak = if let Some(p) = peaks {
                    let lo = i * p.len() / count;
                    let hi = ((i + 1) * p.len() / count).max(lo + 1).min(p.len());
                    p[lo..hi].iter().copied().fold(0f32, f32::max)
                } else {
                    ((fraction * 337.).sin() * 0.5 + 0.5) * (fraction * 12.).sin().abs()
                };
                let h = (peak.sqrt() * area.height() * 0.49).max(0.6);
                let ink = if progress.is_some_and(|p| fraction <= p) { Color32::WHITE } else { base };
                painter.vline(x, mid - h..=mid + h, Stroke::new(1.55, ink));
            }
        } else {
            painter.hline(area.x_range(), mid, Stroke::new(1., base));
            painter.text(
                area.center(),
                egui::Align2::CENTER_CENTER,
                if self.reader.is_some() { "Reading waveform…" } else { "Waveform unavailable" },
                theme::ui_font(theme::TEXT_SMALL),
                Color32::LIGHT_GRAY,
            );
        }
        if let Some(p) = progress {
            let x = area.left() + area.width() * p;
            painter.vline(x, rect.y_range(), Stroke::new(1.6, Color32::WHITE));
        }
        file?;
        let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
        if let Some(pos) = response.interact_pointer_pos().or_else(|| response.hover_pos()) {
            let x = pos.x.clamp(area.left(), area.right().max(area.left()));
            let time = position(x, area, seconds);
            painter.vline(x, rect.y_range(), Stroke::new(1., Color32::WHITE));
            let label = clock(time);
            let marker = Rect::from_center_size(
                Pos2::new(x.clamp(rect.left() + 26., (rect.right() - 26.).max(rect.left() + 26.)), mid),
                vec2(50., 19.),
            );
            painter.rect_filled(marker, 3., Color32::BLACK);
            painter.text(
                marker.center(),
                egui::Align2::CENTER_CENTER,
                label,
                theme::mono_font(theme::TEXT_SMALL),
                Color32::WHITE,
            );
            let now = std::time::Instant::now();
            if response.clicked()
                || response.drag_started()
                || response.drag_stopped()
                || (response.dragged()
                    && self.last_seek.is_none_or(|last| now.duration_since(last) >= Duration::from_millis(70)))
            {
                self.last_seek = Some(now);
                return Some(time);
            }
        }
        None
    }
}

fn position(x: f32, area: Rect, duration: f64) -> f64 {
    (f64::from(((x - area.left()) / area.width().max(1.)).clamp(0., 1.)) * duration).min((duration - 0.01).max(0.))
}
pub(super) fn clock(secs: f64) -> String {
    format!("{}:{:02}.{}", secs as u64 / 60, secs as u64 % 60, (secs * 10.) as u64 % 10)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stereo_transients_and_scrub_endpoints() {
        let mut data = vec![0.; BINS * 4];
        data[3] = -0.8;
        data[BINS * 4 - 2] = 0.4;
        let env = envelope(&data, 2);
        assert_eq!(env.len(), BINS);
        assert_eq!(env[0], 1.);
        assert_eq!(env[BINS - 1], 0.5);
        let rect = Rect::from_min_size(Pos2::new(8., 0.), vec2(320., 20.));
        assert_eq!(position(168., rect, 180.), 90.);
        assert_eq!(position(0., rect, 180.), 0.);
        assert!(position(400., rect, 180.) < 180.);
    }
}
