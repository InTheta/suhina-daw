// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later
//! Pressure desktop worker and stdio source server. Never runs on the audio thread.
#![forbid(unsafe_code)]
mod agents;
mod benchmark;
mod library;
mod recover;
mod rpc;
mod writing;
use serde_json::{Value as V, json};
use std::{
    env, fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};
use uuid::Uuid;
type R<T> = Result<T, Box<dyn std::error::Error>>;
fn home() -> R<PathBuf> {
    Ok(PathBuf::from(env::var_os("USERPROFILE").or_else(|| env::var_os("HOME")).ok_or("No user folder")?)
        .join("Music/Pressure"))
}
fn entry() -> R<keyring::Entry> {
    Ok(keyring::Entry::new_with_target("StudioLab/openrouter", "StudioLab", "openrouter")?)
}
fn key() -> R<String> {
    let k = env::var("OPENROUTER_API_KEY")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .or_else(|| String::from_utf8(entry().ok()?.get_secret().ok()?).ok())
        .ok_or("Set the OpenRouter key first.")?;
    if k.trim().is_empty() {
        return Err("Missing key".into());
    }
    Ok(k.trim().into())
}
fn binary(name: &str) -> R<PathBuf> {
    if name == "Codex"
        && let Some(root) = env::var_os("APPDATA")
    {
        let dir = PathBuf::from(root).join("npm/node_modules/@openai/codex/node_modules/@openai");
        for package in ["codex-win32-x64", "codex-win32-arm64"] {
            if let Ok(items) = fs::read_dir(dir.join(package).join("vendor")) {
                for item in items.flatten() {
                    let p = item.path().join("bin/codex.exe");
                    if p.is_file() {
                        return Ok(p);
                    }
                }
            }
        }
    }
    let file = match name {
        "Codex" => "codex.exe",
        "Claude Code" => "claude.exe",
        _ => return Err("Unknown provider".into()),
    };
    env::split_paths(&env::var_os("PATH").unwrap_or_default())
        .filter(|p| p.is_absolute())
        .map(|p| p.join(file))
        .find(|p| p.is_file())
        .ok_or_else(|| "CLI not found".into())
}
fn command(path: &Path) -> Command {
    let mut c = Command::new(path);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x08000000);
    }
    for (k, _) in env::vars_os() {
        if [
            "ANTHROPIC_",
            "OPENAI_",
            "CLAUDE_CODE_",
            "CLAUDECODE",
            "CODEX_THREAD",
            "CODEX_INTERNAL",
            "OPENROUTER_",
            "GOOGLE_API_KEY",
            "GEMINI_API_KEY",
        ]
        .iter()
        .any(|prefix| k.to_string_lossy().starts_with(prefix))
        {
            c.env_remove(k);
        }
    }
    c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
    c
}
fn run(c: Command, text: &str, secs: u64) -> R<String> {
    run_until(c, text, secs, || false)
}
fn run_until(mut c: Command, text: &str, secs: u64, cancelled: impl Fn() -> bool) -> R<String> {
    if cancelled() {
        return Err("Task cancelled".into());
    }
    let mut child = c.spawn()?;
    if let Some(mut input) = child.stdin.take() {
        input.write_all(text.as_bytes())?;
    }
    let reader = child.stdout.take().ok_or("No stdout")?;
    let task = std::thread::spawn(move || {
        let mut b = String::new();
        reader.take(4_000_000).read_to_string(&mut b).map(|_| b)
    });
    let start = std::time::Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            if !status.success() {
                return Err("Provider failed".into());
            }
            return Ok(task.join().map_err(|_| "Output failed")??);
        }
        if cancelled() || start.elapsed() > Duration::from_secs(secs) {
            let _ = child.kill();
            let _ = child.wait();
            return Err("Provider timeout".into());
        }
        std::thread::sleep(Duration::from_millis(40));
    }
}
fn status(name: &str) -> R<&'static str> {
    if name == "OpenRouter" {
        key()?;
        return Ok("Connected · OpenRouter");
    }
    let dir = tempfile::tempdir()?;
    let mut c = command(&binary(name)?);
    c.current_dir(dir.path());
    if name == "Codex" {
        c.args(["login", "status"]).stderr(Stdio::null());
        run(c, "", 15)?;
        return Ok("Connected · Codex");
    }
    c.args(["auth", "status", "--json"]);
    let v: V = serde_json::from_str(&run(c, "", 15)?)?;
    if v["loggedIn"] == true && v["authMethod"] == "claude.ai" {
        return Ok("Connected · Claude");
    }
    Err("Sign in".into())
}
fn http() -> ureq::Agent {
    ureq::Agent::config_builder()
        .tls_config(
            ureq::tls::TlsConfig::builder()
                .provider(ureq::tls::TlsProvider::NativeTls)
                .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                .build(),
        )
        .max_redirects(0)
        .timeout_global(Some(Duration::from_secs(360)))
        .build()
        .into()
}
fn router(body: V) -> R<ureq::Body> {
    let r = http()
        .post("https://openrouter.ai/api/v1/chat/completions")
        .header("Authorization", format!("Bearer {}", key()?))
        .send_json(body)?;
    if r.status().as_u16() != 200 {
        return Err("OpenRouter failed".into());
    }
    Ok(r.into_body())
}
fn dispatch(v: &V) -> R<V> {
    match v["op"].as_str().unwrap_or_default() {
        "status" => Ok(
            json!({"Codex":status("Codex").unwrap_or("Check Codex login"),"Claude Code":status("Claude Code").unwrap_or("Check Claude login"),"OpenRouter":status("OpenRouter").unwrap_or("Set OpenRouter key")}),
        ),
        "connection_probe" => recover::probe(v),
        "control" => agents::ask(v, true),
        "master_advice" => agents::master::ask(v),
        "studio_writing" => writing::draft(v),
        "" | "review" => agents::ask(v, false),
        _ => library::dispatch(v),
    }
}
fn main() -> R<()> {
    if env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("benchmark")) {
        return benchmark::run();
    }
    if let Some(real) = env::var_os("PRESSURE_REAL_APPDATA") {
        // Start a clean worker with the normal provider profile. The DAW keeps its own settings.
        let code = Command::new(env::current_exe()?)
            .args(env::args_os().skip(1))
            .env("APPDATA", real)
            .env_remove("PRESSURE_REAL_APPDATA")
            .status()?;
        if !code.success() {
            return Err("Worker failed".into());
        }
        return Ok(());
    }
    match env::args().nth(1).as_deref() {
        Some("recover") => recover::run(),
        Some("sources") => rpc::serve(None),
        Some("session") => rpc::serve(Some(PathBuf::from(env::args_os().nth(2).ok_or("Missing scope")?))),
        Some("key") => {
            let k = rpassword::prompt_password("OpenRouter API key (hidden): ")?;
            if k.trim().is_empty() || !k.trim().bytes().all(|b| b.is_ascii_graphic()) {
                return Err("Invalid key".into());
            }
            entry()?.set_secret(k.trim().as_bytes())?;
            println!("Saved to Windows Credential Manager.");
            Ok(())
        }
        None => {
            let v: V = serde_json::from_reader(io::stdin().take(4_000_000))?;
            let result = dispatch(&v).unwrap_or_else(|e| {
                if v["op"] == "control" {
                    return json!({"ok":false,"status":"failed","actions":"","receipts":[],"message":"Control interrupted. Inspect the project before repeating any edits.","request_id":v["request_id"],"project":v["project"],"provider":v["provider"]});
                }
                let msg = match v["op"].as_str() {
                    Some("studio_writing") => "No complete writing draft. Check OpenRouter access and usage before making another request.",
                    Some("master_advice") => "No verified mastering proposal. Check the measured context, agent login and native parameter ranges.",
                    Some("studio_lyria") if key().is_err() => "Set your OpenRouter key before generating.",
                    Some("studio_lyria") => "No verified audio. Check OpenRouter usage before retrying.",
                    Some(op) if op.starts_with("suno") || op == "studio_group" => {
                        "Suno request failed. Check sign-in, permissions and source IDs."
                    }
                    _ => "No verified reply. Check account access and MCP permissions.",
                };
                json!({"ok":false,"message":msg,"error":msg,"needs_login":e.to_string()=="login"})
            });
            println!("{result}");
            Ok(())
        }
        _ => Err("Use recover, sources, session or key".into()),
    }
}

#[cfg(test)]
mod checks;
