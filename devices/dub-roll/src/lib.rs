// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A rolling stereo loop, a two-way resonant filter, and a band-limited feedback tap.
use suhina_device_api::{
    Device, DeviceError, DeviceInfo, ParamBank, ParamInfo, ProcessContext, Role, Scale, Unit, check_sample_rate,
};

const DIVISIONS: [&str; 6] = ["1/2", "1/4", "1/8", "1/16", "1/32", "1/64"];
const fn amount(id: &'static str, label: &'static str, initial: f64) -> ParamInfo {
    ParamInfo::continuous(id, label, (0., 1.), initial, Unit::Percent, Scale::Linear)
}
static PARAMS: [ParamInfo; 12] = [
    ParamInfo::toggle("hold", "Hold", false),
    ParamInfo::choice("division", "Loop", &DIVISIONS, 1),
    ParamInfo::toggle("triplet", "Triplet", false),
    amount("move", "Move", 0.0),
    ParamInfo::continuous("filter", "Filter", (-1., 1.), 0., Unit::None, Scale::Linear),
    amount("resonance", "Resonance", 0.22),
    amount("auto", "Auto", 0.),
    ParamInfo::choice("cycle", "Sweep", &["1 beat", "2 beats", "1 bar", "2 bars", "4 bars", "8 bars"], 2),
    amount("drive", "Drive", 0.),
    amount("echo", "Dub Echo", 0.),
    amount("feedback", "Feedback", 0.45),
    amount("mix", "Mix", 1.),
];
pub static INFO: DeviceInfo = DeviceInfo::new("dub-roll", "Dub Roll", Role::Effect, &PARAMS);

#[derive(Default, Clone, Copy)]
struct Channel {
    low: f64,
    band: f64,
    dark: f64,
    sub: f64,
}
impl Channel {
    fn sweep(&mut self, x: f64, g: f64, k: f64, mode: f64) -> f64 {
        let band = (self.band + g * (x - self.low)) / (1. + g * (g + k));
        let low = self.low + g * band;
        self.low = 2. * low - self.low;
        self.band = 2. * band - self.band;
        let selected = if mode < 0. { low } else { x - k * band - low };
        x + (selected - x) * (mode.abs() * 12.).min(1.)
    }
}

