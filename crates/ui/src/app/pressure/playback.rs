// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later
//! Opt-in desktop playback capture. All aggregation and file I/O run outside the callback.
mod trace;
use super::{Context, Duration, Engineer, Instant, Session, Value, json};
use crate::app::View;
use std::path::PathBuf;
use suhina_engine::model::TrackId;

pub(super) fn p95(samples: &mut [u64]) -> u64 {
    let Some(rank) = samples.len().checked_sub(1 + samples.len() / 20) else { return 0 };
    *samples.select_nth_unstable(rank).1
}

pub(in crate::app) struct Benchmark {
    output: PathBuf,
    project: PathBuf,
    scenario: String,
    view: String,
    warmup: Duration,
    duration: Duration,
    launched: Option<Instant>,
    running: Option<Instant>,
    baseline: Option<Baseline>,
    frames: Vec<u64>,
    renderer_load: Vec<u64>,
    defer_snapshot: bool,
    trace_state: bool,
    identity: Option<(u64, u64)>,
}

struct Baseline {
    start: Instant,
    counters: [u64; 4],
    output: suhina_session::OutputInfo,
    devices: Vec<Value>,
    trace: Option<trace::Trace>,
}

impl Benchmark {
    pub(super) fn from_env() -> Option<Self> {
        let output = PathBuf::from(std::env::var_os("PRESSURE_BENCH_OUTPUT")?);
        let project = PathBuf::from(std::env::var_os("PRESSURE_BENCH_PROJECT")?).canonicalize().ok()?;
        let view = std::env::var("PRESSURE_BENCH_VIEW").ok()?;
        if output.exists() || !output.is_absolute() || !matches!(view.as_str(), "arrangement" | "mastering") {
            return None;
        }
        let seconds = |name, default| {
            std::env::var(name)
                .ok()
                .map_or(Some(default), |v| v.parse::<u64>().ok())
                .filter(|v| (1..=600).contains(v))
                .map(Duration::from_secs)
        };
        Some(Self {
            output,
            project,
            scenario: std::env::var("PRESSURE_BENCH_SCENARIO").ok()?,
            view,
            warmup: seconds("PRESSURE_BENCH_WARMUP", 10)?,
            duration: seconds("PRESSURE_BENCH_SECONDS", 60)?,
            launched: None,
            identity: None,
            trace_state: std::env::var("PRESSURE_BENCH_TRACE").as_deref() == Ok("1"),
            running: None,
            baseline: None,
            frames: Vec::new(),
            renderer_load: Vec::new(),
            defer_snapshot: std::env::var("PRESSURE_BENCH_DEFER_SNAPSHOT").as_deref() == Ok("1"),
        })
    }

