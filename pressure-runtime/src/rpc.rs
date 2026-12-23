// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use std::{
    io::{BufRead, BufReader},
    process::{Child, ChildStdin},
    sync::mpsc,
};
pub struct Peer {
    child: Child,
    input: ChildStdin,
    rx: mpsc::Receiver<String>,
    seq: u64,
}
impl Drop for Peer {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
impl Peer {
    pub fn new(mut c: Command) -> R<Self> {
        let mut child = c.spawn()?;
        let input = child.stdin.take().ok_or("No input")?;
        let reader = child.stdout.take().ok_or("No pipe")?;
        let (tx, rx) = mpsc::sync_channel(16);
        std::thread::spawn(move || {
            for line in BufReader::new(reader.take(128_000_000)).lines().map_while(Result::ok) {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        Ok(Self { child, input, rx, seq: 0 })
    }
    pub fn notify(&mut self, method: &str, p: V) -> R<()> {
        writeln!(self.input, "{}", json!({"jsonrpc":"2.0","method":method,"params":p}))?;
        self.input.flush()?;
        Ok(())
    }
    pub fn request(&mut self, method: &str, p: V) -> R<V> {
        self.seq += 1;
        writeln!(self.input, "{}", json!({"jsonrpc":"2.0","method":method,"params":p,"id":self.seq}))?;
        self.input.flush()?;
        let start = std::time::Instant::now();
        loop {
            let line = self.rx.recv_timeout(Duration::from_secs(80).saturating_sub(start.elapsed()))?;
            let reply: V = serde_json::from_str(&line)?;
            if reply.get("id").is_none() {
                continue;
            }
            if reply["id"] != self.seq || reply.get("method").is_some() || reply.get("error").is_some() {
                return Err("Unexpected RPC response".into());
            }
            return Ok(reply["result"].clone());
        }
    }
    pub fn init(&mut self) -> R<()> {
        self.init_as("Pressure Studio")
    }
    pub fn init_as(&mut self, name: &str) -> R<()> {
        self.request(
            "initialize",
            json!({"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":name,"version":"1.0"}}),
        )?;
        self.notify("notifications/initialized", json!({}))
    }
    pub fn call(&mut self, name: &str, args: V) -> R<V> {
        let reply = self.request("tools/call", json!({"name":name,"arguments":args}))?;
        if reply["isError"] == true {
            return Err("Command refused".into());
        }
        Ok(serde_json::from_str(reply["content"][0]["text"].as_str().ok_or("Missing result")?)?)
    }
}
fn source_tools() -> V {
    let mut items = vec![];
    for (name, desc, keys) in [
        ("studio_takes", "List local Pressure Studio takes and audio paths.", ""),
        ("studio_lyria_draft", "Stage text in Generation for review. No external call or payment.", "prompt"),
        ("suno_status", "Check plan and usage.", ""),
        ("suno_library", "List songs or search by query.", "query"),
        ("suno_import", "Prepare an unlocked clip without confirming credits.", "audio_id"),
        ("suno_analysis", "Get song analysis.", "audio_id"),
        ("suno_stems", "List an existing split. No new separation.", "audio_id group_id"),
        ("suno_costs", "Read current costs.", ""),
    ] {
        let mut props = json!({});
        let mut required = vec![];
        for key in keys.split_whitespace() {
            props[key] = json!({"type":"string"});
            if key != "query" {
                required.push(key)
            }
        }
        items.push(json!({"name":name,"description":desc,"inputSchema":{"type":"object","properties":props,"required":required,"additionalProperties":false}}));
    }
    V::Array(items)
}
pub fn serve(scope: Option<PathBuf>) -> R<()> {
    let mut agent = scope.map(agents::Session::open).transpose()?;
    let tools = agent.as_ref().map_or_else(source_tools, |s| s.tools());
    let mut out = io::stdout().lock();
    for line in io::stdin().lock().lines() {
        let req: V = serde_json::from_str(&line?)?;
        let Some(id) = req.get("id") else { continue };
        let p = &req["params"];
        let result = match req["method"].as_str() {
            Some("initialize") => {
                json!({"protocolVersion":"2025-06-18","serverInfo":{"name":"Pressure Studio","version":"1.0"},"capabilities":{"tools":{}}})
            }
            Some("ping") => json!({}),
            Some("tools/list") => json!({"tools":tools}),
            Some("tools/call") => {
                let name = p["name"].as_str().unwrap_or_default();
                let mut a = p["arguments"].clone();
                if a.is_null() {
                    a = json!({})
                }
                let res =
                    if !a.is_object() || !tools.as_array().is_some_and(|t| t.iter().any(|tool| tool["name"] == name)) {
                        Err("Tool unavailable".into())
                    } else if let Some(s) = agent.as_mut() {
                        s.call(name, &a)
                    } else {
                        a["op"] = json!(name);
                        library::dispatch(&a)
                    };
                match res {
                    Ok(v) => json!({"content":[{"type":"text","text":v.to_string()}]}),
                    Err(_) => {
                        json!({"isError":true,"content":[{"type":"text","text":"Request failed or not permitted. Check project, approval and parameters. Do not retry writes automatically."}]})
                    }
                }
            }
            _ => {
                writeln!(
                    out,
                    "{}",
                    json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Unknown method"}})
                )?;
                out.flush()?;
                continue;
            }
        };
        writeln!(out, "{}", json!({"jsonrpc":"2.0","id":id,"result":result}))?;
        out.flush()?;
    }
    Ok(())
}
