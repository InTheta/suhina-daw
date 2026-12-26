// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later
//! Fully decode each staged file before making its final name visible.
use super::*;
use symphonia::core::{
    codecs::audio::AudioDecoderOptions,
    formats::{FormatOptions, TrackType, probe::Hint},
    io::MediaSourceStream,
    meta::MetadataOptions,
};

pub(in crate::library) fn validate(path: &Path, extension: &str) -> R<f64> {
    decode(path, extension, None)
}

// Merge adjacent buckets as the file grows. Memory stays bounded even for
// compressed sources without a reliable duration in their header.
pub(super) fn decode(path: &Path, extension: &str, mut overview: Option<&mut Vec<f32>>) -> R<f64> {
    let mut bucket_size = 32usize;
    let mut filled = 0usize;
    let file = fs::File::open(path)?;
    let len = file.metadata()?.len();
    if !(45..=400_000_000).contains(&len) {
        return Err("Invalid file size".into());
    }
    let mut hint = Hint::new();
    hint.with_extension(extension);
    let stream = MediaSourceStream::new(Box::new(file), Default::default());
    let mut format =
        symphonia::default::get_probe().probe(&hint, stream, FormatOptions::default(), MetadataOptions::default())?;
    let track = format.default_track(TrackType::Audio).ok_or("No audio track")?;
    let id = track.id;
    let params = track.codec_params.as_ref().and_then(|p| p.audio()).ok_or("No codec")?;
    let rate = params.sample_rate.filter(|r| (8000..=192000).contains(r)).ok_or("Invalid sample rate")?;
    let channels =
        params.channels.as_ref().map(|c| c.count()).filter(|c| (1..=2).contains(c)).ok_or("Invalid channel count")?;
    let mut decoder = symphonia::default::get_codecs().make_audio_decoder(params, &AudioDecoderOptions::default())?;
    let mut frames = 0u64;
    let mut samples = Vec::<f32>::new();
    while let Some(packet) = format.next_packet()? {
        if packet.track_id != id {
            return Err("Unexpected track".into());
        }
        let decoded = decoder.decode(&packet)?;
        if decoded.num_planes() != channels {
            return Err("Channel count changed".into());
        }
        frames += decoded.frames() as u64;
        if frames > u64::from(rate) * 3600 {
            return Err("Duration limit".into());
        }
        samples.clear();
        decoded.copy_to_vec_interleaved(&mut samples);
        if samples.iter().any(|s| !s.is_finite()) {
            return Err("Invalid sample".into());
        }
        if let Some(bins) = overview.as_deref_mut() {
            let mut remaining = samples.as_slice();
            while !remaining.is_empty() {
                if filled == 0 {
                    if bins.len() == 512 {
                        for i in 0..256 {
                            bins[i] = bins[2 * i].max(bins[2 * i + 1]);
                        }
                        bins.truncate(256);
                        bucket_size *= 2;
                    }
                    bins.push(0.);
                }
                let (chunk, rest) = remaining.split_at((bucket_size - filled).min(remaining.len()));
                let peak = bins.last_mut().ok_or("Missing waveform bin")?;
                *peak = chunk.iter().fold(*peak, |max, s| max.max(s.abs()));
                filled = (filled + chunk.len()) % bucket_size;
                remaining = rest;
            }
        }
    }
    let seconds = frames as f64 / f64::from(rate);
    if seconds < 0.05 {
        return Err("No usable audio".into());
    }
    // Independently check declared lengths, including a truncated final MPEG frame.
    let mut info = json!({});
    super::super::audio::inspect(&mut info, path, Some(extension))?;
    if !info["error"].is_null()
        || info["sample_rate"] != rate
        || info["codec"] != extension.to_ascii_uppercase()
        || (info["duration_estimated"] == false
            && info["duration_seconds"].as_f64().is_none_or(|n| (n - seconds).abs() > 0.08))
    {
        return Err("Inconsistent header".into());
    }
    Ok(seconds)
}

pub(super) struct Staged {
    pub path: PathBuf,
    pub seconds: f64,
    file: Option<tempfile::NamedTempFile>,
}

impl Staged {
    pub fn new(path: PathBuf, data: Option<Vec<u8>>) -> R<Self> {
        let extension = path.extension().and_then(|s| s.to_str()).ok_or("Missing extension")?;
        let file = if let Some(bytes) = data {
            let dir = path.parent().ok_or("Missing folder")?;
            fs::create_dir_all(dir)?;
            // A non-audio extension keeps partial downloads out of the inventory.
            let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
            tmp.write_all(&bytes)?;
            tmp.as_file().sync_all()?;
            Some(tmp)
        } else {
            None
        };
        let seconds = validate(file.as_ref().map_or(path.as_path(), |f| f.path()), extension)?;
        Ok(Self { path, seconds, file })
    }
    pub fn publish(self) -> R<()> {
        if let Some(tmp) = self.file {
            tmp.persist_noclobber(self.path)?;
        }
        Ok(())
    }
}
