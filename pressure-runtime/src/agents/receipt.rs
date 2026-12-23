// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later
//! Compare the same fields the agent saw, keeping unrelated observations out of receipts.
use super::*;

fn rows(value: &V) -> R<&[V]> {
    Ok(value.as_array().ok_or("Missing rows")?)
}
fn find<'a>(list: &'a mut V, key: &str, id: &V) -> R<&'a mut V> {
    list.as_array_mut().and_then(|a| a.iter_mut().find(|v| v[key] == *id)).ok_or_else(|| "Missing target".into())
}

impl Session {
    fn devices(&mut self, track: &V) -> R<V> {
        let raw = self.execute("track.devices", &json!({"track":track}))?;
        let mut devices = Vec::new();
        for d in rows(&raw)? {
            let mut params = Vec::new();
            if builtin(d) {
                for p in rows(&d["params"])? {
                    params.push(json!({"id":p["id"],"name":p["name"],"value":p["value"],"unit":p["unit"],"min":p["min"],"max":p["max"]}));
                }
            }
            devices.push(json!({"device_id":d["device_id"],"kind":d["kind"],"id":d["id"],"index":d["index"],"name":d["name"],"enabled":d["enabled"],"params":params}));
        }
        Ok(V::Array(devices))
    }
    pub(super) fn snapshot(&mut self) -> R<V> {
        let tracks = self.execute("project.tracks", &json!({}))?;
        let clips = self.execute("project.clips", &json!({}))?;
        let tracks:Vec<_>=rows(&tracks)?.iter().map(|t|json!({"id":t["id"],"name":t["name"],"mute":t["mute"],"solo":t["solo"],"volume_db":t["volume_db"],"pan":t["pan"],"devices":t["devices"]})).collect();
        let clips:Vec<_>=rows(&clips)?.iter().map(|c|json!({"id":c["id"],"track":c["track"],"start":c["start"],"length":c["length"],"enabled":c["enabled"]})).collect();
        let main = self.devices(&json!("main"))?;
        Ok(json!({"tracks":tracks,"clips":clips,"main":main}))
    }
    pub(super) fn guard(&self, state: &V) -> R<()> {
        if self.previous.as_ref().is_some_and(|previous| previous != state) {
            fs::write(self.base.join("concurrent"), "1")?;
            return Err("Concurrent edit".into());
        }
        Ok(())
    }
    fn observe(&mut self, id: &str, p: &V, after: bool) -> R<(V, V, Vec<V>)> {
        let state = self.snapshot()?;
        if !after {
            self.guard(&state)?;
        }
        let mut masked = state.clone();
        if id.starts_with("device.") && p["track"] != "main" {
            masked["chain"] = self.devices(&p["track"])?;
        }
        if id.starts_with("transport.") {
            let expected = id == "transport.play";
            for attempt in 0..6 {
                let running = self.execute("launcher.state", &json!({}))?["running"].as_bool().ok_or("No transport")?;
                masked["running"] = json!(running);
                if !after || running == expected || attempt == 5 {
                    break;
                }
                std::thread::sleep(Duration::from_millis(35));
            }
        }
        let values = extract(&mut masked, id, p, after)?;
        Ok((state, masked, values))
    }
    pub(super) fn edit(&mut self, id: &str, p: &V) -> R<V> {
        let log = self.base.join("actions");
        let pending = self.base.join("pending");
        let mut audit = fs::OpenOptions::new().append(true).create(true).open(&log)?;
        let count = fs::read_to_string(&log)?.lines().count();
        if count >= 12 {
            return Err("Limit reached".into());
        }
        let mut item = json!({"provider":self.scope["provider"],"project":self.scope["project"],"request_id":self.scope["request_id"],"id":id,"outcome":"unreadable"});
        let Ok((_, masked, before)) = self.observe(id, p, false) else {
            if self.base.join("concurrent").exists() {
                item["outcome"] = json!("concurrent");
            }
            writeln!(audit, "{item}")?;
            return Err("Cannot verify target".into());
        };
        item["before"] = V::Array(before);
        let mut marker = fs::OpenOptions::new().write(true).create_new(true).open(&pending)?;
        write!(marker, "{item}")?;
        marker.flush()?;
        drop(marker);
        self.progress("Editing");
        if self.job.as_ref().is_none_or(Job::cancelled) || !self.base.join("scope.json").is_file() {
            fs::remove_file(pending)?;
            return Err("Cancelled".into());
        }
        let result = self.execute(id, p);
        self.progress("Verifying");
        let mut outcome = "uncertain";
        if let Ok((state, other, after)) = self.observe(id, p, true) {
            item["after"] = V::Array(after);
            if masked != other {
                outcome = "concurrent";
            } else if let Ok(reply) = result {
                if verify(id, p, &item, &reply) {
                    outcome = "verified";
                    self.previous = Some(state);
                } else {
                    outcome = "mismatch";
                }
            }
        }
        item["outcome"] = json!(outcome);
        writeln!(audit, "{item}")?;
        audit.flush()?;
        fs::remove_file(pending)?;
        if outcome != "verified" {
            return Err("Edit not verified".into());
        }
        Ok(json!({"applied":true,"id":id,"before":item["before"],"after":item["after"]}))
    }
}

