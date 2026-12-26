// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Independent regression measurements on deterministic stereo float PCM.
use super::measure;
use serde_json::{Value, json};

struct Case {
    name: &'static str,
    rate: u32,
    hz: f64,
    channels: [f64; 2],
    levels: [f64; 2],
    expected: [f64; 3],
}

// Frozen FFmpeg 8.1.1 ebur128 summaries in LUFS, LU and dBTP.
fn cases() -> impl Iterator<Item = Case> {
    [
        ("bass", 44100, 40., [1., 1.], [0.15, 0.15], [-22.7, 0.0, -16.5]),
        ("left", 48000, 997., [1., 0.], [0.4, 0.4], [-11.0, 0.0, -8.0]),
        ("right", 44100, 3100., [0., 1.], [0.3, 0.3], [-10.3, 0.0, -10.5]),
        ("opposite", 48000, 6000., [1., -1.], [0.5, 0.5], [-2.7, 0.0, -6.0]),
        ("quiet", 48000, 1000., [1., 1.], [0.0005, 0.0005], [-66.0, 0.0, -66.0]),
        ("intersample", 48000, 12000., [1., 1.], [1.1, 1.1], [4.2, 0.0, 0.8]),
        ("wide-rate", 96000, 17000., [0.5, 1.], [0.7, 0.7], [-1.8, 0.0, -3.1]),
        ("step-down", 44100, 440., [1., 1.], [0.4, 0.1], [-11.4, 12.0, -8.0]),
        ("step-up", 48000, 1000., [1., 1.], [0.04, 0.2], [-14.0, 14.0, -14.0]),
        ("relative-gate", 48000, 220., [1., 1.], [0.1, 0.001], [-21.0, 4.8, -20.0]),
        ("absolute-gate", 44100, 1000., [1., 1.], [0.001, 0.0001], [-60.1, 3.9, -60.0]),
        ("noise", 48000, 0., [1., 0.5], [0.1, 0.2], [-16.7, 6.0, -8.7]),
    ]
    .into_iter()
    .map(|(name, rate, hz, channels, levels, expected)| Case { name, rate, hz, channels, levels, expected })
}

impl Case {
    fn pcm(&self) -> Vec<[f32; 2]> {
        let section = 10 * self.rate;
        let mut seed = 314159_u32;
        (0..section * 2)
            .map(|i| {
                let x = if self.hz == 0. {
                    seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                    f64::from(seed) / f64::from(u32::MAX) * 2. - 1.
                } else {
                    let phase = if self.name == "intersample" { 0.125 } else { 0. };
                    ((self.hz * f64::from(i) / f64::from(self.rate) + phase) * std::f64::consts::TAU).sin()
                };
                // Fade the edges to separate interpolation from truncation effects.
                let ramp = f64::from(i.min(2 * section - 1 - i).min(128)) / 128.;
                self.channels.map(|gain| (x * gain * self.levels[(i / section) as usize] * ramp) as f32)
            })
            .collect()
    }
}

impl Case {
    fn check(&self, frames: &[[f32; 2]], reference: [f64; 3]) -> Result<Value, String> {
        let result = measure(frames, self.rate)?;
        let mut passed = true;
        // Near Nyquist the independent interpolation filters diverge on broadband noise.
        let peak_limit = if self.name == "noise" { 0.5 } else { 0.2 };
        let mut row = json!({"fixture":self.name,"sample_rate":self.rate});
        for ((key, expected), limit) in
            ["integrated_lufs", "lra_lu", "true_peak_dbtp"].into_iter().zip(reference).zip([0.1, 0.5, peak_limit])
        {
            let actual = result[key].as_f64().ok_or("Meter returned no reading")?;
            let delta = actual - expected;
            passed &= delta.abs() <= limit;
            row[key] = json!({"actual":actual,"reference":expected,"delta":delta,"limit":limit});
        }
        row["passed"] = json!(passed);
        Ok(row)
    }
}

pub(in crate::app::pressure::master) fn checks() -> impl Iterator<Item = Result<Value, String>> {
    cases().map(|case| case.check(&case.pcm(), case.expected))
}

pub(in crate::app::pressure::master) fn count() -> usize {
    cases().count()
}

#[cfg(test)]
mod tests;
