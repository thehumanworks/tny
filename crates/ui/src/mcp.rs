//! Newline-delimited MCP stdio. Terminal I/O belongs exclusively to the viewer.
use super::{LIMIT, receive, send};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    io::{self, Write},
    path::{Path, PathBuf},
};
use tny_ui::{
    input::Stdin,
    tool::{self, Document},
};
use tokio::net::UnixStream;

const PROTOCOLS: &[&str] = &["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

fn write(value: Value) -> Result<()> {
    let mut out = io::stdout().lock();
    writeln!(out, "{value}")?;
    out.flush()?;
    Ok(())
}

fn reply(id: &Value, result: Value) -> Result<()> {
    write(json!({"jsonrpc":"2.0","id":id,"result":result}))
}

fn error(id: &Value, code: i32, message: &str) -> Result<()> {
    write(json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}}))
}

fn tool_error(id: &Value, message: &str) -> Result<()> {
    reply(
        id,
        json!({"isError":true,"content":[{"type":"text","text":tny_ui::single(message)}]}),
    )
}

fn preview(args: Value) -> Result<Value> {
    let doc = Document::parse(args)?;
    let text = doc.plain(72);
    let mut content = vec![json!({"type":"text","text":text})];
    if let Some((_, image)) = doc.image {
        content.push(json!({"type":"image","data":image.base64(),"mimeType":"image/png"}));
    }
    Ok(json!({"content":content,"structuredContent":{"status":"preview","text":text}}))
}

async fn paired(args: Value, path: &Path) -> Result<Value> {
    // The viewer validates the document before drawing. Decode each image only once.
    let mut viewer = UnixStream::connect(path)
        .await
        .context("start the matching tny-ui listen viewer")?;
    send(&mut viewer, &args).await?;
    let result = receive(&mut viewer).await.context("viewer disconnected")?;
    if let Some(message) = result["error"].as_str() {
        anyhow::bail!("{message}");
    }
    ensure!(
        matches!(
            result["status"].as_str(),
            Some("submitted" | "cancelled" | "displayed")
        ),
        "invalid viewer response"
    );
    Ok(json!({"content":[{"type":"text","text":result.to_string()}],"structuredContent":result}))
}

fn finish(id: &Value, result: Result<Value>) -> Result<()> {
    match result {
        Ok(result) => reply(id, result),
        Err(e) => tool_error(id, &format!("{e:#}")),
    }
}

pub async fn serve(path: Option<PathBuf>) -> Result<()> {
    let mut input = Stdin::open::<8192>()?;
    let mut line = Vec::new();
    let mut initialized = false;
    let mut active = None;
    let mut calls = tokio::task::JoinSet::new();
    loop {
        // A user may be reviewing a form for minutes. Continue serving ping and
        // cancellation. Dropping the call closes its one-use viewer connection.
        let chunk = tokio::select! {
            Some(done) = calls.join_next(), if !calls.is_empty() => {
                if let Some(id) = active.take() {
                    finish(&id, done?)?;
                }
                continue;
            }
            bytes = input.chunks.recv() => match bytes {
                Some(bytes) => bytes,
                None => return Ok(()),
            }
        };
        for part in chunk.split_inclusive(|b| *b == b'\n') {
            if line.len() <= LIMIT {
                line.extend_from_slice(part);
            }
            if !part.ends_with(b"\n") {
                continue;
            }
            if line.len() > LIMIT {
                line.clear();
                error(&Value::Null, -32600, "request exceeds 4 MiB")?;
                continue;
            }
            let request = serde_json::from_slice::<Value>(&line);
            line.clear();
            let Ok(mut req) = request else {
                error(&Value::Null, -32700, "parse error")?;
                continue;
            };
            let id = &req["id"];
            let params = &req["params"];
            let method = req["method"].as_str().unwrap_or("");
            if req["jsonrpc"] != "2.0" || method.is_empty() {
                error(&Value::Null, -32600, "invalid request")?;
                continue;
            }
            if req.get("id").is_none() {
                if method == "notifications/cancelled"
                    && active.as_ref() == Some(&params["requestId"])
                {
                    active = None;
                    calls.shutdown().await;
                }
                continue;
            }
            if !(id.is_string() || id.is_i64() || id.is_u64()) {
                error(&Value::Null, -32600, "expected string or integer id")?;
                continue;
            }
            match method {
                "initialize" if !initialized => {
                    let version = params["protocolVersion"]
                        .as_str()
                        .filter(|v| PROTOCOLS.contains(v))
                        .unwrap_or(PROTOCOLS[0]);
                    initialized = true;
                    reply(
                        id,
                        json!({"protocolVersion":version,"capabilities":{"tools":{}},
                      "serverInfo":{"name":"tny-ui","version":env!("CARGO_PKG_VERSION")}}),
                    )?;
                }
                "ping" => reply(id, json!({}))?,
                _ if !initialized => error(id, -32002, "initialize first")?,
                "tools/list" => reply(id, json!({"tools":[tool::definition(path.is_some())]}))?,
                "tools/call" if params["name"] != tool::NAME => error(id, -32602, "unknown tool")?,
                "tools/call" if active.is_some() => {
                    tool_error(id, "finish or cancel the current card first")?
                }
                "tools/call" => {
                    let id = id.clone();
                    let args = req["params"]["arguments"].take();
                    if let Some(path) = path.clone() {
                        active = Some(id);
                        calls.spawn(async move { paired(args, &path).await });
                    } else {
                        finish(&id, preview(args))?;
                    }
                }
                _ => error(id, -32601, "method not found")?,
            }
        }
    }
}