fn track_name(state: &mut V, track: &V) -> R<String> {
    if track == "main" {
        return Ok("Main".into());
    }
    Ok(find(&mut state["tracks"], "id", track)?["name"].as_str().ok_or("Missing name")?.to_owned())
}

// Remove exactly the fields the command may change. Everything left must still match.
fn extract(state: &mut V, id: &str, p: &V, after: bool) -> R<Vec<V>> {
    let mut out = vec![];
    if id.starts_with("transport.") {
        out.push(json!({"name":"Transport","parameter":"running","unit":"","value":state["running"].take()}));
    } else if id == "clip.setEnabled" {
        for target in rows(&p["clips"])? {
            let c = find(&mut state["clips"], "id", &target["clip"])?;
            let track = c["track"].clone();
            let value = c["enabled"].take().as_bool().ok_or("Missing clip state")?;
            let name = track_name(state, &track)?;
            out.push(
                json!({"name":name,"track":track,"clip":target["clip"],"parameter":"enabled","unit":"","value":value}),
            );
        }
    } else if id.starts_with("track.") {
        let track = if id == "track.rename" { &p["track"] } else { &p["tracks"][0] };
        let name = track_name(state, track)?;
        let (field, unit) = match id {
            "track.adjustVolume" => ("volume_db", "dB"),
            "track.setPan" => ("pan", "normalized"),
            "track.setSolo" => ("solo", ""),
            "track.setMute" => ("mute", ""),
            "track.rename" => ("name", ""),
            _ => return Err("Missing field".into()),
        };
        let value = find(&mut state["tracks"], "id", track)?[field].take();
        if !match field {
            "volume_db" | "pan" => value.is_number(),
            "name" => value.is_string(),
            _ => value.is_boolean(),
        } {
            return Err("Missing value".into());
        }
        out.push(json!({"name":name,"track":track,"parameter":field,"unit":unit,"value":value}));
    } else {
        let track = &p["track"];
        let name = track_name(state, track)?;
        let key = if track == "main" { "main" } else { "chain" };
        if id == "device.add" {
            let chain = state[key].as_array_mut().ok_or("Missing chain")?;
            let names: Vec<_> = chain.iter().map(|d| d["name"].clone()).collect();
            let added = if after { chain.pop().ok_or("No addition")? } else { V::Null };
            if after && track != "main" {
                let t = find(&mut state["tracks"], "id", track)?;
                if t["devices"].as_array_mut().and_then(Vec::pop).as_ref() != Some(&added["name"]) {
                    return Err("Unexpected chain".into());
                }
            }
            out.push(json!({"name":name,"track":track,"parameter":"chain","unit":"","value":names,"device_id":added["device_id"],"id":added["id"]}));
        } else {
            let device = find(&mut state[key], "index", &p["device"])?;
            if !device["device_id"].is_u64() {
                return Err("Missing device identity".into());
            }
            let (parameter, unit, value) = if id == "device.setParam" {
                if !after && !parameter(device, p) {
                    return Err("Invalid parameter".into());
                }
                let param = find(&mut device["params"], "id", &p["param"])?;
                (
                    p["param"].clone(),
                    param["unit"].clone(),
                    json!(param["value"].take().as_f64().ok_or("No parameter value")?),
                )
            } else {
                (json!("enabled"), json!(""), json!(device["enabled"].take().as_bool().ok_or("Missing device state")?))
            };
            out.push(json!({"name":name,"track":track,"device":device["name"],"device_id":device["device_id"],"parameter":parameter,"unit":unit,"value":value}));
        }
    }
    Ok(out)
}

