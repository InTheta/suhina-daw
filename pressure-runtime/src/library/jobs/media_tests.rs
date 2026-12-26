// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later
//! Offline provider fixtures. No accounts, network, credits or user files.
use super::tests::{journal, wav};
use super::*;

#[test]
fn upload_binds_review_to_bytes_and_keeps_session_private() {
    let root = tempfile::tempdir().unwrap();
    let j = journal(root.path());
    let path = root.path().join("private.wav");
    let bytes = wav();
    fs::write(&path, &bytes).unwrap();
    let mut v = json!({"provider":"suno","operation":"upload","suno":{"title":"test"},
        "upload_path":path,"confirmed":true});
    assert!(request(&v).is_err());
    let review = create::validate(&v);
    assert_eq!(review["ok"], true, "{review}");
    let peaks = review["waveform"].as_array().unwrap();
    assert_eq!(peaks.len(), 150);
    assert!((peaks[0].as_f64().unwrap() - 31. / 32768.).abs() < 1e-7);
    v["upload_sha256"] = review["upload_sha256"].clone();
    let (tool, args) = create::payload(&v, &j.id).unwrap();
    assert_eq!(tool, "audio-upload-create");
    assert_eq!(args, json!({"title":"test"}));
    let clip = Uuid::new_v4().to_string();
    let mut calls = 0;
    let job = j
        .submit(&v, || {
            upload::send(
                &v,
                args.clone(),
                |tool, input| {
                    calls += 1;
                    if calls == 1 {
                        assert_eq!(tool, "audio-upload-create");
                        assert_eq!(input, args);
                        Ok(json!({"id":clip,"upload_url":"https://storage.example/object?secret",
                "upload_page_url":"https://storage.example/browser?secret"}))
                    } else {
                        assert_eq!(tool, "audio-upload-complete");
                        assert_eq!(input, json!({"id":clip}));
                        Ok(json!({"id":clip}))
                    }
                },
                |url, b| {
                    assert_eq!(url, "https://storage.example/object?secret");
                    assert_eq!(b, bytes.as_slice());
                    Ok(())
                },
            )
        })
        .unwrap();
    assert_eq!(calls, 2);
    assert!(job.get("waveform").is_none());
    assert_eq!(job["audio_ids"], json!([clip]));
    assert_eq!(job["paid"], false);
    assert!(!job.to_string().contains("secret"));
    assert!(!job.to_string().contains("private.wav"));
    assert_eq!(j.submit(&v, || panic!("duplicate upload")).unwrap(), job);
    let mut edited = bytes;
    *edited.last_mut().unwrap() ^= 1;
    fs::write(&path, edited).unwrap();
    let stale = journal(root.path())
        .submit(&v, || upload::send(&v, args, |_, _| panic!("opened session"), |_, _| panic!("sent bytes")))
        .unwrap();
    assert_eq!(stale["state"], "failed");
    let ready = refresh::poll(&j, |tool, args| {
        assert_eq!(tool, "audio-retrieve");
        assert_eq!(args, json!({"id":clip}));
        Ok(json!({"id":clip,"status":"complete","url":"secret"}))
    })
    .unwrap();
    assert_eq!(ready["state"], "ready");
    assert_eq!(ready["ready_audio_ids"], json!([clip]));
    assert!(!ready.to_string().contains("secret"));
}

