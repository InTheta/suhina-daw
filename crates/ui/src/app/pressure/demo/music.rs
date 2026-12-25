// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Night Signal. Original score and synthesized stems by the Suhina contributors,
//! released under CC0-1.0. This offline generator is the complete source. No samples.

use std::f32::consts::TAU;

const RATE: f32 = 48_000.0;
const BARS: usize = 16;
const STEP: f64 = 48_000.0 * 60.0 / (132.0 * 4.0);
type Frame = [f32; 2];

// Anchor every sixteenth to the absolute grid. Delay alternate hits by 15 ms.
fn frame(step: usize) -> usize {
    (STEP * (step as f64 + 0.13 * (step % 2) as f64)).round() as usize
}

fn hz(note: i32) -> f32 {
    440.0 * 2.0_f32.powf((note - 69) as f32 / 12.0)
}

fn hit(track: &mut [Frame], start: usize, seconds: f32, gain: f32, pan: f32, mut voice: impl FnMut(f32) -> f32) {
    let Some(tail) = track.get_mut(start..) else { return };
    let count = (seconds * RATE).round() as usize;
    for (i, sample) in tail.iter_mut().take(count).enumerate() {
        let fade = ((count - i) as f32 / 240.0).min(1.0);
        let x = voice(i as f32 / RATE) * gain * fade;
        sample[0] += x * (1.0 - pan);
        sample[1] += x * (1.0 + pan);
    }
}

fn drums(bar: usize, kick: &mut [Frame], snare: &mut [Frame], hats: &mut [Frame], seed: &mut u32) {
    let at = |step| frame(bar * 16 + step);
    let mut noise = || {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 17;
        *seed ^= *seed << 5;
        *seed as i32 as f32 / 2_147_483_648.0
    };
    let kicks: &[usize] = match bar {
        8 => &[],
        9 | 15 => &[0, 7],
        _ if bar % 4 == 3 => &[0, 3, 9, 14],
        _ if bar % 2 == 1 => &[0, 6, 10],
        _ => &[0, 7, 10],
    };
    for &step in kicks {
        hit(kick, at(step), 0.34, if step == 0 { 0.34 } else { 0.29 }, 0.0, |t| {
            let phase = TAU * (53.0 * t + 1.45 * (1.0 - (-87.0 * t).exp()));
            let body = (phase.sin() * 1.6).tanh() * (-12.0 * t).exp();
            body + noise() * 0.23 * (-540.0 * t).exp()
        });
    }
    for step in [4, 12, 3, 11, 14, 15] {
        let level = match step {
            4 | 12 if bar != 8 => 0.18,
            3 if bar % 4 == 2 => 0.034,
            11 if bar % 2 == 1 => 0.043,
            14 | 15 if bar % 4 == 3 && bar != 15 => 0.074,
            _ => continue,
        };
        let mut lp = 0.0;
        hit(snare, at(step) + 155, 0.26, level, 0.0, |t| {
            let n = noise();
            lp += 0.19 * (n - lp);
            let shell = (TAU * (182.0 * t + 0.31 * (1.0 - (-122.0 * t).exp()))).sin();
            let claps = if t < 0.026 { (-290.0 * (t % 0.013)).exp() } else { 0.0 };
            let snap = shell * (-29.0 * t).exp() + (n - lp) * (claps * 0.52 + (-19.0 * t).exp() * 0.88);
            1.4 * snap.tanh()
        });
    }
    for step in 0..16 {
        if (bar == 8 && step % 4 != 2) || (bar == 15 && step >= 12) {
            continue;
        }
        let level = match step % 4 {
            2 => 0.098,
            3 => 0.048,
            1 if (bar + step).is_multiple_of(3) => 0.040,
            0 => 0.026,
            _ => continue,
        };
        let open = step == 14 || (step == 6 && bar % 2 == 1);
        let mut last = 0.0;
        hit(hats, at(step), if open { 0.23 } else { 0.071 }, level, if step % 2 == 0 { -0.24 } else { 0.36 }, |t| {
            let n = noise();
            let high = n - last;
            last = n;
            let ring = (TAU * 7130.0 * t).sin() * (TAU * 2790.0 * t).sin();
            (0.69 * high + 0.32 * ring) * (if open { -22.0 } else { -79.0 } * t).exp()
        });
    }
}

// F minor, D flat, A flat and E flat. Keep the upper extensions close
// while the mono bass jumps an octave on the pickups.
const CHORDS: [(i32, [i32; 4]); 4] =
    [(29, [56, 60, 63, 67]), (25, [53, 60, 63, 68]), (32, [55, 60, 63, 70]), (27, [55, 60, 65, 70])];

