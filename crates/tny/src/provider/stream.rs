use super::Reply;
use crate::config::Wire;
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value as V, json};
use std::collections::BTreeMap;

#[derive(Default)]
struct Function {
    id: String,
    name: String,
    args: String,
}

#[derive(Default)]
struct Stream {
    reply: Reply,
    functions: BTreeMap<u64, Function>,
    items: BTreeMap<u64, V>,
    reasoning: String,
    summaries: BTreeMap<(u64, u64), String>,
    details: Vec<V>,
    finished: Option<&'static str>,
}

fn parts(s: &V) -> &[V] {
    s.as_array().map(Vec::as_slice).unwrap_or(&[])
}
fn string(s: &V) -> &str {
    s.as_str().unwrap_or("")
}

// OpenRouter can repeat the last finish_reason in a usage-only chunk.
fn usage_trailer(event: &V, reason: &str) -> bool {
    let choice = &event["choices"][0];
    event["usage"].is_object()
        && parts(&event["choices"]).len() == 1
        && choice["message"].is_null()
        && (choice["finish_reason"].is_null() || choice["finish_reason"] == reason)
        && choice["delta"].as_object().is_some_and(|fields| {
            fields.iter().all(|(key, value)| {
                value.is_null()
                    || (key == "role" && value == "assistant")
                    || (key == "content" && value == "")
            })
        })
}

impl Stream {
    fn text(&mut self, s: &str, delta: &mut dyn FnMut(&str)) {
        if !s.is_empty() {
            self.reply.text.push_str(s);
            delta(s);
        }
    }
    fn consume(&mut self, wire: Wire, v: &V, delta: &mut dyn FnMut(&str)) -> Result<()> {
        ensure!(
            v["error"].is_null() && v["type"] != "error",
            "provider returned a stream error"
        );
        if wire == Wire::Chat {
            if !v["usage"].is_null() {
                self.reply.usage = v["usage"].clone();
            }
            let choice = &v["choices"][0];
            if choice.is_null() {
                return Ok(());
            }
            if let Some(reason) = self.finished {
                ensure!(
                    usage_trailer(v, reason),
                    "unexpected chat data after finish"
                );
                return Ok(());
            }
            let msg = if choice["delta"].is_null() {
                &choice["message"]
            } else {
                &choice["delta"]
            };
            self.text(string(&msg["content"]), delta);
            self.text(string(&msg["refusal"]), delta);
            self.reasoning.push_str(string(&msg["reasoning_content"]));
            self.reply.summary.push_str(
                msg["reasoning_content"]
                    .as_str()
                    .unwrap_or_else(|| string(&msg["reasoning"])),
            );
            self.details
                .extend_from_slice(parts(&msg["reasoning_details"]));
            for (i, c) in parts(&msg["tool_calls"]).iter().enumerate() {
                let f = self
                    .functions
                    .entry(c["index"].as_u64().unwrap_or(i as u64))
                    .or_default();
                f.id.push_str(string(&c["id"]));
                f.name.push_str(string(&c["function"]["name"]));
                f.args.push_str(string(&c["function"]["arguments"]));
            }
            if let Some(reason) = choice["finish_reason"].as_str() {
                self.finished = Some(match reason {
                    "stop" => "stop",
                    "tool_calls" => "tool_calls",
                    _ => bail!("incomplete chat response ({reason})"),
                });
            }
            return Ok(());
        }
        ensure!(
            self.finished.is_none(),
            "unexpected data after response.completed"
        );
        let idx = v["output_index"].as_u64().unwrap_or(0);
        match string(&v["type"]) {
            "response.reasoning_summary_text.delta" | "response.reasoning_summary_text.done" => {
                let part = v["summary_index"].as_u64().unwrap_or_default();
                let text = self.summaries.entry((idx, part)).or_default();
                if let Some(final_text) = v["text"].as_str() {
                    *text = final_text.into();
                } else {
                    text.push_str(string(&v["delta"]));
                }
            }
            "response.output_text.delta" | "response.refusal.delta" => {
                self.text(string(&v["delta"]), delta)
            }
            "response.output_item.added" | "response.output_item.done" => {
                self.items.insert(idx, v["item"].clone());
            }
            "response.function_call_arguments.delta" => {
                let f = self.items.entry(idx).or_default();
                let mut args = string(&f["arguments"]).to_owned();
                args.push_str(string(&v["delta"]));
                f["arguments"] = json!(args);
            }
            "response.function_call_arguments.done" => {
                self.items.entry(idx).or_default()["arguments"] = v["arguments"].clone()
            }
            "response.failed" | "response.incomplete" | "response.cancelled" => {
                bail!("incomplete response ({})", string(&v["type"]))
            }
            "response.completed" | "" | "response" => {
                let r = if v["response"].is_object() {
                    &v["response"]
                } else {
                    v
                };
                ensure!(
                    r["status"] == "completed" || (r["status"].is_null() && r["output"].is_array()),
                    "incomplete response"
                );
                self.reply.usage = r["usage"].clone();
                if let Some(items) = r["output"].as_array() {
                    self.items = items
                        .iter()
                        .cloned()
                        .enumerate()
                        .map(|(i, x)| (i as u64, x))
                        .collect();
                }
                self.finished = Some("completed");
            }
            _ => {}
        }
        Ok(())
    }
    fn finish(mut self, wire: Wire, delta: &mut dyn FnMut(&str)) -> Result<Reply> {
        ensure!(
            self.finished.is_some(),
            "provider stream ended before completion"
        );
        if wire == Wire::Chat {
            for (_, f) in self.functions {
                self.reply.function(&f.id, &f.name, &f.args)?;
            }
            if !self.details.is_empty() {
                if self.reply.summary.is_empty() {
                    for detail in &self.details {
                        match string(&detail["type"]) {
                            "reasoning.summary" => {
                                self.reply.summary.push_str(string(&detail["summary"]))
                            }
                            "reasoning.text" => {
                                self.reply.summary.push_str(string(&detail["text"]))
                            }
                            _ => {}
                        }
                    }
                }
                self.reply.replay = Some(json!({"details":self.details}));
            } else if !self.reasoning.is_empty() {
                self.reply.replay = Some(json!({"chat":self.reasoning}));
            }
        } else {
            let mut reasoning = vec![];
            let mut arguments = serde_json::Map::new();
            let mut text = String::new();
            for (idx, item) in self.items {
                match string(&item["type"]) {
                    "function_call" => {
                        let id = string(&item["call_id"]);
                        let name = string(&item["name"]);
                        self.reply.function(id, name, string(&item["arguments"]))?;
                        // Even whitespace in the JSON string is part of the
                        // model's history. Replay only validated terminal calls.
                        if name == "terminal" {
                            arguments.insert(id.to_owned(), item["arguments"].clone());
                        }
                    }
                    "reasoning" => {
                        for (part, summary) in parts(&item["summary"]).iter().enumerate() {
                            if summary["type"] == "summary_text"
                                && let Some(text) = summary["text"].as_str()
                            {
                                self.summaries.insert((idx, part as u64), text.into());
                            }
                        }
                        if !item["encrypted_content"].is_string() {
                            continue;
                        }
                        let mut block = json!({"type":"reasoning","encrypted_content":item["encrypted_content"],"summary":item["summary"]});
                        if block["summary"].is_null() {
                            block["summary"] = json!([]);
                        }
                        reasoning.push(block);
                    }
                    "message" => {
                        for part in parts(&item["content"]) {
                            text.push_str(string(&part["text"]));
                            text.push_str(string(&part["refusal"]));
                        }
                    }
                    _ => {}
                }
            }
            self.reply.summary = self
                .summaries
                .into_values()
                .collect::<Vec<_>>()
                .join("\n\n");
            if !reasoning.is_empty() || !arguments.is_empty() {
                self.reply.replay = Some(json!({"responses":reasoning, "arguments":arguments}));
            }
            if !text.is_empty() {
                if let Some(suffix) = text.strip_prefix(&self.reply.text)
                    && !suffix.is_empty()
                {
                    delta(suffix);
                }
                self.reply.text = text;
            }
        }
        Ok(self.reply)
    }
}

