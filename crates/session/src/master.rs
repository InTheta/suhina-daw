// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Reviewable Main edits. Only the Main device list crosses from the scratch session.

use crate::{Session, devices::device_json, plugin_key_at};
use serde_json::{Value, json};
use std::path::PathBuf;
use suhina_model::{Device, DeviceKind, Project, TrackId};

mod reviews;
pub use reviews::MasterReview;
pub(crate) use reviews::{Record, Reviews};

const NATIVE: [&str; 4] = ["eq", "utility", "multiband", "limiter"];

/// An isolated candidate, tied to the open document and the plug-ins it was prepared against.
pub struct MasterPlan {
    identity: u64,
    revision: u64,
    source: Option<PathBuf>,
    stamps: Vec<(u64, Option<(u64, u64)>)>,
    candidate: Project,
    devices: Vec<Device>,
    details: Value,
}

fn chain(p: &Project) -> &[Device] {
    p.main_channel().map_or(&[], |c| c.devices.as_slice())
}

fn limiter(d: &Device, installed: &str) -> bool {
    let id = match &d.kind {
        DeviceKind::Builtin(id)
        | DeviceKind::Clap { id }
        | DeviceKind::Vst3 { id }
        | DeviceKind::Au { id }
        | DeviceKind::Au3 { id }
        | DeviceKind::Foreign { id, .. } => id.as_str(),
        _ => "",
    };
    let text = format!("{} {id} {installed}", d.name).to_lowercase();
    ["limiter", "ozone", "maximizer", "maximiser", "pro-l"].iter().any(|word| text.contains(word))
}

fn builtin_params(entry: &Value) -> Vec<Value> {
    entry["params"].as_array().into_iter().flatten()
        .filter(|p| entry["id"]!="eq" || !suhina_model::EQ_PASSING.contains(&p["id"].as_str().unwrap_or_default()))
        .map(|p|json!({"id":p["id"],"name":p["name"],"kind":p["kind"],"min":p["min"],"max":p["max"],"unit":p["unit"],"value":p["value"]})).collect()
}

fn hosted_param(d: &Device, p: &suhina_plugins::ParamInfo) -> Option<Value> {
    let span = p.max - p.min;
    if !p.automatable
        || p.read_only
        || p.hidden
        || p.steps != 0
        || p.list
        || !span.is_finite()
        || span <= 0.0
        || d.hidden_params.contains(&p.id)
        || p.name.to_lowercase().contains("bypass")
    {
        return None;
    }
    let current =
        d.params.iter().rev().find(|v| suhina_engine::param_id(&v.id) == Some(p.id)).map_or(p.value, |v| v.value);
    if !(p.min..=p.max).contains(&current) {
        return None;
    }
    Some(json!({"id":p.id.to_string(),"name":p.name,"kind":"continuous","min":0,"max":1,
        "value":(current-p.min)/span,"unit":"normalized","native_min":p.min,"native_max":p.max}))
}

impl Session {
    /// Current Main order and controls that are safe to propose, without exposing plug-in paths.
    pub fn master_context(&mut self) -> Value {
        let native: Vec<_> = NATIVE
            .iter()
            .filter_map(|&id| {
                let info = suhina_device_registry::info(id)?;
                let device = Device::new(&*info.name, DeviceKind::Builtin(id.into()));
                Some(json!({"id":id,"name":info.name,"params":builtin_params(&device_json(&[0],&device))}))
            })
            .collect();
        let mut warnings = Vec::new();
        let mut devices = Vec::new();
        let mut count = 0;
        for (index, d) in chain(&self.project).iter().enumerate() {
            let entry = device_json(&[index], d);
            let mut params = Vec::new();
            let mut installed = String::new();
            let mut id = Value::Null;
            if let DeviceKind::Builtin(name) = &d.kind {
                id = json!(name);
                if NATIVE.contains(&name.as_str()) {
                    params = builtin_params(&entry);
                }
            } else if matches!(
                d.kind,
                DeviceKind::Clap { .. }
                    | DeviceKind::Vst2 { .. }
                    | DeviceKind::Vst3 { .. }
                    | DeviceKind::Au { .. }
                    | DeviceKind::Au3 { .. }
            ) {
                id = entry["id"].clone();
                if let Some(key) = plugin_key_at(&self.project, TrackId::MAIN, index)
                    && let Some(plugin) = self.plugins.loaded(key)
                {
                    installed = plugin.name;
                    if plugin.status == "running" && plugin.found == "same" {
                        if let Some(list) = self.plugins.listed(key) {
                            params = list.iter().filter_map(|p| hosted_param(d, p)).collect();
                        } else {
                            self.plugins.list_params(key);
                        }
                    }
                }
            }
            let limits = limiter(d, &installed)
                || suhina_model::walk_devices(std::slice::from_ref(d)).iter().any(|(_, child)| limiter(child, ""));
            if limits {
                count += 1;
            }
            if !d.enabled || params.is_empty() {
                warnings
                    .push(format!("Main {index} ({}) is bypassed, unsupported or unavailable for editing.", d.name));
            }
            devices.push(json!({"index":index,"device_id":d.id.0,"id":id,"name":d.name,"kind":entry["kind"],
                "enabled":d.enabled,"available":!params.is_empty(),"limiter":limits,"params":params}));
        }
        if count > 1 {
            warnings.push("Main already contains multiple potential limiters. Review the chain first.".into());
        }
        json!({"native":native,"devices":devices,"warnings":warnings,"has_limiter":count>0})
    }