    fn tick(&mut self, s: &mut Session, now: Instant) -> Result<Option<Value>, String> {
        let Some(launch) = self.launched else {
            let source = s.source().ok_or("No project source")?;
            if source.canonicalize().ok().as_ref() != Some(&self.project) || s.has_unsaved_changes() {
                return Err("Expected an unmodified benchmark project".into());
            }
            if self.trace_state && (self.scenario != "ozone" || self.defer_snapshot) {
                return Err("Trace needs a normal hosted playback run".into());
            }
            self.identity = Some((s.studio_identity(), s.change_count()));
            self.project = source.to_owned();
            s.execute("transport.play", &json!({})).map_err(|e| e.to_string())?;
            self.launched = Some(now);
            return Ok(None);
        };
        let tracing = self.baseline.as_ref().is_some_and(|b| b.trace.is_some());
        if self.identity != Some((s.studio_identity(), s.change_count()))
            || s.source() != Some(self.project.as_path())
            || s.has_unsaved_project_edits()
            || (!tracing && s.has_unsaved_changes())
        {
            return Err("Project changed during measurement".into());
        }
        if self.defer_snapshot {
            s.rack_mut().postpone_benchmark_snapshot();
        }
        let player = s.player().ok_or("No player")?;
        if !player.monitor().running() {
            if self.running.is_none() && now.duration_since(launch) < Duration::from_secs(10) {
                return Ok(None);
            }
            return Err("Transport is not running".into());
        }
        let running = *self.running.get_or_insert(now);
        if now.duration_since(running) < self.warmup
            || self.baseline.as_ref().is_some_and(|base| now.duration_since(base.start) < self.duration)
        {
            return Ok(None);
        }
        let trace = if self.trace_state && self.baseline.is_none() { Some(trace::Trace::begin(s)?) } else { None };
        let initial = self.baseline.is_none().then(|| main_devices(s));
        let player = s.player().ok_or("No player")?;
        let o = player.output_info().ok_or("No active output")?;
        if o.failed {
            return Err("Output device failed".into());
        }
        let counts = [o.underruns, player.plugin_misses().0, player.plugin_time().0, o.render_misses];
        let Some(base) = &self.baseline else {
            player.reset_callback_stats();
            self.baseline = Some(Baseline {
                start: Instant::now(),
                counters: counts,
                output: o,
                devices: initial.unwrap_or_default(),
                trace,
            });
            return Ok(None);
        };
        if o.host != base.output.host
            || o.device != base.output.device
            || o.sample_rate != base.output.sample_rate
            || o.engine_block != base.output.engine_block
            || o.buffer_frames != base.output.buffer_frames
        {
            return Err("Audio settings changed during measurement".into());
        }
        if o.callback_count == 0 || self.frames.is_empty() || counts.iter().zip(base.counters).any(|(n, b)| *n < b) {
            return Err("Missing samples or audio counters reset".into());
        }
        if self.frames.len() >= 1_000_000 {
            return Err("UI sample limit reached".into());
        }
        let [underruns, late, busy, render] = std::array::from_fn(|i| counts[i] - base.counters[i]);
        let mut devices = main_devices(s);
        measured_blocks(&base.devices, &mut devices)?;
        let delay: u64 = devices
            .iter()
            .filter(|d| d["enabled"] == true && d["plugin_status"] == "running")
            .filter_map(|d| d["plugin_delay_frames"].as_u64())
            .sum();
        let diagnostics = base.trace.as_ref().map(|t| t.finish(s)).transpose()?;
        Ok(Some(json!({
            "snapshot_trace":diagnostics,
            "ok": true, "error": null, "measured_seconds": now.duration_since(base.start).as_secs_f64(),
            "requested_sample_rate": o.requested_sample_rate, "requested_buffer_frames": o.requested_buffer_frames,
            "sample_rate": o.sample_rate, "buffer_frames": o.buffer_frames, "block_frames": o.engine_block,
            "driver": o.host, "device": o.device, "fallback": o.fallback, "output_latency_ms": o.latency_ms,
            "underruns": underruns, "plugin_misses": late, "plugin_unsent": busy, "render_misses": render,
            "callbacks": o.callback_count, "callback_deadline_misses": o.callback_deadline_misses,
            "callback_p95_us": o.callback_p95_us, "callback_p99_us": o.callback_p99_us, "callback_max_us": o.callback_max_us,
            "renderer_load_p95_percent":(!self.renderer_load.is_empty()).then(||p95(&mut self.renderer_load) as f64/10.),
            "ui_work_us":self.frames.iter().copied().fold(0u64,u64::saturating_add),
            "ui_over_16ms":self.frames.iter().filter(|&&v|v>16000).count(),
            "ui_frames": self.frames.len(), "ui_frame_max_us": self.frames.iter().max().copied(), "ui_frame_p95_us": p95(&mut self.frames),
            "main_devices": devices, "plugin_delay_frames": delay
        })))
    }

    fn finish_copy(&mut self, s: &mut Session) -> Result<(), String> {
        if self.identity != Some((s.studio_identity(), s.change_count())) || s.source() != Some(self.project.as_path())
        {
            return Err("Target changed".into());
        }
        s.execute("transport.stop", &json!({})).map_err(|e| e.to_string())?;
        let dir = self.output.with_extension("snapshot");
        std::fs::create_dir(&dir).map_err(|e| e.to_string())?;
        self.project = s.save(&dir.join("observed.suhina"), false).map_err(|e| e.to_string())?;
        if s.has_unsaved_changes() {
            return Err("Hosted state changed again during save".into());
        }
        Ok(())
    }

    fn publish(&self, mut report: Value) -> std::io::Result<()> {
        report["scenario"] = json!(self.scenario);
        report["view"] = json!(self.view);
        report["warmup_seconds"] = json!(self.warmup.as_secs());
        report["periodic_snapshot_deferred"] = json!(self.defer_snapshot);
        report["seconds"] = json!(self.duration.as_secs());
        serde_json::to_writer(std::fs::File::create_new(&self.output)?, &report)?;
        Ok(())
    }
}

fn main_devices(s: &mut Session) -> Vec<Value> {
    let mut devices = s
        .project()
        .main_channel()
        .into_iter()
        .flat_map(|m| &m.devices)
        .map(|d| json!({"id":d.id.0, "name":d.name, "enabled":d.enabled}))
        .collect::<Vec<_>>();
    for (index, d) in devices.iter_mut().enumerate() {
        let report = s.plugin_report(TrackId::MAIN, index);
        d["plugin_status"] = json!(report.as_ref().map(|r| r.status.name()));
        d["plugin_name"] = json!(report.as_ref().and_then(|r| r.plugin.as_ref()).map(|p| &p.0));
        d["plugin_blocks"] = json!(report.as_ref().map(|r| r.blocks));
        d["plugin_state_refused"] = json!(report.as_ref().is_some_and(|r| r.state_refused.is_some()));
        d["plugin_delay_frames"] = json!(report.as_ref().map(|r| r.latency));
    }
    devices
}

