// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A/B monitoring. One clock, one complementary crossfade before stereo resampling.
//! Immutable audio and fixed-size atomics are the only state shared with the callback.
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};
use suhina_dsp::resampler::{HALF_TAPS, Resampler};
use suhina_output::monitor::{Monitor, StereoSource};

type Audio = Arc<Vec<[f32; 2]>>;
const PLAY: u64 = 1 << 63;
const FRAME: u64 = !PLAY;

#[derive(Default)]
struct Controls {
    // Position in source frames plus play flag. A seek replaces both in one operation.
    transport: AtomicU64,
    weights: AtomicU64,
}

impl Controls {
    fn update(&self, side_b: bool, playing: bool, seek: Option<u64>, gain_a: f32, gain_b: f32) {
        let gain = if side_b { gain_b } else { gain_a };
        let bits = if gain.is_finite() { u64::from(gain.clamp(0., 4.).to_bits()) } else { 0 };
        self.weights.store(if side_b { bits << 32 } else { bits }, Ordering::Release);
        if let Some(at) = seek {
            self.transport.store(at | if playing { PLAY } else { 0 }, Ordering::Release);
        } else if playing {
            self.transport.fetch_or(PLAY, Ordering::Release);
        } else {
            self.transport.fetch_and(FRAME, Ordering::Release);
        }
    }
}

pub(super) struct Player {
    monitor: Monitor,
    controls: Arc<Controls>,
    rate: u32,
    length: u64,
}

impl Player {
    pub(super) fn new(a: Audio, b: Audio, rate: u32) -> Result<Self, String> {
        let length = a.len().min(b.len()) as u64;
        if length == 0 || !(8000..=384000).contains(&rate) {
            return Err("Comparison needs two overlapping tracks at 8–384 kHz".into());
        }
        let controls = Arc::new(Controls::default());
        let callback = controls.clone();
        let monitor = Monitor::open(move |output| Voice::new(a, b, rate, output, callback))?;
        Ok(Self { monitor, controls, rate, length })
    }

    pub(super) fn control(&mut self, side_b: bool, playing: bool, seek: Option<f64>, gain_a: f32, gain_b: f32) {
        let mut at =
            seek.filter(|s| s.is_finite()).map(|s| ((s * f64::from(self.rate)).round() as u64).min(self.length));
        if at.is_none() && playing && (self.controls.transport.load(Ordering::Acquire) & FRAME) >= self.length {
            at = Some(0);
        }
        self.controls.update(side_b, playing, at, gain_a, gain_b);
    }

    pub(super) fn position(&self) -> f64 {
        (self.controls.transport.load(Ordering::Acquire) & FRAME) as f64 / f64::from(self.rate)
    }

    pub(super) fn playing(&self) -> bool {
        !self.failed() && self.controls.transport.load(Ordering::Acquire) & PLAY != 0
    }

    pub(super) fn failed(&self) -> bool {
        self.monitor.failed()
    }
}

struct Voice {
    a: Audio,
    b: Audio,
    controls: Arc<Controls>,
    length: u64,
    from: u32,
    to: u32,
    converters: Option<[Resampler; 2]>,
    // Input can be ahead of the audible cursor by the resampler kernel.
    input: usize,
    cursor: u64,
    fraction: u64,
    observed: u64,
    running: bool,
    weights: [f32; 2],
    target: [f32; 2],
    remaining: u32,
    last: [f32; 2],
    previous: [f32; 2],
    fade: u32,
}

impl Voice {
    fn new(a: Audio, b: Audio, from: u32, to: u32, controls: Arc<Controls>) -> Self {
        let converters = (from != to).then(|| std::array::from_fn(|_| Resampler::new(f64::from(from), f64::from(to))));
        Self {
            length: a.len().min(b.len()) as u64,
            a,
            b,
            controls,
            from,
            to,
            converters,
            input: 0,
            cursor: 0,
            fraction: 0,
            observed: 0,
            running: false,
            weights: [0.; 2],
            target: [0.; 2],
            remaining: 0,
            last: [0.; 2],
            previous: [0.; 2],
            fade: 0,
        }
    }

    fn source_frame(&mut self) -> [f32; 2] {
        // At most 48 input frames per output plus the initial lookahead for 8–384 kHz.
        for _ in 0..(HALF_TAPS + 50) {
            let a = self.a.get(self.input).copied().unwrap_or_default();
            let b = self.b.get(self.input).copied().unwrap_or_default();
            let [ga, gb] = self.weights;
            let mixed: [f32; 2] = std::array::from_fn(|i| {
                let x = if ga == 0. {
                    b[i] * gb
                } else if gb == 0. {
                    a[i] * ga
                } else {
                    a[i] * ga + b[i] * gb
                };
                if x.is_finite() && (self.input as u64) < self.length { x } else { 0. }
            });
            let (consumed, written, out) = if let Some([left, right]) = &mut self.converters {
                let mut l = [0.];
                let mut r = [0.];
                let done = left.process_partial(&[f64::from(mixed[0])], &mut l);
                right.process_partial(&[f64::from(mixed[1])], &mut r);
                (done.consumed, done.written, [l[0] as f32, r[0] as f32])
            } else {
                (1, 1, mixed)
            };
            if consumed > 0 {
                self.input = self.input.saturating_add(1);
                if self.remaining > 0 {
                    for (weight, goal) in self.weights.iter_mut().zip(self.target) {
                        *weight += (goal - *weight) / self.remaining as f32;
                    }
                    self.remaining -= 1;
                }
            }
            if written > 0 {
                return out;
            }
        }
        [0.; 2]
    }
}

