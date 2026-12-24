//! Newline-delimited MCP stdio. Terminal I/O belongs exclusively to the viewer.
use super::{
    LIMIT, cli,
    elicitation::{self, Question},
    transport::{receive, send, socket},
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    io::{self, Write},
    path::Path,
    time::Duration,
};
use tny_ui::{
    document,
    input::Stdin,
    tool::{self, Document},
    ui::Session,
};
use tokio::{net::UnixStream, time::Instant};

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
    Ok(
        json!({"content":content,"structuredContent":{"status":"preview","text":text,
        "reason":"cards","next":"Use a simple source form or a paired viewer."}}),
    )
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

struct Prompt {
    id: Value,
    question: Question,
    expires: Instant,
}

impl Prompt {
    fn stop(self) -> Result<()> {
        write(json!({"jsonrpc":"2.0","method":"notifications/cancelled",
                     "params":{"requestId":self.id}}))
    }
}

fn source(args: &Value, occurrence: &str) -> Result<Question> {
    ensure!(
        args.as_object().is_some_and(|o| o.len() == 1),
        "send only source"
    );
    let doc = document::parse(
        args["source"]
            .as_str()
            .context("expected a .tny.md string")?,
    )?;
    Ok(Question::new(Session::new(doc, occurrence, 1)))
}

pub async fn serve(args: &[String]) -> Result<()> {
    let (path, timeout) = match args {
        [] => (None, None),
        [name] => (Some(socket(name)?), None),
        [flag, mode] if flag == "--prompt" && mode == "auto" => (None, Some(120)),
        [flag, mode, limit, seconds]
            if flag == "--prompt" && mode == "auto" && limit == "--timeout" =>
        {
            let seconds = seconds.parse::<u64>()?;
            ensure!(
                (1..=1800).contains(&seconds),
                "choose a timeout from 1 to 1800 seconds"
            );
            (None, Some(seconds))
        }
        _ => bail!("expected mcp [NAME] or mcp --prompt auto [--timeout SECONDS]"),
    };
    let mut input = Stdin::open::<8192>()?;
    let mut line = Vec::new();
    let mut initialized = false;
    let mut active: Option<Value> = None;
    let mut can_prompt = false;
    let mut modern = false;
    let mut serial = 0u64;
    let mut pending: Option<Prompt> = None;
    let mut calls = tokio::task::JoinSet::new();
    loop {
        // A user may be reviewing a form for minutes. Continue serving ping and
        // cancellation. Dropping the call closes its one-use viewer connection.
        let chunk = tokio::select! {
            biased;
            _ = async {tokio::time::sleep_until(pending.as_ref().unwrap().expires).await}, if pending.is_some() => {
                if let Some(request) = pending.take() {
                    request.stop()?;
                }
                if let Some(id) = active.take() {
                    reply(&id,elicitation::receipt(json!({"status":"timeout"})))?;
                }
                continue;
            }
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
            if req["jsonrpc"] == "2.0"
                && req.get("method").is_none()
                && (req.get("result").is_some() || req.get("error").is_some())
            {
                // Response IDs live in the server's own namespace. Ignore a
                // late reply without closing a newer review or replying to a reply.
                if pending.as_ref().is_some_and(|q| q.id == *id)
                    && let Some(q) = pending.take()
                    && let Some(call) = active.take()
                {
                    finish(&call, q.question.finish(&req))?;
                }
                continue;
            }
            if req["jsonrpc"] != "2.0" || method.is_empty() {
                error(&Value::Null, -32600, "invalid request")?;
                continue;
            }
            if req.get("id").is_none() {
                if method == "notifications/cancelled"
                    && active.as_ref() == Some(&params["requestId"])
                {
                    active = None;
                    if let Some(q) = pending.take() {
                        q.stop()?;
                    }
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
                    modern = version == "2025-11-25";
                    can_prompt = timeout.is_some()
                        && elicitation::negotiated(version, &params["capabilities"]);
                    reply(
                        id,
                        json!({"protocolVersion":version,"capabilities":{"tools":{}},
                      "serverInfo":{"name":"tny-ui","version":env!("CARGO_PKG_VERSION")}}),
                    )?;
                }
                "ping" => reply(id, json!({}))?,
                _ if !initialized => error(id, -32002, "initialize first")?,
                "tools/list" => reply(
                    id,
                    json!({"tools":[cli::definition(path.is_some(),can_prompt)]}),
                )?,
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
                    } else if args.get("source").is_some() {
                        serial += 1;
                        let occurrence = format!("tny-review-{serial}");
                        let mut question = match source(&args, &occurrence) {
                            Ok(q) => q,
                            Err(e) => {
                                tool_error(&id, &format!("{e:#}"))?;
                                continue;
                            }
                        };
                        let Some(seconds) = timeout.filter(|_| can_prompt) else {
                            reply(&id, question.preview("prompt_unavailable"))?;
                            continue;
                        };
                        let params = match question.params(modern) {
                            Ok(params) => params,
                            Err(reason) => {
                                reply(&id, question.preview(reason))?;
                                continue;
                            }
                        };
                        write(json!({"jsonrpc":"2.0","id":occurrence,
                                     "method":"elicitation/create","params":params}))?;
                        active = Some(id);
                        pending = Some(Prompt {
                            id: occurrence.into(),
                            question,
                            expires: Instant::now() + Duration::from_secs(seconds),
                        });
                    } else {
                        finish(&id, preview(args))?;
                    }
                }
                _ => error(id, -32601, "method not found")?,
            }
        }
    }
}
