// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;

pub(super) fn journal(root: &Path) -> Journal {
    Journal { dir: root.to_owned(), id: Uuid::new_v4().to_string() }
}
fn paid() -> V {
    json!({"provider":"lyria","prompt":"test prompt","confirmed":true})
}
pub(super) fn wav() -> Vec<u8> {
    let mut bytes = io::Cursor::new(Vec::new());
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 48000,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut w = hound::WavWriter::new(&mut bytes, spec).unwrap();
    for i in 0..4800 {
        w.write_sample((i % 128) as i16).unwrap();
    }
    w.finalize().unwrap();
    bytes.into_inner()
}
fn mp3_stream() -> Vec<u8> {
    // MPEG-1 Layer III silence at 48 kHz and 128 kb/s.
    let mut frame = [0u8; 384];
    frame[..4].copy_from_slice(&[0xff, 0xfb, 0x94, 0]);
    let data = STANDARD.encode(frame.repeat(8));
    format!("data: {}\n\ndata: [DONE]\n", json!({"choices":[{"delta":{"audio":{"data":data}}}]})).into_bytes()
}
#[test]
fn lyria_stream_decodes_once_and_disconnect_never_resubmits() {
    let root = tempfile::tempdir().unwrap();
    let j = journal(root.path());
    let path = root.path().join("output.mp3");
    let result = j.submit(&paid(), || Ok(ResultData::Audio(path.clone(), music(mp3_stream().as_slice())?))).unwrap();
    assert_eq!(result["state"], "complete", "{result}");
    assert!(path.is_file());
    assert_eq!(j.submit(&paid(), || panic!("duplicate completion")).unwrap(), result);
    assert_eq!(j.status(true).unwrap(), result);
    let disconnected = journal(root.path());
    let receipt = disconnected.submit(&paid(), || Err("disconnected".into())).unwrap();
    assert_eq!(receipt["state"], "unknown");
    assert_eq!(disconnected.submit(&paid(), || panic!("resubmitted")).unwrap(), receipt);
    assert!(!fs::read_to_string(j.file("json")).unwrap().contains("test prompt"));
}
#[test]
fn suno_creation_and_unlocked_download_are_separate() {
    let root = tempfile::tempdir().unwrap();
    let j = journal(root.path());
    let id = Uuid::new_v4().to_string();
    let mut v = paid();
    v["provider"] = json!("suno");
    let submitted = j.submit(&v, || created(&json!({"clips":[{"id":id},{"id":id}]}))).unwrap();
    assert_eq!(submitted["state"], "submitted");
    assert_eq!(submitted["audio_ids"], json!([id]));
    assert!(submitted["path"].is_null());
    assert_eq!(j.submit(&v, || panic!("second submission")).unwrap(), submitted);
    assert!(created(&json!({"clips":[{"id":"invalid"}]})).is_err());
    let prep = journal(root.path());
    let path = root.path().join("unlocked.wav");
    let v = json!({"provider":"suno","confirmed":true,"audio_id":id});
    let result = prep.submit(&v, || Ok(ResultData::Audio(path.clone(), wav()))).unwrap();
    assert_eq!(result["state"], "complete", "{result}");
    assert_eq!(result["paid"], false);
    assert_eq!(result["duration_seconds"], 0.1);
    assert!(path.is_file());
}
#[test]
fn split_receipt_survives_restart_and_cancellation() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("GenerationJobs");
    fs::create_dir_all(&dir).unwrap();
    let j = journal(&dir);
    let source = Uuid::new_v4().to_string();
    let group = Uuid::new_v4().to_string();
    let v = json!({"provider":"suno","confirmed":true,"audio_id":source,"operation":"split","suno":{"mode":"two"}});
    let result = j
        .submit(&v, || {
            j.status(true)?;
            Ok(ResultData::Split(group.clone()))
        })
        .unwrap();
    assert_eq!(result["state"], "cancelled");
    assert_eq!(result["group_id"], group);
    assert_eq!(result["audio_id"], source);
    assert!(root.path().join("SunoSplits").join(source).join(group).exists());
    assert_eq!(j.submit(&v, || panic!("resubmitted")).unwrap(), result);
    assert_eq!(dispatch(root.path(), &json!({"op":"generation_status","id":j.id})).unwrap(), result);
}
#[test]
fn cancel_racing_submission_discards_local_result() {
    let root = tempfile::tempdir().unwrap();
    let j = journal(root.path());
    let path = root.path().join("cancelled.wav");
    let result = j
        .submit(&paid(), || {
            assert_eq!(j.status(false)?["state"], "running");
            assert_eq!(j.status(true)?["state"], "cancelled");
            Ok(ResultData::Audio(path.clone(), wav()))
        })
        .unwrap();
    assert_eq!(result["state"], "cancelled");
    assert!(!path.exists());
    assert_eq!(j.submit(&paid(), || panic!("retried cancellation")).unwrap(), result);
}
#[test]
fn early_cancel_blocks_a_late_submit_and_is_listed() {
    let root = tempfile::tempdir().unwrap();
    let id = Uuid::new_v4().to_string();
    let receipt = dispatch(root.path(), &json!({"op":"generation_cancel","id":id})).unwrap();
    assert_eq!(receipt["state"], "cancelled");
    let j = Journal { dir: root.path().join("GenerationJobs"), id };
    assert_eq!(j.submit(&paid(), || panic!("submitted despite early cancellation")).unwrap(), receipt);
    assert_eq!(dispatch(root.path(), &json!({"op":"generation_list"})).unwrap()["jobs"][0], receipt);
}
#[test]
fn lost_receipt_recovers_in_history_without_resubmission() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("GenerationJobs");
    fs::create_dir(&dir).unwrap();
    let j = journal(&dir);
    fs::File::create_new(j.file("claim")).unwrap();
    for _ in 0..2 {
        let rows = dispatch(root.path(), &json!({"op":"generation_list"})).unwrap();
        assert_eq!(rows["jobs"].as_array().unwrap().len(), 1);
        let receipt = &rows["jobs"][0];
        assert_eq!(receipt["code"], "receipt_missing");
        assert_eq!(receipt["state"], "unknown");
        assert_eq!(&j.submit(&paid(), || panic!("repeated write")).unwrap(), receipt);
    }
}
#[test]
fn denied_and_expired_requests_keep_uncertainty_and_do_not_leak_errors() {
    let root = tempfile::tempdir().unwrap();
    for (err, code) in
        [("login", "sign_in_required"), ("access_denied", "access_denied"), ("private error", "outcome_unknown")]
    {
        let j = journal(root.path());
        let result = j.submit(&paid(), || Err(err.into())).unwrap();
        assert_eq!(result["code"], code);
        assert_eq!(result["state"], "unknown");
        assert!(!result.to_string().contains("private error"));
        assert_eq!(j.status(false).unwrap(), result);
    }
}
#[test]
fn bad_audio_crash_and_unconfirmed_input_cannot_publish() {
    let root = tempfile::tempdir().unwrap();
    let j = journal(root.path());
    let mut invalid = paid();
    invalid["confirmed"] = json!(false);
    assert!(j.submit(&invalid, || panic!("not authorized")).is_err());
    assert!(!j.file("claim").exists());
    let path = root.path().join("broken.mp3");
    let result = j.submit(&paid(), || Ok(ResultData::Audio(path.clone(), b"ID3".repeat(500)))).unwrap();
    assert_eq!(result["state"], "failed");
    assert!(!path.exists());
    let interrupted = journal(root.path());
    fs::File::create_new(interrupted.file("claim")).unwrap();
    interrupted.store(&json!({"id":interrupted.id,"provider":"lyria","state":"running","ok":true})).unwrap();
    let receipt = interrupted.submit(&paid(), || panic!("unclaimed retry")).unwrap();
    assert_eq!(receipt["state"], "unknown");
    assert_eq!(receipt["code"], "worker_interrupted");
}
