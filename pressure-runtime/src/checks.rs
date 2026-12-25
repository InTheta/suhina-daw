// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use rpc::Peer;
fn app(exe: &Path, folder: &Path) -> R<Peer> {
    let mut c = command(exe);
    c.args(["mcp", "--read-root"])
        .arg(folder)
        .arg("--write-root")
        .arg(folder)
        .env("APPDATA", folder)
        .env("LOCALAPPDATA", folder)
        .current_dir(folder);
    let mut peer = Peer::new(c)?;
    peer.init()?;
    Ok(peer)
}
fn invoke(peer: &mut Peer, project: &V, id: &str, p: V) -> R<V> {
    peer.call("command_run", json!({"project":project,"id":id,"params":p}))
}
fn launch(peer: &mut Peer, path: &str) -> R<V> {
    let result = peer.call("project_open", json!({"path":path}))?;
    assert!(result["warnings"].as_array().is_none_or(Vec::is_empty), "warnings {:?}", result["warnings"]);
    Ok(result["project"].clone())
}
#[test]
#[ignore = "provide PRESSURE_CLI, UPSTREAM_CLI, PRESSURE_BLANK and PRESSURE_STEMS"]
fn upstream_roundtrip() -> R<()> {
    let dir = tempfile::tempdir()?;
    let d = dir.path();
    let studio = PathBuf::from(env::var("PRESSURE_CLI")?);
    let stock = PathBuf::from(env::var("UPSTREAM_CLI")?);
    fs::copy(env::var("PRESSURE_BLANK")?, d.join("blank.suhina"))?;
    let mut paths = vec![];
    for x in fs::read_dir(env::var("PRESSURE_STEMS")?)?.flatten() {
        if !x.path().is_dir() {
            continue;
        }
        for item in fs::read_dir(x.path())?.flatten() {
            let name = item.file_name().to_string_lossy().into_owned();
            if name.starts_with("Suno - Bring It A1-") && name.ends_with(".wav") {
                fs::copy(item.path(), d.join(&name))?;
                paths.push(name);
            }
        }
    }
    paths.sort();
    assert_eq!(paths.len(), 12);
    let mut pressure = app(&studio, d)?;
    let project = launch(&mut pressure, "blank.suhina")?;
    invoke(&mut pressure, &project, "clip.addFiles", json!({"paths":paths,"separate":true,"start":0,"warp":"off"}))?;
    for id in ["eq", "utility", "multiband", "limiter"] {
        invoke(&mut pressure, &project, "device.add", json!({"track":"main","id":id}))?;
    }
    invoke(
        &mut pressure,
        &project,
        "device.setParam",
        json!({"track":"main","device":1,"param":"width","value":1.13}),
    )?;
    invoke(&mut pressure, &project, "project.save", json!({"path":"studio.suhina"}))?;
    let clips = invoke(&mut pressure, &project, "project.clips", json!({}))?;
    let tracks = invoke(&mut pressure, &project, "project.tracks", json!({}))?;
    let initial = pressure.call("project_render", json!({"project":project,"output":"first.wav"}))?;
    assert!(initial["peak"].as_f64().is_some_and(|p| p > 0.));
    println!("Pressure render: {} seconds, peak {}", initial["seconds"], initial["peak"]);
    drop(pressure);
    for (exe, input, output) in [(&stock, "studio.suhina", "stock.wav"), (&studio, "stock.suhina", "last.wav")] {
        let mut peer = app(exe, d)?;
        let pid = launch(&mut peer, input)?;
        let again = invoke(&mut peer, &pid, "project.clips", json!({}))?;
        assert_eq!(again.as_array().map(Vec::len), Some(12));
        for (a, b) in clips.as_array().unwrap().iter().zip(again.as_array().unwrap()) {
            for field in ["track", "name", "start", "length", "enabled"] {
                assert_eq!(a[field], b[field], "{field}");
            }
        }
        let now = invoke(&mut peer, &pid, "project.tracks", json!({}))?;
        assert_eq!(tracks, now);
        let result = peer.call("project_render", json!({"project":pid,"output":output}))?;
        assert_eq!(result["seconds"], initial["seconds"]);
        let first = fs::read(d.join("first.wav"))?;
        let next = fs::read(d.join(output))?;
        assert!(first == next, "render mismatch {output}");
        println!("{output}: 12 clips and {} bytes identical", first.len());
        if exe == &stock {
            invoke(&mut peer, &pid, "project.save", json!({"path":"stock.suhina"}))?;
        }
    }
    Ok(())
}
#[test]
#[ignore = "provide PRESSURE_WORKER"]
fn source_and_mix_protocol() -> R<()> {
    let dir = tempfile::tempdir()?;
    let exe = PathBuf::from(env::var("PRESSURE_WORKER")?);
    let mut c = command(&exe);
    c.arg("sources").env("USERPROFILE", dir.path());
    let mut peer = Peer::new(c)?;
    peer.init()?;
    let result = peer.call("studio_lyria_draft", json!({"prompt":"test beat"}))?;
    assert_eq!(result["sent"], false);
    assert!(peer.call("studio_lyria", json!({"confirmed":true})).is_err());
    let settings =
        json!({"provider":"suno","mode":"custom","suno":{"lyrics":"fixture","style":"test","controls":{"variety":0}}});
    assert_eq!(peer.call("generation_validate", settings.clone())?["ok"], true);
    let draft = peer.call("studio_save_draft", settings.clone())?;
    let loaded = peer.call("studio_load_draft", json!({"id":draft["id"]}))?;
    assert_eq!(loaded["suno"], settings["suno"]);
    assert_eq!(loaded["sent"], false);
    let preset = peer.call("studio_save_preset", settings)?;
    assert_eq!(peer.call("studio_load_preset", json!({}))?["id"], preset["id"]);
    assert!(preset["suno"].get("lyrics").is_none());
    let tools = peer.request("tools/list", json!({}))?;
    assert!(!tools["tools"].as_array().unwrap().iter().any(|t| t["name"] == "generation_submit"));
    let mut c = command(&exe);
    c.env("USERPROFILE", dir.path());
    let reply: V = serde_json::from_str(&run(c, r#"{"op":"studio_draft"}"#, 10)?)?;
    assert_eq!(reply["draft"], "test beat");
    let scope = dir.path().join("scope.json");
    fs::write(&scope, r#"{"live":false,"capture":{"capture_id":"probe"}}"#)?;
    let mut c = command(&exe);
    c.arg("session").arg(scope);
    let mut peer = Peer::new(c)?;
    peer.init()?;
    assert_eq!(peer.call("current_mix", json!({}))?["capture_id"], "probe");
    assert!(peer.call("studio_command", json!({})).is_err());
    Ok(())
}
