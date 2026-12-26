// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use std::io::Write;
use std::process::{Command, Stdio};
fn filtered(rate: u32, frames: &[[f32; 2]], filter: &str) -> String {
    let mut child = Command::new("ffmpeg")
        .args([
            "-hide_banner",
            "-nostats",
            "-f",
            "f32le",
            "-ar",
            &rate.to_string(),
            "-ac",
            "2",
            "-i",
            "pipe:0",
            "-af",
            filter,
            "-f",
            "null",
            "-",
        ])
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let bytes: Vec<_> = frames.as_flattened().iter().flat_map(|s| s.to_le_bytes()).collect();
    child.stdin.take().unwrap().write_all(&bytes).unwrap();
    let output = child.wait_with_output().unwrap();
    let log = String::from_utf8(output.stderr).unwrap();
    assert!(output.status.success(), "{log}");
    log
}

fn ffmpeg(rate: u32, frames: &[[f32; 2]]) -> [f64; 3] {
    let log = filtered(rate, frames, "ebur128=peak=true:framelog=verbose");
    let (_, summary) = log.rsplit_once("Summary:").unwrap();
    ["I:", "LRA:", "Peak:"].map(|key| {
        summary
            .lines()
            .find_map(|line| line.trim().strip_prefix(key))
            .unwrap()
            .split_whitespace()
            .next()
            .unwrap()
            .parse()
            .unwrap()
    })
}

fn compare(live: bool) {
    for case in cases() {
        let frames = case.pcm();
        let expected = if live { ffmpeg(case.rate, &frames) } else { case.expected };
        let result = case.check(&frames, expected).unwrap();
        println!("{result}");
        assert_eq!(result["passed"], true, "{result}");
    }
}

#[test]
#[ignore = "requires ffmpeg with the ebur128 filter"]
fn verify_ffmpeg_meter() {
    compare(true);
}

#[test]
fn frozen_meter() {
    compare(false);
}

#[test]
#[ignore = "requires ffmpeg built with libsoxr"]
fn noise_peak_oversampling() {
    let noise = cases().find(|c| c.name == "noise").unwrap();
    let frames = noise.pcm();
    for factor in [4, 8, 16, 32] {
        let filter = format!(
            "aresample={}:resampler=soxr:precision=33:cutoff=0.995:osf=flt,astats=measure_perchannel=none:measure_overall=Peak_level",
            noise.rate * factor
        );
        let log = filtered(noise.rate, &frames, &filter);
        let (_, value) = log.rsplit_once("Peak level dB:").unwrap();
        let peak: f64 = value.split_whitespace().next().unwrap().parse().unwrap();
        println!("Noise {factor}x SoXR {peak} dB");
        assert!((peak + 7.685).abs() < 0.05);
    }
}
