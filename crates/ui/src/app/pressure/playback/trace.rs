// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later
//! Disposable playback diagnostics. No state bytes or parameter values leave the editor.
use super::{Instant, Session, Value, json};
use std::collections::BTreeMap;

type Values = BTreeMap<u32, (bool, f64)>;

pub(super) struct Trace {
    key: u64,
    before: Values,
    read_us: u128,
}

fn values(session: &mut Session, key: u64) -> Result<Values, String> {
    let mut out = Values::new();
    for p in session.rack_mut().benchmark_parameters(key).map_err(|e| e.to_string())? {
        if !p.value.is_finite() || out.insert(p.id, (p.read_only, p.value)).is_some() {
            return Err("Invalid hosted parameter list".into());
        }
    }
    if out.values().all(|(read_only, _)| *read_only) {
        return Err("No writable parameters reported".into());
    }
    Ok(out)
}

fn compare(a: &Values, b: &Values) -> Result<Value, String> {
    if a.len() != b.len() {
        return Err("Parameter count changed".into());
    }
    let mut changed = vec![];
    let mut meters = 0;
    for (id, (ro, v)) in a {
        let Some((other, w)) = b.get(id) else { return Err("Parameter identity changed".into()) };
        if ro != other {
            return Err("Parameter access changed".into());
        }
        if v != w {
            if *ro {
                meters += 1;
            } else {
                changed.push(*id);
            }
        }
    }
    Ok(json!({"parameters":a.len(),"writable":a.values().filter(|(ro,_)|!*ro).count(),
        "changed_ids":changed,"read_only_changes":meters}))
}

fn key(s: &Session) -> Result<u64, String> {
    let devices = suhina_engine::plugin_devices(s.project());
    let [d] = devices.as_slice() else { return Err("Trace needs exactly one hosted processor".into()) };
    if d.path.len() != 1 || !s.project().main_channel().is_some_and(|m| m.id == d.channel) {
        return Err("Expected a hosted Main processor".into());
    }
    Ok(d.key)
}

impl Trace {
    pub(super) fn begin(s: &mut Session) -> Result<Self, String> {
        let key = key(s)?;
        let start = Instant::now();
        let before = values(s, key)?;
        Ok(Self { key, before, read_us: start.elapsed().as_micros() })
    }
    pub(super) fn finish(&self, s: &mut Session) -> Result<Value, String> {
        if self.key != key(s)? {
            return Err("Hosted processor identity changed".into());
        }
        let start = Instant::now();
        let after = values(s, self.key)?;
        let elapsed = start.elapsed().as_micros();
        let mut report = compare(&self.before, &after)?;
        let stats = s.rack().periodic_snapshot_stats();
        report["initial_query_us"] = json!(self.read_us);
        report["final_query_us"] = json!(elapsed);
        if stats.failures > 0 {
            return Err("Periodic plug-in state read failed".into());
        }
        report["reads"] = json!(stats.reads);
        report["elapsed_us"] = json!(stats.elapsed.as_micros());
        report["max_us"] = json!(stats.max_elapsed.as_micros());
        report["changes"] = json!(stats.changes);
        report["confirmed_changes"] = json!(stats.confirmed_changes);
        report["dirty"] = json!(stats.dirty);
        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn writable_changes_and_meter_motion_are_distinct() {
        let a = Values::from([(7, (false, 0.2)), (2, (true, 0.5))]);
        let mut b = a.clone();
        b.insert(2, (true, 0.3));
        assert_eq!(compare(&a, &b).unwrap()["changed_ids"], json!([]));
        b.insert(7, (false, 0.4));
        let r = compare(&a, &b).unwrap();
        assert_eq!(r["changed_ids"], json!([7]));
        assert_eq!(r["read_only_changes"], 1);
        b.insert(7, (true, 0.4));
        assert!(compare(&a, &b).is_err());
        b.remove(&7);
        assert!(compare(&a, &b).is_err());
    }
}
