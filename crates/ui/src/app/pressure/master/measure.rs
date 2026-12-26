// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Offline only. Every call starts a new measurement at the render's own
//! sample rate, independent of transport position, seeks and earlier pairs.
use ebur128::{EbuR128, Mode};
use rustfft::{FftPlanner, num_complex::Complex};
use serde_json::{Value, json};

fn check(samples: &[[f32; 2]], rate: u32) -> Result<(), String> {
    if !(8_000..=384_000).contains(&rate) {
        return Err("Unsupported measurement sample rate".into());
    }
    if !samples.as_flattened().iter().all(|x| x.is_finite()) {
        return Err("Audio contains non-finite samples".into());
    }
    Ok(())
}

pub(super) fn measure(samples: &[[f32; 2]], rate: u32) -> Result<Value, String> {
    scan(samples, rate, &mut Vec::new())
}

// Use the same 100 ms spacing as the displayed short-term history. Taking
// only one reading per second undersamples transitions at the LRA gates.
fn loudness_range(trace: &[Option<f64>]) -> Option<f64> {
    let mut levels: Vec<_> = trace.iter().flatten().copied().filter(|v| *v >= -70.).collect();
    if levels.is_empty() {
        return None;
    }
    // Average in power, then apply the relative gate 20 LU below that mean.
    let mean = levels.iter().map(|db| 10_f64.powf(db / 10.)).sum::<f64>() / levels.len() as f64;
    let gate = 10. * mean.log10() - 20.;
    levels.retain(|v| *v >= gate);
    levels.sort_unstable_by(f64::total_cmp);
    // Nearest rank is one-based.
    let percentile = |p: f64| levels.get(((p * levels.len() as f64).ceil() as usize).checked_sub(1)?);
    Some(percentile(0.95)? - percentile(0.10)?)
}

// Keep the meter's true peak as a floor. A longer interpolation filter can
// expose additional overs near Nyquist. This second, offline pass keeps its
// history across chunks and uses the same fixed buffers for both channels.
fn protected_peak(samples: &[[f32; 2]], rate: u32, mut peak: f64) -> f64 {
    const BLOCK: usize = 2048;
    let mut input = [0.; BLOCK];
    let mut output = vec![0.; BLOCK * 4];
    for channel in 0..2 {
        let mut resampler = suhina_dsp::Resampler::new(f64::from(rate), f64::from(rate) * 4.);
        for block in samples.chunks(BLOCK) {
            for (value, sample) in input.iter_mut().zip(block) {
                *value = f64::from(sample[channel]);
            }
            let n = resampler.process(&input[..block.len()], &mut output);
            peak = output[..n].iter().fold(peak, |p, v| p.max(v.abs()));
        }
        let n = resampler.flush(&mut output);
        peak = output[..n].iter().fold(peak, |p, v| p.max(v.abs()));
    }
    peak
}

pub(super) fn scan(samples: &[[f32; 2]], rate: u32, trace: &mut Vec<Option<f64>>) -> Result<Value, String> {
    check(samples, rate)?;
    let error = |e: ebur128::Error| format!("Loudness meter: {e}");
    let mut meter = EbuR128::new(2, rate, Mode::I | Mode::S | Mode::TRUE_PEAK).map_err(error)?;
    let start = trace.len();
    let mut count = 0;
    for frames in samples.chunks(rate as usize / 10) {
        meter.add_frames_f32(frames.as_flattened()).map_err(error)?;
        count += frames.len();
        let short = meter.loudness_shortterm().map_err(error)?;
        trace.push((count >= 3 * rate as usize && short.is_finite()).then_some(short));
    }
    let short_window = samples.len() >= 3 * rate as usize;
    let global = meter.loudness_global().map_err(error)?;
    let integrated = (samples.len() >= (rate as usize * 2).div_ceil(5) && global.is_finite()).then_some(global);
    let short = meter.loudness_shortterm().map_err(error)?;
    // A partial last hop contributes to the final short-term readout only.
    let complete = samples.len() / (rate as usize / 10);
    let range = loudness_range(&trace[start..start + complete]);
    // Drain the interpolation filter after taking the loudness readings so
    // padding cannot change the final three-second window or either gate.
    meter.add_frames_f32(&[0.; 128]).map_err(error)?;
    let peak = meter.true_peak(0).map_err(error)?.max(meter.true_peak(1).map_err(error)?);
    let peak = protected_peak(samples, rate, peak);
    Ok(json!({
        "integrated_lufs": integrated,
        "short_term_lufs": (short_window && short.is_finite()).then_some(short),
        "lra_lu": integrated.and(range),
        "true_peak_dbtp": (peak.is_finite() && peak>0.).then(||20.*peak.log10())
    }))
}