    /// Validate a bounded proposal against the current Main, without altering playback or undo.
    pub fn master_plan(&mut self, changes: &Value) -> Result<MasterPlan, String> {
        let changes =
            changes.as_array().filter(|a| (1..=8).contains(&a.len())).ok_or("Provide one to eight Main changes")?;
        if self.comparing_mix() || self.is_recording() {
            return Err("End comparison or recording before staging a proposal".into());
        }
        let context = self.master_context();
        let entries = context["devices"].as_array().ok_or("No Main devices")?;
        let mut limit = entries.iter().position(|d| d["limiter"] == true);
        if entries.iter().filter(|d| d["limiter"] == true).count() > 1 {
            return Err("Review multiple existing limiters first".into());
        }
        let mut draft = Session::new(self.project.clone());
        let mut seen = Vec::new();
        let mut receipts = Vec::new();
        let mut added_limiter = false;
        let mut inserted = Vec::new();
        for change in changes {
            let fields =
                change.as_object().filter(|m| m.len() == 2).ok_or("Each change needs one target and params")?;
            let params = change["params"].as_object().ok_or("Expected a parameter map")?;
            let mut added = false;
            let (index, entry) = if let Some(id) =
                fields.get("id").and_then(Value::as_str).filter(|id| NATIVE.contains(id))
            {
                let mut matches = entries.iter().enumerate().filter(|(_, d)| d["kind"] == "builtin" && d["id"] == id);
                let first = matches.next();
                if matches.next().is_some() {
                    return Err(format!("Multiple {id} devices. Choose a device index"));
                }
                if let Some((i, d)) = first {
                    (i, d)
                } else {
                    if inserted.contains(&id) {
                        return Err("Duplicate Main target".into());
                    }
                    inserted.push(id);
                    if added_limiter || (id == "limiter" && limit.is_some()) {
                        return Err("Keep a single limiter at the end of Main".into());
                    }
                    let i = limit.unwrap_or(chain(&draft.project).len());
                    draft
                        .execute("device.add", &json!({"track":"main","position":i,"id":id}))
                        .map_err(|e| e.to_string())?;
                    added = true;
                    added_limiter = id == "limiter";
                    if let Some(n) = &mut limit {
                        *n += 1;
                    }
                    (
                        i,
                        context["native"]
                            .as_array()
                            .and_then(|a| a.iter().find(|d| d["id"] == id))
                            .ok_or("Unsupported native device")?,
                    )
                }
            } else {
                let i = fields
                    .get("device")
                    .and_then(Value::as_u64)
                    .and_then(|n| usize::try_from(n).ok())
                    .ok_or("Unknown Main target")?;
                (i, entries.get(i).ok_or("Missing Main device")?)
            };
            let index = if added {
                index
            } else {
                if entry["enabled"] != true || entry["available"] != true {
                    return Err("Main target is bypassed or unavailable".into());
                }
                chain(&draft.project).iter().position(|d| entry["device_id"] == d.id.0).ok_or("Main target changed")?
            };
            let target = chain(&draft.project).get(index).ok_or("Missing Main target")?;
            if seen.contains(&target.id) {
                return Err("Duplicate Main target".into());
            }
            seen.push(target.id);
            let mut edits = Vec::new();
            for (key, value) in params {
                let (control, p) = entry["params"]
                    .as_array()
                    .and_then(|a| a.iter().enumerate().find(|(_, p)| p["id"] == key.as_str()))
                    .ok_or_else(|| format!("Unsupported parameter {key}"))?;
                let after = value.as_f64().filter(|v| v.is_finite()).ok_or("Expected a finite number")?;
                let before = p["value"].as_f64().ok_or("Parameter value unavailable")?;
                if after < p["min"].as_f64().ok_or("Missing minimum")?
                    || after > p["max"].as_f64().ok_or("Missing maximum")?
                    || (p["kind"] != "continuous" && after.fract() != 0.0)
                {
                    return Err(format!("Invalid value for {key}"));
                }
                if chain(&draft.project)[index].automation.iter().any(|lane| {
                    lane.param == *key
                        || (p["native_min"].is_number()
                            && suhina_engine::param_id(&lane.param) == suhina_engine::param_id(key))
                }) {
                    return Err(format!("{key} has automation"));
                }
                if before == after && !added {
                    continue;
                }
                let actual = match (p["native_min"].as_f64(), p["native_max"].as_f64()) {
                    (Some(lo), Some(hi)) => lo + after * (hi - lo),
                    _ => after,
                };
                draft
                    .execute("device.setParam", &json!({"track":"main","device":index,"param":key,"value":actual}))
                    .map_err(|e| e.to_string())?;
                edits.push(json!({"position":control + 1,"id":key,"name":p["name"],"before":before,"after":after,"unit":p["unit"]}));
            }
            if !added && edits.is_empty() {
                return Err("Main change would have no effect".into());
            }
            receipts.push(json!({"device":index,"id":entry["id"],"name":entry["name"],"added":added,"params":edits}));
        }
        let devices = chain(&draft.project).to_vec();
        for (receipt, id) in receipts.iter_mut().zip(seen) {
            receipt["device"] = json!(devices.iter().position(|d| d.id == id));
        }
        let stamps = (0..entries.len())
            .filter_map(|i| plugin_key_at(&self.project, TrackId::MAIN, i))
            .map(|k| (k, self.plugins.master_stamp(k)))
            .collect();
        let mut candidate = self.project_as_heard();
        let main = candidate.channel_of_track_mut(TrackId::MAIN).ok_or("Missing Main channel")?;
        let mut heard = Vec::new();
        for device in &devices {
            let mut copy = main.devices.iter().find(|d| d.id == device.id).unwrap_or(device).clone();
            copy.params.clone_from(&device.params);
            heard.push(copy);
        }
        main.devices = heard;
        candidate.next_id = draft.project.next_id;
        Ok(MasterPlan {
            identity: self.identity,
            revision: self.change_count(),
            source: self.source().map(PathBuf::from),
            stamps,
            candidate,
            devices,
            details: json!({"changes":receipts,"warnings":context["warnings"]}),
        })
    }
}