pub struct DubRoll {
    rate: f64,
    params: ParamBank<12>,
    history: Vec<[f32; 2]>,
    delay: Vec<[f32; 2]>,
    write: usize,
    filled: usize,
    tap: usize,
    available: usize,
    phase: usize,
    held: bool,
    filter: [Channel; 2],
    smoothed: [f64; 12],
    last: [f64; 2],
    edge: [f64; 2],
    fade: f64,
    period: usize,
    offset: usize,
}
fn period(rate: f64, tempo: f64, division: f64, triplet: bool) -> usize {
    (rate * 60. / tempo * 2.0_f64.powf(1. - division) * if triplet { 2. / 3. } else { 1. }).round().max(1.) as usize
}
impl DubRoll {
    pub fn with_rate(rate: f64) -> Result<Self, DeviceError> {
        let rate = check_sample_rate(rate)?;
        let mut fx = Self {
            rate,
            params: ParamBank::new(&PARAMS),
            history: vec![[0.; 2]; (rate * 8.) as usize],
            delay: vec![[0.; 2]; (rate * 2.) as usize],
            write: 0,
            filled: 0,
            tap: 0,
            available: 0,
            phase: 0,
            held: false,
            filter: [Channel::default(); 2],
            smoothed: [0.; 12],
            last: [0.; 2],
            edge: [0.; 2],
            fade: 0.,
            period: 0,
            offset: 0,
        };
        fx.reset();
        Ok(fx)
    }
}
impl Device for DubRoll {
    fn info(&self) -> &DeviceInfo {
        &INFO
    }
    fn prepare(&mut self, rate: f64) -> Result<(), DeviceError> {
        self.rate = check_sample_rate(rate)?;
        self.history.resize((rate * 8.) as usize, [0.; 2]);
        self.delay.resize((rate * 2.) as usize, [0.; 2]);
        self.reset();
        Ok(())
    }
    fn reset(&mut self) {
        self.filled = 0;
        self.available = 0;
        self.held = false;
        self.phase = 0;
        self.write = 0;
        self.tap = 0;
        self.filter = [Channel::default(); 2];
        self.fade = 0.;
        self.last = [0.; 2];
        self.edge = [0.; 2];
        self.smoothed = std::array::from_fn(|i| self.params.get(i));
    }
    fn set_param(&mut self, index: usize, value: f64) {
        self.params.set(index, value);
    }
    fn param(&self, index: usize) -> Option<f64> {
        self.params.param(index)
    }
    fn process(&mut self, ctx: &ProcessContext, buf: &mut [f32]) {
        let p: [f64; 12] = std::array::from_fn(|i| self.params.get(i));
        let tempo = ctx.tempo_or_default();
        let beat = self.rate * 60. / tempo;
        let n = period(self.rate, tempo, p[1], p[2] >= 0.5).min(self.history.len());
        let cycle = 2.0_f64.powf(p[7]);
        let echo_len = ((beat * 0.75).round() as usize).clamp(1, self.delay.len());
        let smooth = 1. - (-1. / (self.rate * 0.008)).exp();
        let top = 1. - (-std::f64::consts::TAU * 4200. / self.rate).exp();
        let bass = 1. - (-std::f64::consts::TAU * 170. / self.rate).exp();
        for (i, frame) in buf.as_chunks_mut::<2>().0.iter_mut().enumerate() {
            // Keep bad samples out of the held loop, filter state and feedback delay.
            let dry = frame.map(|x| if x.is_finite() { x } else { 0.0 });
            let hold = p[0] >= 0.5 && self.filled > 0;
            let len = n.min(self.filled).max(1);
            let back = (p[3] * (4. * beat).min(self.filled.saturating_sub(len) as f64)).round() as usize;
            let change = hold != self.held || (hold && len != self.period);
            if change {
                self.phase = 0;
            }
            if change || (hold && self.phase == 0) {
                self.edge = self.last;
                self.fade = 1.;
                self.offset = back;
                self.period = len;
            }
            self.held = hold;
            let mut src = dry;
            if hold {
                let index = (self.write + self.history.len() - self.offset - len + self.phase) % self.history.len();
                src = self.history[index];
                self.phase = (self.phase + 1) % len;
            } else {
                self.history[self.write] = dry;
                self.write = (self.write + 1) % self.history.len();
                self.filled = (self.filled + 1).min(self.history.len());
            }
            for (s, t) in self.smoothed.iter_mut().zip(p) {
                *s += smooth * (t - *s);
            }
            let s = &self.smoothed;
            let angle = std::f64::consts::TAU * (ctx.beat + i as f64 / beat) / cycle;
            let mode = (s[4] + s[6] * angle.sin()).clamp(-1., 1.);
            let hz = if mode < 0. { 20000. * 0.004_f64.powf(-mode) } else { 20. * 300.0_f64.powf(mode) };
            let g = (std::f64::consts::PI * (hz / self.rate).min(0.44)).tan();
            let echo = if self.available >= echo_len {
                self.delay[(self.tap + self.delay.len() - echo_len) % self.delay.len()]
            } else {
                [0.; 2]
            };
            for ch in 0..2 {
                let x = f64::from(src[ch]);
                self.last[ch] = x + (self.edge[ch] - x) * self.fade;
                let c = &mut self.filter[ch];
                let y = c.sweep(self.last[ch], g, 1.42 - 1.14 * s[5], mode);
                let hot = y + s[8] * ((y * (1. + 3. * s[8])).tanh() / (1. + 1.8 * s[8]) - y);
                c.dark += top * (f64::from(echo[1 - ch]) - c.dark);
                c.sub += bass * (c.dark - c.sub);
                let wet = c.dark - c.sub;
                self.delay[self.tap][ch] = (hot + wet * s[10] * 0.87).tanh() as f32;
                frame[ch] = (f64::from(dry[ch]) * (1. - s[11]) + (hot + wet * s[9]) * s[11]) as f32;
            }
            self.tap = (self.tap + 1) % self.delay.len();
            self.available = (self.available + 1).min(self.delay.len());
            self.fade = (self.fade - 1. / (self.rate * 0.002)).max(0.);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn invalid_audio_cannot_poison_held_audio_or_echoes() {
        let mut fx = DubRoll::with_rate(48000.).unwrap();
        let ctx = ProcessContext::default();
        fx.set_param(9, 1.);
        let mut input = [f32::NAN, 0.25, f32::INFINITY, f32::NEG_INFINITY];
        fx.process(&ctx, &mut input);
        assert_eq!(input, [0., 0.25, 0., 0.]);
        fx.set_param(0, 1.);
        let mut tail = vec![0.; 48000];
        fx.process(&ctx, &mut tail);
        assert!(tail.iter().all(|x| x.is_finite()));
    }

    #[test]
    fn straight_and_triplet_hold_repeat_the_frozen_input() {
        for (triplet, frames) in [(false, 12000), (true, 8000)] {
            let mut fx = DubRoll::with_rate(48000.).unwrap();
            let ctx = ProcessContext::default();
            fx.set_param(1, 2.);
            fx.set_param(2, if triplet { 1. } else { 0. });
            let mut b: Vec<f32> = (0..48000).map(|i| (i as f32 * 0.011).sin()).collect();
            let input = b.clone();
            fx.process(&ctx, &mut b);
            assert_eq!(b, input);
            fx.set_param(0, 1.);
            b.fill(0.);
            fx.process(&ctx, &mut b);
            assert_eq!(b[512], input[48000 - 2 * frames + 512]);
            assert_eq!(b[512], b[512 + 2 * frames]);
            fx.reset();
            b.fill(0.);
            fx.process(&ctx, &mut b);
            assert!(b.iter().all(|&v| v == 0.));
        }
    }
    #[test]
    fn moving_and_changing_speed_stays_finite() {
        let mut fx = DubRoll::with_rate(44100.).unwrap();
        let mut buf = vec![0.5; 44100];
        fx.process(&ProcessContext::default(), &mut buf);
        for i in [0, 2, 3, 5, 6, 8, 9, 10] {
            fx.set_param(i, 1.);
        }
        for div in 0..6 {
            fx.set_param(1, div as f64);
            fx.process(&ProcessContext::default(), &mut buf);
            assert!(buf.iter().all(|x| x.is_finite() && x.abs() < 5.));
        }
    }
}
