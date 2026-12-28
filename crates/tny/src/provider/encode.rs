use super::Request;
use crate::config::Wire;
use anyhow::{Result, bail, ensure};
use serde_json::{Value as V, json};
use tny_kernel::journal::{Media, Message};

pub fn part(wire: Wire, media: &Media, video: Option<&String>) -> Result<V> {
    let Media { name, mime, data } = media;
    let url = || format!("data:{mime};base64,{data}");
    Ok(match (wire, mime.split('/').next().unwrap_or("")) {
        (Wire::Responses, "image") => json!({"type":"input_image","image_url":url()}),
        (Wire::Chat, "image") => json!({"type":"image_url","image_url":{"url":url()}}),
        (Wire::Messages, "image") => {
            json!({"type":"image","source":{"type":"base64","media_type":mime,"data":data}})
        }
        (Wire::Responses, "audio") if mime == "audio/pcm" => {
            json!({"type":"input_audio","audio_url":url(),"format":{"type":"audio/pcm","sample_rate":24000}})
        }
        (Wire::Responses, "audio") => json!({"type":"input_audio","audio_url":url()}),
        (Wire::Chat, "audio") if matches!(mime.as_str(), "audio/wav" | "audio/mpeg") => {
            json!({"type":"input_audio","input_audio":{"format":if mime=="audio/wav" {"wav"}else{"mp3"},"data":data}})
        }
        (Wire::Responses, "video") if video.is_some() => {
            json!({"type":"input_video_reference","execution":"server","file_id":video})
        }
        (Wire::Responses, "video") => {
            json!({"type":"input_text","text":format!("[Previously attached video: {name}. Ask to attach again to inspect.]")})
        }
        (Wire::Chat, _) => bail!("unsupported {mime} attachment on Chat, use images, WAV or MP3"),
        _ => bail!("unsupported {mime} attachment on {wire:?}, use images"),
    })
}

fn append(messages: &mut Vec<V>, role: &str, parts: Vec<V>) {
    if let Some(last) = messages.last_mut()
        && last["role"] == role
        && let Some(v) = last["content"].as_array_mut()
    {
        v.extend(parts);
    } else {
        messages.push(json!({"role":role,"content":parts}));
    }
}