#[test]
fn video_quotes_before_creation_and_refreshes_without_resubmission() {
    let root = tempfile::tempdir().unwrap();
    let j = journal(root.path());
    let mut v = json!({"provider":"suno","operation":"video","suno":{"prompt":"Rain","duration_s":5},
        "confirmed":true});
    assert!(request(&v).is_err());
    v["video_credits"] = json!(20);
    let (_, args) = create::payload(&v, &j.id).unwrap();
    let mut calls = 0;
    let job = j
        .submit(&v, || {
            video(&v, args.clone(), |tool, a| {
                calls += 1;
                assert_eq!(tool, "video-create");
                assert_eq!(a["prompt"], "Rain");
                if calls == 1 {
                    assert_eq!(a["dry_run"], true);
                    assert_ne!(a["idempotency_key"], j.id);
                    Ok(json!({"dry_run":true,"credits":20,"items":[{"duration_s":5}]}))
                } else {
                    assert_eq!(a, args);
                    Ok(json!({"id":"gen_abc","status":"processing","assets":[]}))
                }
            })
        })
        .unwrap();
    assert_eq!(calls, 2);
    assert_eq!(job["video_id"], "gen_abc");
    assert_eq!(j.submit(&v, || panic!("duplicate video")).unwrap(), job);
    assert!(refresh::poll(&j, |_, _| Ok(json!({"jobs":[{"id":"gen_unrelated","status":"failed"}]}))).is_err());
    let ready = refresh::poll(&j,|tool,a|{
        assert_eq!(tool,"visuals-wait");
        assert_eq!(a["ids"],"gen_abc");
        Ok(json!({"jobs":[{"id":"gen_abc","status":"ready","credits_charged":20,
            "assets":[{"status":"ready","asset_id":"asset_123","url":"secret","suno_url":"https://suno.com/video/abc"}]}]}))
    }).unwrap();
    assert_eq!(ready["state"], "ready");
    assert_eq!(ready["suno_url"], "https://suno.com/video/abc");
    assert!(!ready.to_string().contains("secret"));
    assert_eq!(refresh::poll(&j, |_, _| panic!("already ready")).unwrap(), ready);
    let changed = journal(root.path())
        .submit(&v, || {
            video(&v, args, |_, a| {
                assert_eq!(a["dry_run"], true);
                Ok(json!({"dry_run":true,"credits":21}))
            })
        })
        .unwrap();
    assert_eq!(changed["state"], "failed");
}

#[test]
fn new_operations_are_strictly_allowlisted() {
    let id = Uuid::new_v4().to_string();
    let other = Uuid::new_v4().to_string();
    let mut v = json!({"provider":"suno","confirmed":true});
    for (op, tool, args) in [
        ("speech", "speech-create", json!({"script":"Welcome","style":"warm","backing_music":false,"duration":15})),
        ("speech", "speech-create", json!({"prompt":"Introduce the programme","voice_id":"voice_1"})),
        ("sounds", "sounds-create", json!({"description":"rain","key":"C#m","tempo":112,"loop":true})),
        ("mashup", "audio-mashups-create", json!({"additional_audio_id":other,"controls":{"audio_influence":0}})),
    ] {
        v["operation"] = json!(op);
        v["suno"] = args.clone();
        if op == "mashup" {
            v["audio_id"] = json!(id);
        }
        let (route, mut sent) = create::payload(&v, "job").unwrap();
        assert_eq!(route, tool);
        let map = sent.as_object_mut().unwrap();
        assert_eq!(map.remove("idempotency_key"), Some(json!("job")));
        if op == "mashup" {
            assert_eq!(map.remove("id"), Some(json!(id)));
        }
        assert_eq!(sent, args);
        assert!(request(&v).unwrap());
    }
    v["suno"]["additional_audio_id"] = json!(id);
    assert!(request(&v).is_err());
    v.as_object_mut().unwrap().remove("audio_id");
    for (op, args) in [
        ("speech", json!({"script":"hi","prompt":"test"})),
        ("speech", json!({"prompt":"hello","negative_style":"x"})),
        ("speech", json!({"prompt":"x".repeat(2888),"backing_music":true})),
        ("speech", json!({"script":"yes","duration_strict":false})),
        ("speech", json!({"script":"yes","model":"invalid"})),
        ("video", json!({"prompt":"test","song_start_s":1})),
        ("video", json!({"prompt":"test","dry_run":false})),
        ("video", json!({"prompt":"test","aspect":"1:9"})),
        ("sounds", json!({"description":"test","tempo":301})),
        ("upload", json!({"file":{"download_url":"private"}})),
    ] {
        v["operation"] = json!(op);
        v["suno"] = args;
        assert!(create::payload(&v, "job").is_err(), "{v}");
    }
    let ResultData::Submitted(ids) = created(&json!({"clip_ids":[id,other,id]})).unwrap() else {
        panic!("Missing clip IDs")
    };
    assert_eq!(ids, vec![id, other]);
}