impl StereoSource for Voice {
    fn begin_buffer(&mut self) {
        self.observed = self.controls.transport.load(Ordering::Acquire);
        let at = self.observed & FRAME;
        let running = self.observed & PLAY != 0;
        let weights = self.controls.weights.load(Ordering::Acquire);
        let target = [f32::from_bits(weights as u32), f32::from_bits((weights >> 32) as u32)];
        if self.running != running || self.cursor != at {
            // Declick a pause, restart or scrub without advancing either paused track.
            self.previous = self.last;
            self.fade = self.to / 400;
            self.cursor = at;
            self.fraction = 0;
            self.input = at as usize;
            self.running = running;
            if let Some(pair) = &mut self.converters {
                for filter in pair {
                    filter.reset();
                }
            }
            self.target = target;
            self.weights = target;
            self.remaining = 0;
        } else if self.target != target {
            self.target = target;
            self.remaining = self.from / 100;
        }
    }

    fn frame(&mut self) -> [f32; 2] {
        let mut out = [0.; 2];
        if self.running && self.cursor < self.length {
            out = self.source_frame();
            let tail = ((self.length - self.cursor) as f32 / (self.from / 400) as f32).min(1.);
            out = out.map(|v| v * tail);
            self.fraction += u64::from(self.from);
            self.cursor = (self.cursor + self.fraction / u64::from(self.to)).min(self.length);
            self.fraction %= u64::from(self.to);
        }
        if self.fade > 0 {
            let prior = self.fade as f32 / (self.to / 400) as f32;
            out = std::array::from_fn(|i| self.previous[i] * prior + out[i] * (1. - prior));
            self.fade -= 1;
        }
        self.last = out;
        out
    }

    fn end_buffer(&mut self) {
        self.running &= self.cursor < self.length;
        let next = self.cursor | if self.running { PLAY } else { 0 };
        // Never overwrite a seek or pause issued in the middle of this callback.
        let _ = self.controls.transport.compare_exchange(self.observed, next, Ordering::Release, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(voice: &mut Voice, count: usize) -> Vec<[f32; 2]> {
        voice.begin_buffer();
        let frames = (0..count).map(|_| voice.frame()).collect();
        voice.end_buffer();
        frames
    }

    #[test]
    fn synchronized_switch_is_complementary_and_honors_independent_trims() {
        let c = Arc::new(Controls::default());
        let a = Arc::new(vec![[0.5, 0.]; 3000]);
        let b = Arc::new(vec![[0., 0.125]; 3000]);
        let mut voice = Voice::new(a, b, 48000, 48000, c.clone());
        c.update(false, true, None, 0.5, 2.);
        assert_eq!(block(&mut voice, 512).last(), Some(&[0.25, 0.]));
        c.update(true, true, None, 0.5, 2.);
        let transition = block(&mut voice, 500);
        assert!(transition.iter().all(|[l, r]| (l + r - 0.25).abs() < 1e-5));
        assert!(transition.windows(2).all(|w| w[0][0] >= w[1][0] && w[0][1] <= w[1][1]));
        assert_eq!(transition.last(), Some(&[0., 0.25]));
        assert_eq!(c.transport.load(Ordering::Relaxed), PLAY | 1012);
    }

    #[test]
    fn seeks_and_pause_keep_the_cursor_and_respect_the_shorter_end() {
        let c = Arc::new(Controls::default());
        let a = Arc::new(vec![[0.25, -0.25]; 4000]);
        let b = Arc::new(vec![[-0.5, 0.5]; 3000]);
        let mut voice = Voice::new(a, b, 48000, 48000, c.clone());
        c.update(false, true, None, 1., 1.);
        voice.begin_buffer();
        c.update(true, false, Some(1234), 1., 1.);
        voice.end_buffer();
        assert_eq!(block(&mut voice, 256).last(), Some(&[0., 0.]));
        assert_eq!(c.transport.load(Ordering::Relaxed), 1234);
        c.update(true, true, None, 1., 1.);
        assert_eq!(block(&mut voice, 256).last(), Some(&[-0.5, 0.5]));
        assert_eq!(c.transport.load(Ordering::Relaxed), PLAY | 1490);
        let end = block(&mut voice, 1600);
        assert_eq!(end.last(), Some(&[0., 0.]));
        assert_eq!(c.transport.load(Ordering::Relaxed), 3000);
    }

    #[test]
    fn different_device_rates_use_one_clock_across_uneven_buffers() {
        for (from, to) in [(44100, 48000), (48000, 44100)] {
            let c = Arc::new(Controls::default());
            let source = Arc::new(vec![[0.25, -0.5]; 10000]);
            let mut voice = Voice::new(source.clone(), source, from, to, c.clone());
            c.update(false, true, Some(117), 1., 1.);
            block(&mut voice, 113);
            c.update(true, true, None, 1., 1.);
            let frames = block(&mut voice, to as usize / 10 - 113);
            assert_eq!(c.transport.load(Ordering::Relaxed), PLAY | (117 + u64::from(from / 10)));
            assert!(frames.iter().skip(200).all(|[l, r]| (l - 0.25).abs() < 1e-5 && (r + 0.5).abs() < 1e-5));
        }
    }
}
