// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later
//! Header inspection only. The worker never decodes samples or opens an audio output.
use super::*;
use std::io::{Seek, SeekFrom};

struct Header {
    codec: &'static str,
    rate: u32,
    seconds: f64,
    estimated: bool,
}

fn wav(mut reader: BufReader<fs::File>, bytes: u64) -> R<Header> {
    let input = hound::WavReader::new(&mut reader)?;
    let spec = input.spec();
    let duration = input.duration();
    let data_bytes = u64::from(input.len()) * u64::from(spec.bits_per_sample.div_ceil(8));
    if duration == 0 || spec.sample_rate == 0 || data_bytes > bytes.saturating_sub(reader.stream_position()?) {
        return Err("Empty or truncated WAV".into());
    }
    Ok(Header {
        codec: "WAV",
        rate: spec.sample_rate,
        seconds: f64::from(duration) / f64::from(spec.sample_rate),
        estimated: false,
    })
}

struct Frame {
    rate: u32,
    size: u32,
    samples: u32,
    side: usize,
}

fn frame(header: [u8; 4]) -> R<Frame> {
    let [sync, flags, rates, mode] = header;
    let version = (flags >> 3) & 3;
    if sync != 255 || flags & 0xe6 != 0xe2 || version == 1 {
        return Err("Invalid MP3 frame".into());
    }
    let mpeg1 = version == 3;
    let kbps = if mpeg1 {
        [0u32, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 0]
    } else {
        [0u32, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160, 0]
    }[usize::from(rates >> 4)];
    let rate = [44100u32, 48000, 32000, 0][usize::from((rates >> 2) & 3)] >> (3 - version).min(2);
    if rate == 0 || kbps == 0 {
        return Err("Unsupported MP3 rate".into());
    }
    let size = if mpeg1 { 144000 } else { 72000 } * kbps / rate + u32::from((rates >> 1) & 1);
    let samples = if mpeg1 { 1152 } else { 576 };
    let side = match (mpeg1, mode >> 6 == 3) {
        (true, false) => 32,
        (false, true) => 9,
        _ => 17,
    } + if flags & 1 == 0 { 2 } else { 0 };
    Ok(Frame { rate, size, samples, side })
}

fn mp3(mut reader: BufReader<fs::File>, bytes: u64) -> R<Header> {
    let mut tag = [0u8; 10];
    reader.read_exact(&mut tag)?;
    let start = if tag.starts_with(b"ID3") {
        if tag[6..].iter().any(|x| x & 128 != 0) {
            return Err("Invalid ID3 tag".into());
        }
        let len = tag[6..].iter().fold(0u64, |n, b| n * 128 + u64::from(*b));
        10 + len + if tag[3] == 4 && tag[5] & 16 != 0 { 10 } else { 0 }
    } else {
        0
    };
    reader.seek(SeekFrom::Start(start))?;
    let mut raw = [0u8; 4];
    reader.read_exact(&mut raw)?;
    let first = frame(raw)?;
    let remaining = bytes.saturating_sub(start);
    if remaining < u64::from(first.size) {
        return Err("Truncated MP3 frame".into());
    }
    // Both Xing and VBRI store big-endian frame counts inside the first MPEG frame.
    let mut info = [0u8; 52];
    reader.read_exact(&mut info)?;
    let x = first.side;
    let count = if matches!(&info[x..x + 4], b"Xing" | b"Info") && info[x + 7] & 1 != 0 {
        Some(u32::from_be_bytes(info[x + 8..x + 12].try_into()?))
    } else if &info[32..36] == b"VBRI" {
        Some(u32::from_be_bytes(info[46..50].try_into()?))
    } else {
        None
    };
    let frames = match count {
        Some(n) if n == 0 || u64::from(n) > remaining / 24 => return Err("Invalid MP3 frame count".into()),
        Some(n) => f64::from(n),
        None => {
            // For unindexed streams sample a bounded prefix instead of scanning the whole song.
            let mut offset = u64::from(first.size);
            let mut n = 1u32;
            while n < 32 && offset < remaining {
                reader.seek(SeekFrom::Start(start + offset))?;
                reader.read_exact(&mut raw)?;
                if raw.starts_with(b"TAG") && remaining - offset == 128 {
                    break;
                }
                let next = frame(raw)?;
                offset += u64::from(next.size);
                if next.rate != first.rate || offset > remaining {
                    return Err("Inconsistent MP3 frames".into());
                }
                n += 1;
            }
            remaining as f64 * f64::from(n) / offset as f64
        }
    };
    Ok(Header {
        codec: "MP3",
        rate: first.rate,
        seconds: frames * f64::from(first.samples) / f64::from(first.rate),
        estimated: count.is_none(),
    })
}