fn verify(id: &str, p: &V, item: &V, reply: &V) -> bool {
    let after = &item["after"][0];
    let val = &after["value"];
    let near = |expected: f64, tol: f64| val.as_f64().is_some_and(|n| (n - expected).abs() <= tol);
    match id {
        "track.adjustVolume" => {
            item["before"][0]["value"].as_f64().zip(p["db"].as_f64()).is_some_and(|(start, delta)| {
                near((start + delta).clamp(-150., 6.), 0.0051) && *val == reply["volume_db"][0]
            })
        }
        "track.setPan" => p["pan"].as_f64().is_some_and(|expected| near(expected, 1e-6)),
        "track.setMute" => *val == p["mute"],
        "track.setSolo" => *val == p["solo"],
        "track.rename" => *val == p["name"],
        "device.add" => {
            after["id"] == p["id"] && after["device_id"].is_u64() && after["device_id"] == reply["device_id"]
        }
        "device.setParam" => p["value"].as_f64().is_some_and(|v| near(v, 1e-6 * v.abs().max(1.))),
        "clip.setEnabled" | "device.setEnabled" => {
            item["after"].as_array().is_some_and(|a| !a.is_empty() && a.iter().all(|v| v["value"] == p["enabled"]))
        }
        "transport.play" | "transport.stop" => *val == (id == "transport.play"),
        _ => false,
    }
}

pub(super) fn line(item: &V) -> String {
    let outcome = item["outcome"].as_str().unwrap_or("uncertain");
    let id = item["id"].as_str().unwrap_or("Command");
    let mut text = format!("{outcome} · {id}");
    for (i, row) in item["before"].as_array().into_iter().flatten().enumerate() {
        let device = row["device"].as_str().map(|d| format!(" {d:?}")).unwrap_or_default();
        let clip = row["clip"].as_u64().map(|c| format!(" clip {c}")).unwrap_or_default();
        let unit = row["unit"].as_str().unwrap_or("");
        let field = row["parameter"].as_str().unwrap_or("");
        let value = |v: &V| if v.is_null() { "unknown".into() } else { format!("{v} {unit}").trim().to_string() };
        text.push_str(&format!(
            "\n{}{}{} · {}  {} → {}",
            row["name"],
            device,
            clip,
            field,
            value(&row["value"]),
            value(&item["after"][i]["value"])
        ));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fader_readback_verifies_result_and_preserves_other_edits() -> R<()> {
        let p = json!({"tracks":[3],"db":-1});
        let mut before = json!({"tracks":[{"id":3,"name":"Bass","volume_db":-6.0},{"id":4,"mute":false}]});
        let mut after = before.clone();
        after["tracks"][0]["volume_db"] = json!(-7.0);
        let id = "track.adjustVolume";
        let old = extract(&mut before, id, &p, false)?;
        let new = extract(&mut after, id, &p, true)?;
        let item = json!({"id":id,"before":old,"after":new,"outcome":"verified"});
        assert_eq!(before, after);
        assert!(verify(id, &p, &item, &json!({"volume_db":[-7.0]})));
        assert!(!verify(id, &p, &item, &json!({"volume_db":[-6.0]})));
        let summary = line(&item);
        assert!(summary.contains("Bass") && summary.contains("-6.0 dB → -7.0 dB"));
        after["tracks"][1]["mute"] = json!(true);
        assert_ne!(before, after);
        assert!(extract(&mut after, id, &p, true).is_err());
        Ok(())
    }

    #[test]
    fn device_identity_survives_masking_and_every_clip_is_checked() -> R<()> {
        let mut state = json!({"main":[{"device_id":78,"index":0,"kind":"builtin","id":"utility","name":"Utility",
            "params":[{"id":"width","value":1.0,"min":0,"max":2,"unit":"ratio"}]}]});
        let p = json!({"track":"main","device":0,"param":"width","value":1.1});
        let rows = extract(&mut state, "device.setParam", &p, false)?;
        assert_eq!(rows.first().map(|r| r["unit"].as_str()), Some(Some("ratio")));
        assert_eq!(state["main"][0]["device_id"], 78);
        let mut clips = json!({"tracks":[{"id":1,"name":"Bass"}],"clips":[{"id":2,"track":1,"enabled":false},{"id":3,"track":1,"enabled":true}]});
        let p = json!({"clips":[{"clip":2},{"clip":3}],"enabled":false});
        let after = extract(&mut clips, "clip.setEnabled", &p, true)?;
        assert!(!verify("clip.setEnabled", &p, &json!({"after":after}), &V::Null));
        Ok(())
    }
}