fn harmony(bar: usize, bass: &mut [Frame], keys: &mut [Frame]) {
    let (root, chord) = CHORDS[bar % 4];
    let at = |step| frame(bar * 16 + step);
    let line: &[(usize, usize, i32)] = match bar {
        8 => &[],
        9 | 15 => &[(0, 7, 0), (8, 4, 7)],
        _ if bar.is_multiple_of(2) => &[(0, 5, 0), (6, 2, 12), (8, 3, 0), (11, 2, 7), (14, 2, 12)],
        _ => &[(0, 3, 0), (3, 2, 7), (6, 4, 0), (11, 3, 12), (15, 1, 7)],
    };
    for &(step, length, interval) in line {
        let duration = (at(step + length) - at(step)) as f32 / RATE;
        let f = hz(root + interval);
        hit(bass, at(step), duration, 0.16, 0.0, |t| {
            let p = TAU * f * t;
            let attack = (t * if step == 0 { 10.0 } else { 80.0 }).min(1.0);
            let env = attack * ((duration - t) * 25.0).min(1.0);
            let color = 0.25 + 0.47 * (-9.0 * t).exp();
            (p.sin() + color * (2.0 * p).sin() + 0.22 * (3.0 * p).sin()).tanh() * env
        });
    }
    for (i, note) in chord.into_iter().enumerate() {
        let f = hz(note);
        let pan = [-0.50, 0.42, -0.26, 0.38][i];
        hit(keys, at(0), 2.45, 0.026, pan, |t| {
            let env = (t * 4.0).min(1.0) * ((2.45 - t) * 1.4).min(1.0);
            let p = TAU * f * t;
            env * (p.sin() + 0.53 * (1.004 * p).sin() + 0.23 * (2.0 * p).sin())
        });
        for step in [0, 5, 10, 13] {
            if bar == 8 || (step == 13 && bar.is_multiple_of(2)) || (bar == 15 && step > 5) {
                continue;
            }
            hit(keys, at(step) + i * 62, 0.59, 0.047, -pan, |t| {
                let p = TAU * f * t;
                let tone = (p + 1.14 * (-16.0 * t).exp() * (2.0 * p).sin()).sin();
                tone * (t * 280.0).min(1.0) * (-9.0 * t).exp()
            });
        }
    }
}

fn signal(bar: usize, lead: &mut [Frame]) {
    let phrase: &[(usize, i32)] = match bar % 4 {
        0 => &[(0, 75), (2, 72), (5, 79), (8, 77), (13, 72)],
        1 => &[(3, 68), (6, 75), (7, 72), (11, 65)],
        2 => &[(0, 72), (2, 70), (5, 75), (9, 79), (11, 82), (14, 79)],
        _ if bar == 15 => &[(0, 77), (3, 75), (6, 72), (8, 77)],
        _ => &[(1, 77), (4, 70), (10, 67), (15, 72)],
    };
    for &(step, note) in phrase {
        let f = hz(note);
        let start = frame(bar * 16 + step);
        hit(lead, start, 0.84, 0.102, 0.06, |t| {
            let p = TAU * f * t + 0.08 * (TAU * 5.4 * t).sin();
            let strike = 1.35 * (-22.0 * t).exp() * (3.01 * p).sin();
            let sound = (p + strike).sin() + 0.26 * (2.002 * p).sin();
            sound * (t * 390.0).min(1.0) * (-5.8 * t).exp()
        });
        if bar >= 10 && step % 2 == 0 {
            hit(lead, start + 540, 0.55, 0.041, -0.52, |t| {
                (TAU * 0.501 * f * t).sin() * (t * 27.0).min(1.0) * (-6.0 * t).exp()
            });
        }
    }
}

/// Render the six source tracks on the project worker, before engine playback.
pub(super) fn synthesize() -> Vec<(&'static str, Vec<Frame>)> {
    let blank = || vec![[0.0; 2]; frame(16 * BARS)];
    let (mut kick, mut snare, mut hats) = (blank(), blank(), blank());
    let (mut bass, mut keys, mut lead) = (blank(), blank(), blank());
    let mut seed = 0x6b70_f519;
    for bar in 0..BARS {
        drums(bar, &mut kick, &mut snare, &mut hats, &mut seed);
        harmony(bar, &mut bass, &mut keys);
        signal(bar, &mut lead);
    }
    // Cross-feed a dotted eighth echo between the speakers.
    let delay = (STEP * 3.0).round() as usize;
    for i in delay..lead.len() {
        let [l, r] = lead[i - delay];
        lead[i][0] += r * 0.45;
        lead[i][1] += l * 0.23;
    }
    let mut stems = vec![
        ("Kick", kick),
        ("Snare", snare),
        ("Hats", hats),
        ("Sub bass", bass),
        ("Cloud keys", keys),
        ("Signal", lead),
    ];
    for (_, track) in &mut stems {
        for (i, sample) in track.iter_mut().rev().take(9600).enumerate() {
            let gain = i as f32 / 9600.0;
            sample[0] *= gain;
            sample[1] *= gain;
        }
    }
    stems
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn demo_grid_and_repeatable_drums() {
        assert_eq!(frame(16 * BARS), 1_396_364);
        assert!(frame(1) * 2 > frame(2));
        let blank = || vec![[0.0; 2]; frame(16)];
        let (mut kick, mut snare, mut hats) = (blank(), blank(), blank());
        drums(0, &mut kick, &mut snare, &mut hats, &mut 47);
        let mut copy = blank();
        drums(0, &mut copy, &mut blank(), &mut blank(), &mut 47);
        assert_eq!(kick, copy);
        for track in [&kick, &snare, &hats] {
            assert!(track.iter().any(|s| s[0].abs() > 0.01));
        }
    }

    #[test]
    fn demo_stems_align_and_leave_headroom() {
        let stems = synthesize();
        assert_eq!(stems.len(), 6);
        let frames = frame(16 * BARS);
        let mut mix = vec![[0.0; 2]; frames];
        for (_, track) in stems {
            assert_eq!(track.len(), frames);
            assert_eq!(track.last(), Some(&[0.0; 2]));
            assert!(track.iter().any(|s| s[0].abs() > 0.05));
            for (sum, sample) in mix.iter_mut().zip(track) {
                sum[0] += sample[0];
                sum[1] += sample[1];
            }
        }
        assert!(mix.iter().flatten().all(|s| s.abs() < 0.71));
    }
}
