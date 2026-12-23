// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later
//! A replacement MCP client when the host lost its stdio handle. No provider or new thread.
use super::*;
use rpc::Peer;

fn connect_as(source: bool, name: &str) -> R<Peer> {
    let exe = env::current_exe()?;
    let mut child = if source {
        let mut c = command(&exe);
        c.arg("sources");
        c
    } else {
        let mut c = command(&exe.with_file_name(if cfg!(windows) { "suhina-cli.exe" } else { "suhina-cli" }));
        c.args(["mcp", "--attach"]);
        c
    };
    child.current_dir(exe.parent().ok_or("No package directory")?);
    let mut client = Peer::new(child)?;
    client.init_as(name)?;
    Ok(client)
}

fn connect(source: bool) -> R<Peer> {
    connect_as(source, "Pressure Studio recovery")
}

/// Probe only the two local MCP endpoints. A healthy endpoint cannot attest
/// to the state of a different program's stdio pipes.
pub fn probe(input: &V) -> R<V> {
    let key = input["task_key"].as_str().ok_or("Missing probe key")?;
    let count = connect(true)
        .and_then(|mut p| p.call("studio_takes", json!({})))
        .ok()
        .and_then(|v| v["files"].as_array().map(Vec::len));
    let mut peer = connect_as(false, &format!("studio-task:{key}"))?;
    let ok = snapshot(&mut peer).is_ok_and(|s| s["target"] == input["target"] && s["target"]["project"].is_u64());
    Ok(json!({"checked":ok,"files":count}))
}

fn snapshot(peer: &mut Peer) -> R<V> {
    let tabs = peer.call("command_run", json!({"id":"project.list","params":{}}))?;
    let Some(id) = tabs["active"].as_u64() else { return Ok(json!({"tabs":tabs})) };
    let info = peer.call("command_run", json!({"id":"project.info","params":{},"project":id}))?;
    Ok(
        json!({"tabs":tabs,"target":{"project":id,"identity":info["project_id"],"editor":info["editor_instance"],"source":info["source"]},"info":info}),
    )
}

fn validate(request: &V, state: &V) -> R<()> {
    let target = &state["target"];
    if !target["editor"].is_string()
        || !target["project"].is_u64()
        || target["identity"].is_null()
        || target["source"].as_str().is_none_or(str::is_empty)
        || request["target"] != *target
        || !request["id"].is_string()
        || !request["params"].is_object()
    {
        return Err("Missing or changed saved project. Inspect recover status again.".into());
    }
    Ok(())
}

fn endpoint_status() -> R<String> {
    let exe = env::current_exe()?.with_file_name(if cfg!(windows) { "suhina-cli.exe" } else { "suhina-cli" });
    let result = command(&exe).args(["mcp", "--probe"]).output()?;
    if !result.status.success() {
        return Err("Missing matching MCP bridge".into());
    }
    Ok(String::from_utf8(result.stdout)?.trim().to_owned())
}
pub fn run() -> R<()> {
    let result = match env::args().nth(2).as_deref() {
        Some("takes") => connect(true)?.call("studio_takes", json!({}))?,
        None | Some("status") => {
            let status = endpoint_status()?;
            if status != "available" {
                json!({"editor":status,"host":"unknown"})
            } else {
                let mut state = snapshot(&mut connect(false)?)?;
                state["editor"] = json!("verified");
                state["host"] = json!("unknown");
                state
            }
        }
        Some("command") => {
            let request: V = serde_json::from_reader(io::stdin().take(1_000_000))?;
            let mut peer = connect(false)?;
            let state = snapshot(&mut peer)?;
            validate(&request, &state)?;
            // Only a fresh, explicitly targeted command. Never retry an uncertain edit.
            peer.call(
                "command_run",
                json!({"expected_target":state["target"],"project":state["target"]["project"],"id":request["id"],"params":request["params"]}),
            )?
        }
        _ => return Err("Use recover status, takes or command".into()),
    };
    println!("{result}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn recovery_requires_a_fresh_saved_target() {
        let state = json!({"target":{"project":7,"identity":54,"editor":"test","source":"mix.suhina"}});
        let mut request = json!({"target":state["target"],"id":"project.tracks","params":{}});
        assert!(validate(&request, &state).is_ok());
        for key in ["project", "identity", "source", "editor"] {
            let mut stale = state.clone();
            stale["target"][key] = V::Null;
            assert!(validate(&request, &stale).is_err());
            request["target"] = stale["target"].clone();
            assert!(validate(&request, &stale).is_err());
            request["target"] = state["target"].clone();
        }
        assert!(validate(&json!({}), &json!({})).is_err());
    }
}