#[test]
fn summaries_use_final_text_once_and_keep_encrypted_replay_separate() {
    let mut stream = Stream::default();
    for event in [
        json!({"type":"response.reasoning_summary_text.delta", "delta":"Part "}),
        json!({"type":"response.reasoning_summary_text.delta", "delta":"one"}),
        json!({"type":"response.reasoning_summary_text.done", "text":"Part one"}),
        json!({"type":"response.reasoning_summary_text.delta", "summary_index":1, "delta":"Part two"}),
        json!({"type":"response.completed","response":{"status":"completed","output":[
            {"type":"reasoning","encrypted_content":"private","summary":[{"type":"summary_text","text":"Final one"}]}
        ]}}),
    ] {
        stream
            .consume(Wire::Responses, &event, &mut |_| panic!())
            .unwrap();
    }
    let reply = stream.finish(Wire::Responses, &mut |_| panic!()).unwrap();
    assert_eq!(reply.summary, "Final one\n\nPart two");
    assert_eq!(
        reply.replay.unwrap()["responses"][0]["encrypted_content"],
        "private"
    );
}

pub async fn read(
    mut response: reqwest::Response,
    wire: Wire,
    delta: &mut (dyn FnMut(&str) + Send),
) -> Result<Reply> {
    let mut state = Stream::default();
    let mut buffer = Vec::new();
    let mut offset = 0usize;
    let mut data = String::new();
    let mut is_json = None;
    let mut size = 0;
    while let Some(chunk) = response.chunk().await? {
        size += chunk.len();
        ensure!(size <= 64 << 20, "oversize provider response");
        buffer.extend_from_slice(&chunk);
        if is_json.is_none() {
            is_json = buffer
                .iter()
                .find(|b| !b.is_ascii_whitespace())
                .map(|b| *b == b'{');
        }
        if is_json == Some(true) {
            continue;
        }
        let mut start = 0;
        while let Some(end) = buffer[offset..]
            .iter()
            .position(|&b| b == b'\n')
            .map(|n| offset + n)
        {
            let line = std::str::from_utf8(&buffer[start..end])?.trim_end_matches('\r');
            if let Some(value) = line.strip_prefix("data:") {
                data.push_str(value.trim_start());
                data.push('\n');
            } else if line.is_empty() && !data.is_empty() {
                if data.trim() != "[DONE]" {
                    state.consume(
                        wire,
                        &serde_json::from_str(&data).context("invalid stream event")?,
                        delta,
                    )?;
                }
                data.clear();
            }
            start = end + 1;
            offset = start;
        }
        if start > 0 {
            buffer.drain(..start);
        }
        offset = buffer.len();
    }
    if is_json == Some(true) {
        state.consume(wire, &serde_json::from_slice(&buffer)?, delta)?;
    } else {
        if let Some(value) = std::str::from_utf8(&buffer)?.strip_prefix("data:") {
            data.push_str(value.trim());
        }
        if !data.is_empty() && data.trim() != "[DONE]" {
            state.consume(wire, &serde_json::from_str(&data)?, delta)?;
        }
    }
    state.finish(wire, delta)
}
