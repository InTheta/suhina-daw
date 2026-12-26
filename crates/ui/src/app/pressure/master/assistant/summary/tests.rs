// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
#[test]
fn share_only_numeric_results_and_hide_blind_or_incomplete_pairs() {
    let source = json!({"name":"PRIVATE","integrated_lufs":-14.25,"true_peak_dbtp":-1.2,"lra_lu":5.});
    let mut pair = json!({"pair":true,"blind":false,"matched":true,"sources":[source,source],"gain_db":[-0.8,0.],"b_delay_frames":-4,"sample_rate":48000});
    let plan = json!({"changes":[{"id":"PRIVATE","name":"PRIVATE","params":[{"id":"PRIVATE","name":"PRIVATE","before":0.2,"after":0.6}]}],"comment":"PRIVATE"});
    let text = summary(&pair, &plan).unwrap();
    assert!(!text.contains("PRIVATE"));
    for part in ["-14.25 LUFS", "-0.80 dB", "-4 frames", "0.2 → 0.6"] {
        assert!(text.contains(part));
    }
    pair["blind"] = json!(true);
    assert!(summary(&pair, &plan).is_none());
    pair["blind"] = json!(false);
    pair["sources"][0]["integrated_lufs"] = Value::Null;
    assert!(report(&pair, &plan, "accepted").unwrap().contains("LUFS unavailable"));
    pair["gain_db"] = Value::Null;
    assert!(report(&pair, &plan, "stale").unwrap().contains("Comparison measurements unavailable"));
    assert!(summary(&pair, &plan).is_none());
}

#[test]
fn native_units_are_trusted_and_live_latency_is_distinct_from_alignment() {
    let mut session = Session::new(suhina_session::blank_project());
    let plan = session
        .master_plan(&json!([
            {"id":"utility","params":{"width":1.2,"bassMonoFrequency":90}},
            {"id":"eq","params":{"a2Gain":-0.4}}
        ]))
        .unwrap()
        .details();
    let source = json!({"integrated_lufs":-11.,"true_peak_dbtp":-1.});
    let pair = json!({"pair":true,"blind":false,"matched":false,"sources":[source,source],
        "gain_db":[-1.25,0.],"trim_db":[-1.,0.25],"b_delay_frames":-12,"sample_rate":48000,
        "latency":{"pre_main_frames":41,"main_frames":400,"total_frames":441,"sample_rate":44100}});
    let text = report(&pair, &plan, "accepted").unwrap();
    for part in [
        "100 → 120 % (Δ +20 percentage points)",
        "120 → 90 Hz (Δ -30 Hz)",
        "0 → -0.4 dB (Δ -0.4 dB)",
        "Monitor gain -1.25 dB · includes trim -1.00 dB",
        "B delay -12 frames · 48000 Hz",
        "41 pre-Main + 400 Main · 441 frames total (10.00 ms at 44100 Hz)",
    ] {
        assert!(text.contains(part), "{part} missing from {text}");
    }
    let undone = with_outcome(&text, "undone");
    assert_eq!(undone, text.replacen("Accepted", "Undone", 1));
    assert_eq!(with_outcome(&undone, "redone"), text.replacen("Accepted", "Redone", 1));
}

#[test]
fn hosted_identifiers_and_untrusted_units_never_enter_history() {
    let plan = json!({"changes":[{"device":3,"id":"eq","name":"PRIVATE","params":[
        {"id":"a2Gain","name":"PRIVATE","before":0.2,"after":0.6,"unit":"normalized"},
        {"id":"PRIVATE","name":"PRIVATE","before":0.3,"after":0.5,"unit":"PRIVATE"}
    ]}],"warnings":["PRIVATE"]});
    let pair = json!({"pair":false,"blind":false});
    assert!(summary(&pair, &plan).is_none());
    assert!(report(&pair, &plan, "PRIVATE").is_none());
    let text = report(&pair, &plan, "discarded").unwrap();
    assert!(text.contains("No rendered comparison"));
    assert!(text.contains("Main slot 4 · Adjust Processor"));
    assert!(text.contains("Control 1   0.2 → 0.6 normalized (Δ +0.4 normalized)"));
    assert!(text.contains("Control 2"));
    assert!(!text.contains("PRIVATE"));
    assert!(!text.contains("Gain"));
    for blind in [json!(true), Value::Null] {
        assert!(report(&json!({"pair":false,"blind":blind}), &plan, "stale").is_none());
    }
}