pub fn body(request: &Request<'_>) -> Result<V> {
    let cfg = request.cfg;
    let history = request.history;
    let uploads = request.uploads;
    let system = request.system;
    let hint = request.hint;
    let wire = cfg.wire;
    ensure!(!cfg.model.trim().is_empty(), "select a model");
    let mut messages = vec![];
    if wire == Wire::Chat {
        messages.push(json!({"role":"system","content":system}));
    } else if let Some(prefix) = request.prefix {
        messages.push(json!({"role":"developer","content":prefix}));
    }
    let current = history
        .iter()
        .rposition(|m| matches!(m, Message::User { .. }));
    for (idx, m) in history.iter().enumerate() {
        match m {
            Message::User { text, media } => {
                if media.is_empty() && wire != Wire::Messages {
                    messages.push(json!({"role":"user","content":text}));
                    continue;
                }
                let mut parts = vec![];
                for (i, item) in media.iter().enumerate() {
                    let video = if Some(idx) == current {
                        uploads.ids.get(&i)
                    } else {
                        None
                    };
                    parts.push(part(wire, item, video)?);
                }
                if !text.is_empty() {
                    parts.push(json!({"type":if wire==Wire::Responses{"input_text"}else{"text"},"text":text}));
                }
                if wire == Wire::Messages {
                    append(&mut messages, "user", parts);
                } else {
                    messages.push(json!({"role":"user","content":parts}));
                }
            }
            Message::Assistant {
                text,
                calls,
                replay,
            } => {
                let replay = replay
                    .as_ref()
                    .filter(|r| r["model"] == cfg.model && r["base"] == cfg.base);
                let args = |command: &str| json!({"command":command});
                match wire {
                    Wire::Responses => {
                        if let Some(items) = replay.and_then(|r| r["responses"].as_array()) {
                            messages.extend_from_slice(items);
                        }
                        if !text.is_empty() {
                            messages.push(json!({"role":"assistant","content":text}));
                        }
                        for c in calls {
                            let arguments = replay
                                .and_then(|r| r["arguments"][&c.id].as_str())
                                .map_or_else(|| args(&c.command).to_string(), str::to_owned);
                            messages.push(json!({"type":"function_call","call_id":c.id,"name":"terminal","arguments":arguments}));
                        }
                    }
                    Wire::Chat => {
                        let mut msg = json!({"role":"assistant","content":text});
                        if let Some(reasoning) = replay.and_then(|r| r["chat"].as_str()) {
                            msg["reasoning_content"] = json!(reasoning);
                        }
                        if let Some(details) = replay.and_then(|r| r["details"].as_array()) {
                            msg["reasoning_details"] = json!(details);
                        }
                        if !calls.is_empty() {
                            msg["tool_calls"]=V::Array(calls.iter().map(|c|json!({"id":c.id,"type":"function","function":{"name":"terminal","arguments":args(&c.command).to_string()}})).collect());
                        }
                        messages.push(msg);
                    }
                    Wire::Messages => {
                        let mut parts = replay
                            .and_then(|r| r["messages"].as_array())
                            .cloned()
                            .unwrap_or_default();
                        if !text.is_empty() {
                            parts.push(json!({"type":"text","text":text}));
                        }
                        for c in calls {
                            parts.push(json!({"type":"tool_use","id":c.id,"name":"terminal","input":args(&c.command)}));
                        }
                        append(&mut messages, "assistant", parts);
                    }
                }
            }
            Message::Tool { id, text, ok } => match wire {
                Wire::Responses => {
                    messages.push(json!({"type":"function_call_output","call_id":id,"output":text}))
                }
                Wire::Chat => {
                    messages.push(json!({"role":"tool","tool_call_id":id,"content":text}))
                }
                Wire::Messages => append(
                    &mut messages,
                    "user",
                    vec![
                        json!({"type":"tool_result","tool_use_id":id,"is_error":!ok,"content":text}),
                    ],
                ),
            },
        }
    }
    if wire != Wire::Messages && !hint.is_empty() {
        messages
            .push(json!({"role":if wire==Wire::Chat{"system"}else{"developer"},"content":hint}));
    }
    let schema = json!({"type":"object","properties":{"command":{"type":"string"}},"required":["command"],"additionalProperties":false});
    let mut terminal = json!({"name":"terminal","description":"Execute a shell command in the active workspace or call a Tiny control command."});
    if wire == Wire::Messages {
        terminal["input_schema"] = schema;
    } else {
        terminal["parameters"] = schema;
    }
    let mut b = match wire {
        Wire::Responses => {
            let request_prefix = request.prefix;
            terminal["type"] = json!("function");
            let mut request = json!({"model":cfg.model,"instructions":system,"input":messages,"store":false,"stream":true});
            if uploads.hosted() {
                // Hosted video reads and client-side functions are mutually exclusive.
                request["instructions"] = json!(
                    "Inspect the attached media with video_read. If the request also needs any local work, terminal, or further research, set handoff true and write a precise factual observation for the working agent with timestamps, labels and any audio details it needs. Never claim to have taken action. Otherwise set handoff false and give the user the final answer."
                );
                request["tools"] = json!([{"type":"video_read","execution":"server"}]);
                request["text"] = json!({"format":{"type":"json_schema","name":"video","strict":true,"schema":{"type":"object","properties":{"handoff":{"type":"boolean"},"text":{"type":"string"}},"required":["handoff","text"],"additionalProperties":false}}});
            } else {
                // Route matching policy prefixes together without exposing a
                // raw workspace path in routing metadata. Only the official
                // Responses layout supplies a prefix; leave gateways untouched.
                if let Some(prefix) = request_prefix {
                    use aws_lc_rs::digest::{SHA256, digest};
                    let hash = digest(&SHA256, prefix.as_bytes());
                    let key: String = hash.as_ref()[..16]
                        .iter()
                        .map(|b| format!("{b:02x}"))
                        .collect();
                    request["prompt_cache_key"] = json!(format!("tny-{key}"));
                }
                request["tools"] = json!([terminal]);
            }
            request
        }
        Wire::Chat => {
            json!({"model":cfg.model,"messages":messages,"tools":[{"type":"function","function":terminal}],"stream":true,"stream_options":{"include_usage":true}})
        }
        Wire::Messages => {
            // Anthropic caches through the marked block. Keep the changing
            // budget estimate after it, not in system or in replayed history.
            let mut system = system.to_owned();
            if cfg.provider == "anthropic"
                && let Some(last) = messages.last_mut().filter(|m| m["role"] == "user")
                && let Some(parts) = last["content"].as_array_mut()
                && let Some(block) = parts.last_mut()
            {
                block["cache_control"] = json!({"type":"ephemeral"});
                parts.push(json!({"type":"text","text":hint}));
            } else {
                system.push('\n');
                system.push_str(hint);
            }
            json!({"model":cfg.model,"system":system,"messages":messages,"tools":[terminal],"max_tokens":16384})
        }
    };
    if !request.offer_terminal && !uploads.hosted() {
        b["tools"] = json!([]);
    }
    if let Some(e) = &cfg.effort {
        match wire {
            Wire::Responses => b["reasoning"] = json!({"effort":e}),
            Wire::Chat => b["reasoning_effort"] = json!(e),
            Wire::Messages => b["output_config"] = json!({"effort":e}),
        }
    }
    if wire == Wire::Responses && cfg.provider == "openai" && cfg.model.starts_with("gpt-") {
        b["include"] = json!(["reasoning.encrypted_content"]);
        if request.summaries && (cfg.model.starts_with("gpt-5") || cfg.model.starts_with("gpt-6")) {
            b["reasoning"]["summary"] = json!("auto");
        }
    }
    Ok(b)
}