fn measured_blocks(before: &[Value], after: &mut [Value]) -> Result<(), String> {
    if before.len() != after.len() {
        return Err("Main chain changed during measurement".into());
    }
    for (start, end) in before.iter().zip(after) {
        if ["id", "enabled", "plugin_status", "plugin_name", "plugin_delay_frames", "plugin_state_refused"]
            .iter()
            .any(|&key| start[key] != end[key])
        {
            return Err("Main device changed during measurement".into());
        }
        if let Some(n) = end["plugin_blocks"].as_u64() {
            let first = start["plugin_blocks"].as_u64().ok_or("Missing initial plug-in count")?;
            end["plugin_blocks"] = json!(n.checked_sub(first).ok_or("Plug-in counter reset")?);
        }
    }
    Ok(())
}

impl Engineer {
    pub(in crate::app) fn record_frame(&mut self, elapsed: Duration) {
        let us = u64::try_from(elapsed.as_micros()).unwrap_or(u64::MAX);
        if self.health.frames.len() >= 240 {
            self.health.frames.pop_front();
        }
        self.health.frames.push_back(us);
        if let Some(b) = &mut self.benchmark
            && b.baseline.is_some()
            && b.frames.len() < 1_000_000
        {
            b.frames.push(us);
        }
    }

    pub(in crate::app) fn benchmark_frame(&mut self, ctx: &Context, s: &mut Session, shown: &mut View) -> bool {
        let Some(mut b) = self.benchmark.take() else { return false };
        if b.baseline.is_some()
            && b.renderer_load.len() < 1_000_000
            && let Some(player) = s.player()
        {
            b.renderer_load.push(u64::from(player.cpu_monitor().load_milli()));
        }
        let start = b.launched.is_none();
        let mastering = b.view == "mastering";
        if start {
            *shown = View::Arrangement;
            self.studio.refresh_plugins = mastering;
        }
        let interaction = b.trace_state
            && ctx.input(|i| {
                i.events.iter().any(|e| {
                    matches!(
                        e,
                        egui::Event::Key { pressed: true, .. }
                            | egui::Event::PointerButton { pressed: true, .. }
                            | egui::Event::Text(_)
                    )
                })
            });
        let result = if interaction {
            Err("Input during isolated trace".into())
        } else if self.workspace.benchmark_view(mastering, start) && *shown == View::Arrangement && !super::visible(ctx)
        {
            b.tick(s, Instant::now())
        } else {
            Err("Workspace changed during measurement".into())
        };
        let mut report = match result {
            Ok(None) => {
                self.benchmark = Some(b);
                ctx.request_repaint_after(Duration::from_millis(100));
                return false;
            }
            Ok(Some(report)) => report,
            Err(e) => json!({"ok":false, "error":e}),
        };
        // Keep normal close protection. If the hosted processor dirtied the isolated
        // copy, preserve it in a fresh directory under the runner's temporary profile.
        // A failed save never clears the dirty flag or requests a close.
        if b.trace_state && report["ok"] == true && s.has_unsaved_changes() && !s.has_unsaved_project_edits() {
            match b.finish_copy(s) {
                Ok(()) => report["saved_disposable_state"] = json!(true),
                Err(e) => {
                    report["ok"] = json!(false);
                    report["error"] = json!(e);
                }
            }
        }
        if let Err(e) = b.publish(report) {
            eprintln!("Unable to write benchmark report: {e}");
        }
        if b.launched.is_some() && s.source() == Some(b.project.as_path()) && !s.has_unsaved_changes() {
            let _ = s.execute("transport.stop", &json!({}));
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nearest_rank_uses_only_observed_samples() {
        assert_eq!(p95(&mut []), 0);
        assert_eq!(p95(&mut [71]), 71);
        let mut times = (1..=100).rev().collect::<Vec<_>>();
        assert_eq!(p95(&mut times), 95);
        assert_eq!(p95(&mut [5, 1, 2, 3]), 5);
    }

    #[test]
    fn only_counts_blocks_after_warmup_and_rejects_restarted_plugins() {
        let before = [json!({"id":1, "plugin_status":"running", "plugin_blocks":25})];
        let mut after = before.clone();
        after[0]["plugin_blocks"] = json!(33);
        assert!(measured_blocks(&before, &mut after).is_ok());
        assert_eq!(after[0]["plugin_blocks"], 8);
        assert!(measured_blocks(&before, &mut after).is_err());
        after[0]["plugin_status"] = json!("crashed");
        assert!(measured_blocks(&before, &mut after).is_err());
    }

    #[test]
    fn rolling_frame_window_evicts_old_stalls() {
        let mut engineer = Engineer::default();
        for i in 0..260 {
            engineer.record_frame(Duration::from_micros(if i < 20 { 5000 } else { 1 }));
        }
        assert_eq!(engineer.health.frames.len(), 240);
        assert_eq!(p95(engineer.health.frames.make_contiguous()), 1);
    }
}