impl MasterPlan {
    /// Whether this exact session still matches the reviewed chain.
    pub fn valid(&self, s: &Session) -> bool {
        self.identity == s.identity
            && self.revision == s.change_count()
            && self.source.as_deref() == s.source()
            && !s.comparing_mix()
            && !s.is_recording()
            && self.stamps.iter().all(|(key, stamp)| s.plugins.master_stamp(*key) == *stamp)
    }
    /// Per-device, per-parameter review values.
    pub fn details(&self) -> Value {
        self.details.clone()
    }
    /// Offline render input with the session's plug-in states.
    pub fn candidate(&self) -> Project {
        self.candidate.clone()
    }
    /// Commit only the proposed chain as one undoable edit.
    pub fn apply(self, s: &mut Session) -> Result<(), String> {
        if !self.valid(s) {
            return Err("The project changed. Review a new proposal".into());
        }
        let before = s.project.clone();
        s.project.channel_of_track_mut(TrackId::MAIN).ok_or("Missing Main channel")?.devices = self.devices;
        s.project.next_id = self.candidate.next_id;
        if s.update_player(None).is_err() {
            s.project = before;
            return Err("The player could not accept the Main proposal".into());
        }
        s.sync.behind = false;
        s.push_undo(before);
        s.history.changes = s.history.changes.wrapping_add(1);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session() -> Session {
        Session::new(crate::blank_project())
    }

    #[test]
    fn preview_is_isolated_and_accept_is_one_step() {
        let mut s = session();
        s.execute("device.add", &json!({"track":"main","id":"utility"})).unwrap();
        s.execute("device.add", &json!({"track":"main","id":"limiter"})).unwrap();
        let before = s.project.clone();
        let rev = s.change_count();
        let plan = s
            .master_plan(
                &json!([{"id":"utility","params":{"gain":-6}},{"id":"eq","params":{}},{"id":"multiband","params":{}}]),
            )
            .unwrap();
        assert_eq!(s.project, before);
        assert_eq!(s.change_count(), rev);
        assert_eq!(plan.details()["changes"][0]["params"][0]["before"], 0.0);
        assert_eq!(plan.details()["changes"][0]["params"][0]["after"], -6.0);
        let preview = plan.candidate();
        assert_eq!(chain(&preview).len(), 4);
        assert_eq!(chain(&preview)[3].id, chain(&before)[1].id);
        plan.apply(&mut s).unwrap();
        assert_eq!(s.project, preview);
        assert_eq!(s.change_count(), rev + 1);
        assert!(s.undo().unwrap());
        assert_eq!(chain(&s.project), chain(&before));
        assert!(s.redo().unwrap());
        assert_eq!(chain(&s.project), chain(&preview));
    }

    #[test]
    fn editing_then_undoing_invalidates_review() {
        let mut s = session();
        let plan = s.master_plan(&json!([{"id":"eq","params":{}}])).unwrap();
        assert!(!plan.valid(&session()));
        s.execute("device.add", &json!({"track":"main","id":"utility"})).unwrap();
        assert!(!plan.valid(&s));
        assert!(s.undo().unwrap());
        assert!(plan.apply(&mut s).is_err());
        assert!(chain(&s.project).is_empty());
    }

    #[test]
    fn rejects_invalid_edits_without_touching_project() {
        let mut s = session();
        let before = s.project.clone();
        for edits in [
            json!([{"id":"eq","params":{}},{"id":"utility","params":{"gain":9999}}]),
            json!([{"id":"utility","params":{"bogus":1}}]),
            json!([{"id":"limiter","params":{}},{"id":"limiter","params":{}}]),
            json!([{"id":"eq","params":{}},{"id":"eq","params":{}}]),
            json!([{"device":0,"params":{"15":0.5}}]),
        ] {
            assert!(s.master_plan(&edits).is_err())
        }
        assert_eq!(s.project, before);
        assert_eq!(s.change_count(), 0);
    }

    #[test]
    fn hosted_controls_are_normalized_and_scratch_edits_use_plain_values() {
        let mut project = crate::blank_project();
        let d = Device::new("Effect", DeviceKind::Clap { id: "test.effect".into() });
        let mut control = suhina_plugins::ParamInfo {
            id: 42,
            name: "Gain".into(),
            group: String::new(),
            min: -12.0,
            max: 12.0,
            default: 0.0,
            value: -6.0,
            text: String::new(),
            steps: 0,
            list: false,
            automatable: true,
            read_only: false,
            hidden: false,
        };
        let p = hosted_param(&d, &control).unwrap();
        assert_eq!(p["value"], 0.25);
        control.read_only = true;
        assert!(hosted_param(&d, &control).is_none());
        control.read_only = false;
        control.steps = 1;
        assert!(hosted_param(&d, &control).is_none());
        project.channel_of_track_mut(TrackId::MAIN).unwrap().devices.push(d);
        let mut scratch = Session::new(project);
        scratch.execute("device.setParam", &json!({"track":"main","device":0,"param":"42","value":6.0})).unwrap();
        assert_eq!(chain(&scratch.project)[0].params[0].value, 6.0);
    }

    #[test]
    fn missing_ozone_cannot_be_edited_or_doubled() {
        let mut p = crate::blank_project();
        p.channel_of_track_mut(TrackId::MAIN)
            .unwrap()
            .devices
            .push(Device::new("Ozone 12", DeviceKind::Vst3 { id: "0".repeat(32) }));
        let mut s = Session::new(p);
        assert_eq!(s.master_context()["has_limiter"], true);
        assert!(s.master_plan(&json!([{"device":0,"params":{"12":0.5}}])).is_err());
        assert!(s.master_plan(&json!([{"id":"limiter","params":{}}])).is_err());
        assert!(s.master_plan(&json!([{"id":"utility","params":{"gain":-3}}])).is_ok());
    }
}
