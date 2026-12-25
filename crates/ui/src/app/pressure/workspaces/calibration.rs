// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later
//! Passive telemetry only. Never reconfigure the device, enable capture or reset counters.
use super::*;
use crate::App;
use suhina_session::OutputInfo;

#[derive(Default)]
pub(super) struct Reading {
    owner: Option<Target>,
    window: Option<Window>,
    result: Value,
    requested: bool,
}

struct Window {
    start: Instant,
    last: Instant,
    generation: u64,
    running: bool,
    initial: OutputInfo,
    previous: u64,
    output: Vec<f64>,
    input: Vec<f64>,
}

fn valid(o: &OutputInfo) -> bool {
    !o.failed
        && !o.fallback
        && o.sample_rate > 0
        && o.engine_block > 0
        && o.buffer_frames > 0
        && o.latency_ms.is_finite()
        && o.latency_ms > 0.
}

fn summary(values: &mut [f64]) -> Value {
    if values.is_empty() {
        return Value::Null;
    }
    values.sort_unstable_by(f64::total_cmp);
    let n = values.len();
    json!({"samples":n,"p50_ms":values[(n-1)/2],"p95_ms":values[n-1-n/20],"max_ms":values[n-1]})
}

impl Window {
    fn sample(
        &mut self,
        now: Instant,
        o: &OutputInfo,
        generation: u64,
        running: bool,
        input: Option<usize>,
    ) -> Result<Option<Value>, String> {
        let a = &self.initial;
        if !valid(o)
            || generation != self.generation
            || a.device != o.device
            || a.host != o.host
            || a.input != o.input
            || a.sample_rate != o.sample_rate
            || a.engine_block != o.engine_block
            || a.live != o.live
            || running != self.running
            || a.exclusive != o.exclusive
            || o.callback_count < self.previous
        {
            return Err("Audio route, monitoring, transport or counters changed".into());
        }
        self.last = now;
        if o.callback_count != self.previous {
            self.output.push(o.latency_ms);
            if let Some(frames) = input.filter(|n| *n > 0 && o.input.is_some()) {
                self.input.push(frames as f64 * 1000. / f64::from(o.sample_rate));
            }
            self.previous = o.callback_count;
        }
        let elapsed = now.duration_since(self.start);
        if elapsed < Duration::from_secs(10) {
            return Ok(None);
        }
        if self.output.len() < 30 || elapsed > Duration::from_secs(12) {
            return Err("Insufficient fresh audio readings".into());
        }
        let delta = |end: u64, start: u64| end.checked_sub(start).ok_or("Audio counters reset");
        let underruns = delta(o.underruns, a.underruns)?;
        let late = delta(o.callback_deadline_misses, a.callback_deadline_misses)?;
        let renders = delta(o.render_misses, a.render_misses)?;
        let input_misses = delta(o.input_underruns, a.input_underruns)?;
        Ok(Some(json!({"state":"complete","running":running,"seconds":elapsed.as_secs_f64(),
            "host":o.host,"device":o.device,"sampleRate":o.sample_rate,"engineBlock":o.engine_block,
            "callbackFrames":o.buffer_frames,"callbacks":o.callback_count-a.callback_count,
            "output":summary(&mut self.output),"input":summary(&mut self.input),"physical_loopback":false,
            "underruns":underruns,"callback_deadline_misses":late,"render_misses":renders,"input_underruns":input_misses})))
    }
}

impl Reading {
    pub(super) fn active(&self) -> bool {
        self.window.is_some() || self.requested
    }
    fn fail(&mut self, message: String) {
        self.window = None;
        self.result = json!({"state":"invalid","error":message});
    }
    fn status(&self, target: Target) -> Value {
        let mut r = if self.owner != Some(target) {
            json!({"state":"idle"})
        } else if let Some(w) = &self.window {
            json!({"state":"measuring","seconds":w.start.elapsed().as_secs_f64(),"samples":w.output.len()})
        } else {
            self.result.clone()
        };
        r["project"] = json!(target.0);
        r
    }
}

impl App {
    fn begin_calibration(&mut self, target: Target) -> Result<(), String> {
        let w = &self.engineer.workspace;
        if w.calibration.active() || w.latency.as_ref().is_some_and(latency::Proposal::review_pending) {
            return Err("Finish the current audio reading or review first".into());
        }
        let p = self.session().and_then(Session::player).ok_or("No active player")?;
        let initial = p.output_info().filter(valid).ok_or("Wait for a working output and try again")?;
        let now = Instant::now();
        let window = Window {
            start: now,
            last: now,
            generation: self.projects.outputs_opened(),
            running: p.monitor().running(),
            previous: initial.callback_count,
            initial,
            output: vec![],
            input: vec![],
        };
        self.engineer.workspace.calibration =
            Reading { owner: Some(target), window: Some(window), ..Reading::default() };
        if let Some(ctx) = &self.frame_ctx {
            ctx.request_repaint();
        }
        Ok(())
    }

    pub(super) fn calibration_command(&mut self, target: Target, id: &str, params: &Value) -> Result<Value, String> {
        if params != &json!({}) {
            return Err("Use empty parameters".into());
        }
        if id == "studio.latencyMeasure" {
            self.begin_calibration(target)?;
        }
        Ok(self.engineer.workspace.calibration.status(target))
    }

