// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later
//! Run isolated desktop processes. Preserve raw measurements even when the driver falls back.
use super::{Command, Duration, Path, PathBuf, R, Stdio, V, Write, env, fs, json};
use std::time::Instant;
mod fixture;

const SCENARIOS: [&str; 4] = ["dry", "prechain", "limiter", "ozone"];
const VIEWS: [&str; 2] = ["arrangement", "mastering"];
const BUFFERS: [u32; 3] = [128, 256, 512];

fn execute(cmd: &mut Command, timeout: u64) -> R<u128> {
    execute_until(cmd, timeout, None)
}

fn execute_until(cmd: &mut Command, timeout: u64, report: Option<&Path>) -> R<u128> {
    let mut published: Option<Instant> = None;
    let start = Instant::now();
    let mut child = cmd.stdin(Stdio::null()).stdout(Stdio::null()).spawn()?;
    loop {
        if let Some(status) = child.try_wait()? {
            return if status.success() { Ok(start.elapsed().as_millis()) } else { Err("Process failed".into()) };
        }
        // A hosted plug-in may dirty the throwaway copy when the editor closes.
        // Never wait a whole measurement interval after a report has been delivered.
        if published.is_none() && report.is_some_and(|path| path.is_file()) {
            published = Some(Instant::now());
        }
        if published.is_some_and(|instant| instant.elapsed() >= Duration::from_secs(5)) {
            child.kill()?;
            child.wait()?;
            return Err("Disposable editor did not exit after publishing".into());
        }
        if start.elapsed().as_secs() >= timeout {
            let _ = child.kill();
            child.wait()?;
            return Err("Timed out waiting for benchmark process".into());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn classify(stats: &V, scenario: &str, view: &str, buffer: u32) -> &'static str {
    if stats["ok"] != true
        || stats["scenario"] != scenario
        || stats["view"] != view
        || stats["callbacks"].as_u64().unwrap_or_default() == 0
        || stats["ui_frames"].as_u64().unwrap_or_default() == 0
    {
        return "failed";
    }
    if stats["sample_rate"] != 48000 || stats["buffer_frames"] != buffer || stats["fallback"] == true {
        return "unsupported";
    }
    if scenario == "ozone"
        && !stats["main_devices"].as_array().is_some_and(|devices| {
            devices.iter().any(|d| {
                d["name"] == "Ozone 11 Maximizer"
                    && d["plugin_name"] == "Ozone 11 Maximizer"
                    && d["plugin_state_refused"] == false
                    && d["enabled"] == true
                    && d["plugin_status"] == "running"
                    && d["plugin_blocks"].as_u64().is_some_and(|n| n > 0)
            })
        })
    {
        return "unverified_plugin";
    }
    "measured"
}

// --data-dir controls settings.txt. Window state and plugin discovery also use
// the platform profile, so give each child a disposable profile and copy only
// catalog metadata and opt-outs. Never inherit projects or credentials.
fn isolated(exe: &Path, root: &Path, profile: Option<&Path>) -> R<Command> {
    let mut cmd = Command::new(exe);
    cmd.env("APPDATA", root)
        .env("XDG_CONFIG_HOME", root)
        .env("XDG_DATA_HOME", root)
        .env("SUHINA_DATA", root)
        .env_remove("SUHINA_TRACE")
        .env_remove("PRESSURE_REAL_APPDATA");
    if let Some(source) = profile {
        let target = root.join(if cfg!(windows) { "Suhina" } else { "suhina" });
        fs::create_dir_all(&target)?;
        for file in [
            "plugin-catalog.json",
            "plugin-folders.json",
            "plugin-hosting.json",
            "plugin-disabled.json",
            "plugin-ara-disabled.json",
        ] {
            if source.join(file).is_file() {
                fs::copy(source.join(file), target.join(file))?;
            }
        }
    }
    Ok(cmd)
}

struct Run<'a> {
    profile: Option<&'a Path>,
    desktop: &'a Path,
    project: &'a Path,
    scenario: &'a str,
    view: &'a str,
    buffer: u32,
    warmup: u64,
    seconds: u64,
}

impl Run<'_> {
    fn measure(&self) -> R<V> {
        let folder = tempfile::tempdir()?;
        let output = folder.path().join("stats.json");
        fs::write(
            folder.path().join("settings.txt"),
            format!("audio_sample_rate = 48000\naudio_buffer = {}\n", self.buffer),
        )?;
        let mut cmd = isolated(self.desktop, folder.path(), self.profile)?;
        cmd.arg("--new-instance")
            .arg("--data-dir")
            .arg(folder.path())
            .arg(self.project)
            .env("PRESSURE_STUDIO", "1")
            .env("PRESSURE_BENCH_PROJECT", self.project)
            .env("PRESSURE_BENCH_OUTPUT", &output)
            .env("PRESSURE_BENCH_SCENARIO", self.scenario)
            .env("PRESSURE_BENCH_VIEW", self.view)
            .env("PRESSURE_BENCH_WARMUP", self.warmup.to_string())
            .env("PRESSURE_BENCH_SECONDS", self.seconds.to_string());
        let outcome = execute_until(&mut cmd, self.warmup + self.seconds + 60, Some(&output));
        if !output.is_file() {
            outcome?;
            return Err("No desktop report".into());
        }
        let mut stats: V = serde_json::from_slice(&fs::read(output)?)?;
        if let Err(e) = outcome {
            if !stats.is_object() {
                return Err(e);
            }
            // Preserve the completed measurement separately from the exit failure.
            stats["measurement_complete"] = stats["ok"].clone();
            stats["ok"] = json!(false);
            stats["exit_error"] = json!(e.to_string());
        }
        Ok(stats)
    }
}