fn stereo([l, r]: [f32; 2]) -> Complex<f64> {
    Complex::new(f64::from(l), f64::from(r))
}

/// Estimate one fixed offset in frames, up to one second either way. Positive
/// means B is late. Take an energetic window from each of five regions so a
/// silent intro, a local edit or one very loud section need not decide the lag.
pub(super) fn align(a: &[[f32; 2]], b: &[[f32; 2]], rate: u32) -> Result<i64, String> {
    check(a, rate)?;
    check(b, rate)?;
    if a.is_empty() || b.is_empty() {
        return Err("Cannot align empty renders".into());
    }
    if a == b {
        return Ok(0);
    }
    let radius = (rate as usize).min(a.len().max(b.len()) - 1);
    let window = (rate as usize / 4).min(a.len());
    let region = a.len().div_ceil(5).max(window);
    let len = (2 * radius + window).next_power_of_two();
    let mut planner = FftPlanner::<f64>::new();
    let forward = planner.plan_fft_forward(len);
    let inverse = planner.plan_fft_inverse(len);
    let mut reference = vec![Complex::default(); len];
    let mut search = reference.clone();
    let mut scores = vec![0_f64; 2 * radius + 1];
    let mut votes = 0;
    let energy = |slice: &[[f32; 2]]| slice.iter().map(|&v| stereo(v).norm_sqr()).sum::<f64>();
    for (index, section) in a.chunks(region).enumerate() {
        let Some((block, power)) =
            section.chunks(window).enumerate().map(|(n, s)| (n, energy(s))).max_by(|a, b| a.1.total_cmp(&b.1))
        else {
            continue;
        };
        if power == 0. {
            continue;
        }
        let start = index * region + block * window;
        let count = (section.len() - block * window).min(window);
        reference.fill(Complex::default());
        search.fill(Complex::default());
        for (v, &sample) in reference.iter_mut().zip(&a[start..start + count]) {
            *v = stereo(sample);
        }
        let origin = start.saturating_sub(radius);
        let pad = radius.saturating_sub(start);
        let Some(available) = b.get(origin..) else { continue };
        for (v, &sample) in search[pad..2 * radius + count].iter_mut().zip(available) {
            *v = stereo(sample);
        }
        let mut power_b = search[..count].iter().map(|v| v.norm_sqr()).sum::<f64>();
        let mut norms = Vec::with_capacity(scores.len());
        for lag in 0..scores.len() {
            norms.push((power * power_b.max(0.)).sqrt());
            if lag + 1 < scores.len() {
                power_b += search[lag + count].norm_sqr() - search[lag].norm_sqr();
            }
        }
        // Real part of conj(L+iR) * (L'+iR') sums both channels' dot
        // products, including stereo material that would cancel in mono.
        forward.process(&mut reference);
        forward.process(&mut search);
        for (x, y) in reference.iter_mut().zip(&search) {
            *x = x.conj() * y;
        }
        inverse.process(&mut reference);
        let mut usable = false;
        for ((score, norm), correlation) in scores.iter_mut().zip(norms).zip(&reference) {
            if norm > power * 1e-8 {
                let value = (correlation.re / (len as f64 * norm)).clamp(-1., 1.);
                *score += value;
                usable |= value > 0.25;
            }
        }
        votes += usize::from(usable);
    }
    if votes == 0 {
        if energy(a) == 0. && energy(b) == 0. {
            return Ok(0);
        }
        return Err("No shared audio found within one second".into());
    }
    let mut best = radius;
    for (i, &score) in scores.iter().enumerate() {
        if score > scores[best] + 1e-8
            || ((score - scores[best]).abs() <= 1e-8 && i.abs_diff(radius) < best.abs_diff(radius))
        {
            best = i;
        }
    }
    if scores[best] < votes as f64 * 0.25 {
        return Err("No consistent offset across the renders".into());
    }
    Ok(best as i64 - radius as i64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn silence_short_windows_and_invalid_data() {
        let silent = vec![[0.; 2]; 144000];
        let reading = measure(&silent, 48000).unwrap();
        for field in ["integrated_lufs", "short_term_lufs", "lra_lu", "true_peak_dbtp"] {
            assert!(reading[field].is_null(), "{field}: {reading}");
        }
        assert_eq!(align(&silent, &silent, 48000).unwrap(), 0);
        let short = measure(&[[0.5, -0.5]; 64], 48000).unwrap();
        assert!(short["integrated_lufs"].is_null() && short["short_term_lufs"].is_null());
        assert!(short["true_peak_dbtp"].is_number());
        assert!(measure(&[[f32::NAN, 0.]], 48000).is_err());
        assert!(measure(&silent, 0).is_err());
    }

    #[test]
    fn stereo_calibration_and_last_three_seconds() {
        // Reference measurements from FFmpeg ebur128=peak=true at each rate,
        // using the same 1 kHz stereo calibration signal and sample-accurate
        // amplitude change at the ten-second zero crossing.
        for rate in [44100, 48000] {
            let frames: Vec<_> = (0..rate * 20)
                .map(|n| {
                    let phase = std::f64::consts::TAU * 1000. * f64::from(n) / f64::from(rate);
                    let amplitude = if n < rate * 10 { 0.1 } else { 0.025 };
                    [(amplitude * phase.sin()) as f32; 2]
                })
                .collect();
            let reading = measure(&frames, rate).unwrap();
            for (field, reference, tolerance) in [
                ("integrated_lufs", -22.7, 0.1),
                ("short_term_lufs", -32.0, 0.1),
                ("lra_lu", 12.0, 0.1),
                ("true_peak_dbtp", -20.0, 0.2),
            ] {
                assert!((reading[field].as_f64().unwrap() - reference).abs() <= tolerance, "{field}: {reading}");
            }
        }
    }

    #[test]
    fn impulse_alignment_is_sample_exact_in_both_directions() {
        let mut a = vec![[0.; 2]; 4096];
        let mut b = a.clone();
        a[17] = [0.9, -0.9];
        b[755] = [0.35, -0.35];
        assert_eq!(align(&a, &b, 48000).unwrap(), 738);
        assert_eq!(align(&b, &a, 48000).unwrap(), -738);
        assert_eq!(align(&b, &b, 48000).unwrap(), 0);
        assert!(align(&a, &[[0.; 2]; 4096], 48000).is_err());
    }

    #[test]
    fn multiple_windows_recover_delay_despite_a_local_edit() {
        let mut a = vec![[0.; 2]; 96_000];
        for (i, v) in a.iter_mut().enumerate().skip(16000) {
            let value = (i as u32).wrapping_mul(2654435761).rotate_left((i % 29) as u32);
            *v = [0., value as f32 / u32::MAX as f32 - 0.5];
        }
        let mut b = vec![[0.; 2]; 111];
        b.extend(a.iter().map(|s| s.map(|x| x * 0.6)));
        b[40000..56000].fill([0.; 2]);
        assert_eq!(align(&a, &b, 16000).unwrap(), 111);
    }
}

pub(super) mod reference;