    pub(super) fn poll_calibration(&mut self) {
        if !self.engineer.workspace.calibration.active() {
            return;
        }
        let target = self.studio_target();
        if self.engineer.workspace.calibration.owner != target {
            self.engineer.workspace.calibration = Reading::default();
            return;
        }
        if std::mem::take(&mut self.engineer.workspace.calibration.requested)
            && let Some(t) = target
            && let Err(e) = self.begin_calibration(t)
        {
            self.engineer.workspace.calibration.fail(e);
            return;
        }
        let now = Instant::now();
        if let Some(ctx) = &self.frame_ctx {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        let generation = self.projects.outputs_opened();
        let state = &mut self.engineer.workspace.calibration;
        let Some(w) = state.window.as_mut() else { return };
        if now.duration_since(w.last) < Duration::from_millis(90) {
            return;
        }
        let Some(p) = self.projects.active().and_then(|id| self.projects.get(id)).and_then(Session::player) else {
            return state.fail("Player closed".into());
        };
        let Some(o) = p.output_info() else { return state.fail("Output unavailable".into()) };
        match w.sample(now, &o, generation, p.monitor().running(), p.input_delay_frames()) {
            Ok(Some(result)) => {
                state.window = None;
                state.result = result;
            }
            Err(e) => state.fail(e),
            Ok(None) => {}
        }
    }
}

impl Workspace {
    pub(super) fn audio_panel(&mut self, ui: &mut Ui, s: &Session, id: Option<u32>) {
        let Some(id) = id else { return };
        let target = (id, s.studio_identity());
        let r = &mut self.calibration;
        ui.horizontal_wrapped(|ui| {
            if button_if(ui, "Audio profiles", !r.active()).clicked() {
                latency::open_profiles(ui.ctx());
            }
            if button_if(ui, "Check latency", !r.active())
                .on_hover_text("Sample driver estimates for 10 seconds without changing playback or opening an input.")
                .clicked()
            {
                r.owner = Some(target);
                r.requested = true;
            }
        });
        if r.owner == Some(target) {
            if let Some(w) = &r.window {
                ui.small(format!("Checking latency  {:.1} / 10 s", w.start.elapsed().as_secs_f64()));
            } else if let Some(error) = r.result["error"].as_str() {
                ui.small(error);
            } else if let Some(ms) = r.result["output"]["p95_ms"].as_f64() {
                let input =
                    r.result["input"]["p95_ms"].as_f64().map_or("unavailable".to_owned(), |n| format!("{n:.1} ms"));
                ui.small(format!("Last check · {} Hz · output p95 {ms:.1} ms · input {input}", r.result["sampleRate"]));
                ui.small(format!(
                    "{} callbacks · {} underruns · {} missed deadlines",
                    r.result["callbacks"], r.result["underruns"], r.result["callback_deadline_misses"]
                ));
            }
        }
        ui.separator();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn setup() -> (Window, OutputInfo) {
        let initial = OutputInfo {
            sample_rate: 48000,
            engine_block: 256,
            buffer_frames: 480,
            latency_ms: 17.,
            ..Default::default()
        };
        let now = Instant::now();
        (
            Window {
                start: now,
                last: now,
                generation: 1,
                running: true,
                initial: initial.clone(),
                previous: 0,
                output: vec![],
                input: vec![],
            },
            initial,
        )
    }
    #[test]
    fn estimates_need_fresh_callbacks_and_never_fabricate_input() {
        let (mut w, mut o) = setup();
        for i in 1..100 {
            o.callback_count = i * 10;
            w.sample(w.start + Duration::from_millis(i * 100), &o, 1, true, None).unwrap();
        }
        o.underruns = 2;
        let r = w.sample(w.start + Duration::from_secs(10), &o, 1, true, None).unwrap().unwrap();
        assert_eq!(r["output"]["samples"], 99);
        assert_eq!(r["underruns"], 2);
        assert!(r["input"].is_null());
        assert_ne!(r["callbackFrames"], r["engineBlock"]);
    }
    #[test]
    fn timestamps_keep_input_separate_from_output() {
        let (mut w, mut o) = setup();
        o.input = Some("Test".into());
        w.initial.input.clone_from(&o.input);
        for i in 1..100 {
            o.callback_count = i * 10;
            w.sample(w.start + Duration::from_millis(i * 100), &o, 1, true, Some(240)).unwrap();
        }
        let r = w.sample(w.start + Duration::from_secs(10), &o, 1, true, None).unwrap().unwrap();
        assert_eq!(r["input"]["p95_ms"], 5.0);
        assert_eq!(r["output"]["p95_ms"], 17.0);
        assert_eq!(r["physical_loopback"], false);
    }

    #[test]
    fn reject_reopens_and_stalled_outputs() {
        let (mut w, o) = setup();
        assert!(w.sample(w.start, &o, 2, true, None).is_err());
        assert!(w.sample(w.start + Duration::from_secs(10), &o, 1, true, None).is_err());
    }
}