fn record(report: &mut fs::File, row: V) -> R<()> {
    writeln!(report, "{row}")?;
    report.flush()?;
    println!("{row}");
    Ok(())
}

pub(super) fn run() -> R<()> {
    let mut args = env::args().skip(2);
    let desktop = PathBuf::from(args.next().ok_or("Missing desktop executable")?);
    let target = args.next().ok_or("Missing output JSONL path")?;
    let (mut fixture, mut cli, mut scenario, mut view, mut buffer) = (None, None, None, None, None);
    let mut smoke = false;
    let mut matrix = false;
    let mut profile = env::var_os("APPDATA").map(|p| PathBuf::from(p).join("Suhina"));
    while let Some(flag) = args.next() {
        if flag == "--matrix" {
            matrix = true;
            continue;
        }
        if flag == "--smoke" {
            smoke = true;
            continue;
        }
        let value = args.next().ok_or("Missing option value")?;
        match flag.as_str() {
            "--profile" => profile = Some(PathBuf::from(value)),
            "--fixture" => fixture = Some(env::current_dir()?.join(value)),
            "--cli" => cli = Some(PathBuf::from(value)),
            "--scenario" if SCENARIOS.contains(&value.as_str()) => scenario = Some(value),
            "--view" if VIEWS.contains(&value.as_str()) => view = Some(value),
            "--buffer" if (64..=4096).contains(&value.parse::<u32>()?) => buffer = Some(value.parse::<u32>()?),
            _ => return Err("Unknown benchmark option or invalid selection".into()),
        }
    }
    let (warmup, seconds, passes) = if smoke {
        if !matrix {
            scenario.get_or_insert_with(|| "dry".into());
            view.get_or_insert_with(|| "arrangement".into());
            buffer.get_or_insert(256);
        }
        (1, 2, 1)
    } else {
        (10, 60, 3)
    };
    if !desktop.is_file() {
        return Err("Missing desktop executable".into());
    }
    let mut report = fs::File::create_new(target)?;
    let root = tempfile::tempdir()?;
    let synthetic =
        if fixture.is_none() { fixture::synthetic(root.path(), (warmup + seconds + 5) as u32)? } else { V::Null };
    for name in SCENARIOS {
        if scenario.as_ref().is_some_and(|s| s != name) {
            continue;
        }
        let project = fixture::prepare(root.path(), fixture.as_deref(), &synthetic, name);
        if let (Some(exe), Ok(path)) = (&cli, &project) {
            let wav = root.path().join(format!("{name}.wav"));
            let result = execute(
                isolated(exe, root.path(), profile.as_deref())?
                    .arg("render")
                    .arg(path)
                    .arg("-o")
                    .arg(&wav)
                    .args(["--sample-rate", "48000"]),
                300,
            );
            let mut row = json!({"type":"offline","scenario":name,"sample_rate":48000,"status":"failed",
                "fixture":if fixture.is_some() {"local"} else {"synthetic"},"plugin_verified":null});
            match result {
                Ok(ms) if wav.metadata().is_ok_and(|m| m.len() > 44) => {
                    row["wall_ms"] = json!(ms);
                    row["status"] = json!("rendered");
                }
                Err(e) => row["error"] = json!(e.to_string()),
                _ => row["error"] = json!("Empty export"),
            }
            record(&mut report, row)?;
        }
        let requested = buffer.as_ref().map_or(BUFFERS.as_slice(), std::slice::from_ref);
        for &frames in requested {
            for screen in VIEWS {
                if view.as_ref().is_some_and(|v| v != screen) {
                    continue;
                }
                for pass in 1..=passes {
                    let mut row = json!({"type":"playback","scenario":name,"view":screen,"pass":pass,
                        "fixture":if fixture.is_some() {"local"} else {"synthetic"},"warmup_seconds":warmup,
                        "seconds":seconds,"requested_sample_rate":48000,"requested_buffer_frames":frames,
                        "nominal_budget_ms":f64::from(frames)/48.0,"status":"failed"});
                    match &project {
                        Ok(path) => {
                            let run = Run {
                                profile: profile.as_deref(),
                                desktop: &desktop,
                                project: path,
                                scenario: name,
                                view: screen,
                                buffer: frames,
                                warmup,
                                seconds,
                            };
                            match run.measure() {
                                Ok(stats) => {
                                    row["status"] = json!(classify(&stats, name, screen, frames));
                                    row["stats"] = stats;
                                }
                                Err(e) => row["error"] = json!(e.to_string()),
                            }
                        }
                        Err(e) => {
                            if name == "ozone" && fixture.is_none() {
                                row["status"] = json!("unsupported");
                            }
                            row["error"] = json!(e.to_string());
                        }
                    }
                    record(&mut report, row)?;
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn synthetic_matrix_uses_twelve_sources_and_distinct_chains() {
        let root = tempfile::tempdir().unwrap();
        let base = fixture::synthetic(root.path(), 1).unwrap();
        assert_eq!(base["project"]["tracks"].as_array().unwrap().len(), 12);
        assert_eq!(fs::metadata(root.path().join("tone-11.wav")).unwrap().len(), 192044);
        for (name, count) in [("dry", 0), ("prechain", 3), ("limiter", 4)] {
            let path = fixture::prepare(root.path(), None, &base, name).unwrap();
            let project: V = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
            assert_eq!(project["project"]["channels"][0]["devices"].as_array().unwrap().len(), count);
        }
        assert!(fixture::prepare(root.path(), None, &base, "ozone").is_err());
    }

    #[test]
    fn fallback_and_missing_host_cannot_pass() {
        let mut stats = json!({"ok":true,"scenario":"dry","view":"mastering","sample_rate":48000,
            "buffer_frames":256,"block_frames":128,"callbacks":12,"ui_frames":4});
        assert_eq!(classify(&stats, "dry", "mastering", 128), "unsupported");
        assert_eq!(classify(&stats, "dry", "mastering", 256), "measured");
        stats["scenario"] = json!("ozone");
        assert_eq!(classify(&stats, "ozone", "mastering", 256), "unverified_plugin");
        stats["main_devices"] = json!([{"name":"Ozone 11 Maximizer","plugin_name":"Ozone 11 Maximizer",
            "plugin_state_refused":false,"plugin_status":"running","enabled":true,"plugin_blocks":1}]);
        assert_eq!(classify(&stats, "ozone", "mastering", 256), "measured");
        stats["main_devices"][0]["plugin_state_refused"] = json!(true);
        assert_eq!(classify(&stats, "ozone", "mastering", 256), "unverified_plugin");
    }

    #[test]
    fn disposable_profile_copies_only_plugin_metadata() {
        let src = tempfile::tempdir().unwrap();
        let dst = tempfile::tempdir().unwrap();
        fs::write(src.path().join("plugin-catalog.json"), "{}").unwrap();
        fs::write(src.path().join("recent.txt"), "private").unwrap();
        let _cmd = isolated(Path::new("unused"), dst.path(), Some(src.path())).unwrap();
        let copy = dst.path().join(if cfg!(windows) { "Suhina" } else { "suhina" });
        assert!(copy.join("plugin-catalog.json").is_file());
        assert!(!copy.join("recent.txt").exists());
    }
}
