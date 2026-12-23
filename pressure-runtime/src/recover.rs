// SPDX-License-Identifier: GPL-3.0-or-later
//! A replacement MCP client when the host lost its stdio handle. No provider or new thread.
use super::*;
use rpc::Peer;

fn connect(source: bool) -> R<Peer> {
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
    client.init_as("Pressure Studio recovery")?;
    Ok(client)
}

fn snapshot(peer: &mut Peer) -> R<V> {
    let tabs = peer.call("command_run", json!({"id":"project.list","params":{}}))?;
    let Some(id) = tabs["active"].as_u64() else { return Ok(json!({"tabs":tabs})) };
    let info = peer.call("command_run", json!({"id":"project.info","params":{},"project":id}))?;
    Ok(json!({"tabs":tabs,"target":{"project":id,"identity":info["project_id"],"source":info["source"]},"info":info}))
}

fn validate(request: &V, state: &V) -> R<()> {
    let target = &state["target"];
    if !target["project"].is_u64()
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

pub fn run() -> R<()> {
    let result = match env::args().nth(2).as_deref() {
        Some("takes") => connect(true)?.call("studio_takes", json!({}))?,
        None | Some("status") => snapshot(&mut connect(false)?)?,
        Some("command") => {
            let request: V = serde_json::from_reader(io::stdin().take(1_000_000))?;
            let mut peer = connect(false)?;
            let state = snapshot(&mut peer)?;
            validate(&request, &state)?;
            // Only a fresh, explicitly targeted command. Never retry an uncertain edit.
            peer.call(
                "command_run",
                json!({"project":state["target"]["project"],"id":request["id"],"params":request["params"]}),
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
        let state = json!({"target":{"project":7,"identity":54,"source":"mix.suhina"}});
        let mut request = json!({"target":state["target"],"id":"project.tracks","params":{}});
        assert!(validate(&request, &state).is_ok());
        for key in ["project", "identity", "source"] {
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