pub(super) fn inspect(row: &mut V, path: &Path, extension: Option<&str>) -> R<()> {
    let meta =
        fs::symlink_metadata(path).inspect_err(|e| row["missing"] = json!(e.kind() == io::ErrorKind::NotFound))?;
    if !meta.is_file() {
        return Err("Expected a regular audio file".into());
    }
    let modified = meta.modified()?.duration_since(std::time::UNIX_EPOCH)?;
    row["bytes"] = json!(meta.len());
    row["modified_secs"] = json!(modified.as_secs());
    row["modified_nanos"] = json!(modified.subsec_nanos());
    let mut reader = BufReader::new(fs::File::open(path)?);
    let header =
        if reader.fill_buf()?.starts_with(b"RIFF") { wav(reader, meta.len())? } else { mp3(reader, meta.len())? };
    row["codec"] = json!(header.codec);
    row["sample_rate"] = json!(header.rate);
    row["duration_seconds"] = json!(header.seconds);
    row["duration_estimated"] = json!(header.estimated);
    if !extension.is_some_and(|ext| ext.eq_ignore_ascii_case(header.codec)) {
        return Err("File extension does not match audio header".into());
    }
    Ok(())
}

pub(super) fn describe(row: &mut V, path: Option<&Path>) {
    row["codec"] = V::Null;
    row["sample_rate"] = V::Null;
    row["duration_seconds"] = V::Null;
    row["duration_estimated"] = json!(false);
    row["bytes"] = json!(0);
    row["modified_secs"] = json!(0);
    row["modified_nanos"] = json!(0);
    row["missing"] = json!(path.is_none());
    row["error"] = match path {
        None => json!("No local file for this stem"),
        Some(p) => {
            inspect(row, p, p.extension().and_then(|x| x.to_str())).err().map_or(V::Null, |e| json!(e.to_string()))
        }
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mpeg_headers_skip_tags_and_distinguish_estimates_from_indexed_duration() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("header.mp3");
        let mut frame = vec![0u8; 384];
        frame[..4].copy_from_slice(&[0xff, 0xfb, 0x94, 0x00]);
        let mut data = b"ID3\x04\0\0\0\0\0\x03abc".to_vec();
        data.extend_from_slice(&frame);
        data.extend_from_slice(&frame);
        fs::write(&path, &data).unwrap();
        let mut row = json!({});
        describe(&mut row, Some(&path));
        assert_eq!(row["sample_rate"], 48000);
        assert_eq!(row["codec"], "MP3");
        assert_eq!(row["duration_seconds"], 0.048);
        assert_eq!(row["duration_estimated"], true);
        let x = 13 + 36;
        data[x..x + 4].copy_from_slice(b"Xing");
        data[x + 7] = 1;
        data[x + 11] = 1;
        fs::write(&path, &data).unwrap();
        describe(&mut row, Some(&path));
        assert_eq!(row["duration_seconds"], 0.024);
        assert_eq!(row["duration_estimated"], false);
        fs::write(&path, &data[..100]).unwrap();
        describe(&mut row, Some(&path));
        assert!(row["error"].is_string());
        assert!(row["duration_seconds"].is_null());
    }
}
