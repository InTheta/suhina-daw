// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Independent stereo monitoring of prepared audio through the system default output.
//! No arrangement, recording, plug-ins or project output changes are involved.
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SizedSample};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

/// Prepared off the device thread. All three methods run inside the real-time callback.
pub trait StereoSource: Send + 'static {
    fn begin_buffer(&mut self);
    fn frame(&mut self) -> [f32; 2];
    fn end_buffer(&mut self);
}

/// Dropping the monitor closes only its own output stream.
pub struct Monitor {
    _stream: cpal::Stream,
    failed: Arc<AtomicBool>,
}

impl Monitor {
    pub fn failed(&self) -> bool {
        self.failed.load(Ordering::Relaxed)
    }

    /// Use the device's preferred rate and format (shared WASAPI on Windows).
    pub fn open<S: StereoSource>(prepare: impl FnOnce(u32) -> S) -> Result<Self, String> {
        let device = cpal::default_host().default_output_device().ok_or("No default output device")?;
        let supported = device.default_output_config().map_err(|e| format!("Default output unavailable: {e}"))?;
        let config = supported.config();
        if config.channels < 2 || !(8000..=384000).contains(&config.sample_rate) {
            return Err("Select a stereo system output at 8–384 kHz".into());
        }
        let source = prepare(config.sample_rate);
        let failed = Arc::new(AtomicBool::new(false));
        let stream = match supported.sample_format() {
            cpal::SampleFormat::F32 => build::<f32>(&device, config, source, failed.clone()),
            cpal::SampleFormat::I16 => build::<i16>(&device, config, source, failed.clone()),
            cpal::SampleFormat::I32 => build::<i32>(&device, config, source, failed.clone()),
            cpal::SampleFormat::U16 => build::<u16>(&device, config, source, failed.clone()),
            format => return Err(format!("Unsupported default output format {format:?}")),
        }
        .map_err(|e| format!("Could not open the default output for monitoring: {e}"))?;
        stream.play().map_err(|e| format!("Could not start monitoring: {e}"))?;
        Ok(Self { _stream: stream, failed })
    }
}

fn build<T: SizedSample + FromSample<f32>>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    mut source: impl StereoSource,
    failed: Arc<AtomicBool>,
) -> Result<cpal::Stream, cpal::Error> {
    let channels = usize::from(config.channels).max(2);
    device.build_output_stream(
        config,
        move |out: &mut [T], _: &cpal::OutputCallbackInfo| {
            source.begin_buffer();
            for samples in out.chunks_mut(channels) {
                let stereo = source.frame();
                for (index, sample) in samples.iter_mut().enumerate() {
                    let x = stereo.get(index).copied().unwrap_or_default();
                    *sample = T::from_sample(if x.is_finite() { x.clamp(-1., 1.) } else { 0. });
                }
            }
            source.end_buffer();
        },
        move |err: cpal::Error| {
            if !matches!(
                err.kind(),
                cpal::ErrorKind::Xrun | cpal::ErrorKind::DeviceChanged | cpal::ErrorKind::RealtimeDenied
            ) {
                failed.store(true, Ordering::Relaxed);
            }
        },
        None,
    )
}
