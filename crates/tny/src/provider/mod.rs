pub mod encode;
mod stream;

use crate::{
    config::{Config, Credentials, Http, Wire},
    metrics::Meter,
};
use anthropic::{Client, types::messages::MessageCreateParams};
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD as B64};
use reqwest::{
    RequestBuilder,
    multipart::{Form, Part},
};
use serde_json::{Value as V, json};
use std::{
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};
use tny_kernel::journal::{Call, Media, Message};

#[derive(Default)]
pub struct Reply {
    pub handoff: bool,
    pub text: String,
    // Displayable provider text stays separate from opaque replay data.
    pub summary: String,
    pub calls: Vec<Call>,
    pub replay: Option<V>,
    pub usage: V,
}

impl Reply {
    fn function(&mut self, id: &str, name: &str, arguments: &str) -> Result<()> {
        if name != "terminal" {
            return self.function(id, "terminal", r#"{"command":"tny unsupported-tool"}"#);
        }
        let input: V = serde_json::from_str(arguments).context("invalid terminal arguments")?;
        let command = input["command"].as_str().context("missing command")?;
        ensure!(
            self.calls.len() < 32
                && !id.is_empty()
                && id.len() <= 512
                && !self.calls.iter().any(|c| c.id == id),
            "invalid or duplicate tool call"
        );
        ensure!(
            command.len() <= 65536 && !command.trim().is_empty() && !command.contains('\0'),
            "invalid command"
        );
        self.calls.push(Call {
            id: id.into(),
            command: command.into(),
        });
        Ok(())
    }
}

fn authorize(request: RequestBuilder, token: &str, wire: Wire) -> RequestBuilder {
    if wire == Wire::Messages {
        request
            .header("x-api-key", token)
            .header("anthropic-version", "2023-06-01")
    } else if token.is_empty() {
        request
    } else {
        request.bearer_auth(token)
    }
}

pub struct Uploads {
    ids: HashMap<usize, String>,
    http: Http,
    endpoint: String,
    key: Option<String>,
}

impl Uploads {
    pub fn hosted(&self) -> bool {
        !self.ids.is_empty()
    }
    pub fn new(cfg: &Config) -> Self {
        Self {
            ids: HashMap::new(),
            http: cfg.http.clone(),
            endpoint: format!("{}/files", cfg.base),
            key: None,
        }
    }
    pub async fn prepare(
        &mut self,
        cfg: &Config,
        auth: &Credentials,
        media: &[Media],
    ) -> Result<()> {
        for (i, item) in media.iter().enumerate() {
            if !item.mime.starts_with("video/") {
                continue;
            }
            ensure!(
                cfg.wire == Wire::Responses && matches!(auth, Credentials::Key(_)),
                "video needs a Responses API key and video_read support"
            );
            let key = auth.token().await?;
            let part = Part::bytes(B64.decode(&item.data)?)
                .file_name(item.name.clone())
                .mime_str(&item.mime)?;
            let form = Form::new()
                .text("purpose", "user_data")
                .part("file", part)
                .text("expires_after[anchor]", "created_at")
                .text("expires_after[seconds]", "3600");
            let r: V = self
                .http
                .client()?
                .post(&self.endpoint)
                .bearer_auth(&key)
                .multipart(form)
                .send()
                .await?
                .error_for_status()?
                .json()
                .await?;
            let id = r["id"]
                .as_str()
                .filter(|s| {
                    !s.is_empty()
                        && s.bytes()
                            .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
                })
                .context("invalid file id")?;
            self.key = Some(key);
            self.ids.insert(i, id.into());
        }
        Ok(())
    }
    pub async fn release(&mut self) -> Result<()> {
        let Some(key) = &self.key else { return Ok(()) };
        for i in self.ids.keys().copied().collect::<Vec<_>>() {
            self.http
                .client()?
                .delete(format!("{}/{}", self.endpoint, self.ids[&i]))
                .bearer_auth(key)
                .timeout(Duration::from_secs(10))
                .send()
                .await?
                .error_for_status()?;
            self.ids.remove(&i);
        }
        Ok(())
    }
}
impl Drop for Uploads {
    fn drop(&mut self) {
        if let Some(key) = self.key.take()
            && let Ok(rt) = tokio::runtime::Handle::try_current()
            && let Ok(client) = self.http.client()
        {
            for (_, id) in self.ids.drain() {
                let request = client
                    .delete(format!("{}/{}", self.endpoint, id))
                    .bearer_auth(&key);
                rt.spawn(async move {
                    let _ = request.send().await;
                });
            }
        }
    }
}

async fn anthropic(
    cfg: &Config,
    token: &str,
    body: V,
    delta: &mut (dyn FnMut(&str) + Send),
) -> Result<Reply> {
    let client = Client::builder()
        .api_key(token)
        .base_url(cfg.base.trim_end_matches("/v1"))
        .http_client(cfg.http.client()?.clone())
        .max_retries(0)
        .build()
        .context("configure Anthropic SDK")?;
    let params: MessageCreateParams =
        serde_json::from_value(body).context("invalid Anthropic message")?;
    let mut events = client
        .messages()
        .create_stream(params)
        .accumulate()
        .await
        .context("Anthropic request")?;
    while let Some(event) = events.try_next().await? {
        if let Some(text) = event.text_delta() {
            delta(text);
        }
    }
    let raw = serde_json::to_value(events.final_message().await?)?;
    ensure!(
        matches!(
            raw["stop_reason"].as_str(),
            Some("end_turn" | "stop_sequence" | "tool_use" | "refusal")
        ),
        "incomplete Anthropic response"
    );
    let mut reply = Reply {
        usage: raw["usage"].clone(),
        ..Reply::default()
    };
    let mut thinking = vec![];
    for item in raw["content"]
        .as_array()
        .context("missing Anthropic content")?
    {
        match item["type"].as_str() {
            Some("text") => reply.text.push_str(item["text"].as_str().unwrap_or("")),
            Some("tool_use") => reply.function(
                item["id"].as_str().unwrap_or(""),
                item["name"].as_str().unwrap_or(""),
                &item["input"].to_string(),
            )?,
            Some("thinking" | "redacted_thinking") => {
                if item["type"] == "thinking"
                    && let Some(text) = item["thinking"].as_str()
                {
                    reply.summary.push_str(text);
                    reply.summary.push('\n');
                }
                thinking.push(item);
            }
            _ => {}
        }
    }
    if !thinking.is_empty() {
        reply.replay = Some(json!({"messages":thinking}));
    }
    Ok(reply)
}

pub struct Request<'a> {
    pub offer_terminal: bool,
    pub summaries: bool,
    pub cfg: &'a Config,
    pub auth: &'a Credentials,
    pub thread_id: &'a str,
    pub prefix: Option<&'a str>,
    pub system: &'a str,
    pub history: &'a [&'a Message],
    pub hint: &'a str,
    pub uploads: &'a Uploads,
}

impl Request<'_> {
    pub async fn send(
        &self,
        meter: &mut Meter,
        mut update: impl FnMut(&str) + Send,
    ) -> Result<Reply> {
        let cfg = self.cfg;
        let body = encode::body(self)?;
        let token = self.auth.token().await?;
        let start = Instant::now();
        let mut delta = |text: &str| {
            meter.first();
            if !self.uploads.hosted() {
                update(text);
            }
        };
        let result = async {
            match cfg.wire {
                Wire::Messages => anthropic(cfg, &token, body, &mut delta).await,
                wire => {
                    let path = if wire == Wire::Responses {
                        "responses"
                    } else {
                        "chat/completions"
                    };
                    let url = format!("{}/{path}", cfg.base);
                    let request = authorize(cfg.http.client()?.post(url), &token, wire);
                    // ChatGPT routes by session-id. Conversations sharing a
                    // policy prefix still have independent thread IDs.
                    let request = if matches!(self.auth, Credentials::Account(_))
                        && let Some(key) = body["prompt_cache_key"].as_str()
                    {
                        request
                            .header("session-id", key)
                            .header("thread-id", self.thread_id)
                    } else {
                        request
                    };
                    let request = request.header("Accept", "text/event-stream").json(&body);
                    drop(body);
                    let response = request.send().await?.error_for_status()?;
                    stream::read(response, wire, &mut delta).await
                }
            }
        }
        .await;
        meter.request(
            cfg.wire,
            start.elapsed(),
            result.as_ref().map_or(&V::Null, |r| &r.usage),
        );
        // A provider can quote the key in its refusal, without the space around it.
        // The Anthropic SDK marks where it cut a long text, maybe inside the key.
        let key = token.trim();
        let mut reply = result.map_err(|e| {
            let mut text = format!("{e:#}");
            if !key.is_empty() {
                text = text.replace(key, "[key]");
            }
            for part in (8..key.len()).rev().filter_map(|n| key.get(..n)) {
                text = text.replace(&format!("{part}… ["), "[key]… [");
            }
            anyhow::anyhow!(text)
        })?;
        if self.uploads.hosted() {
            #[derive(serde::Deserialize)]
            struct Video {
                handoff: bool,
                text: String,
            }
            ensure!(reply.calls.is_empty(), "unexpected video tool request");
            let video: Video =
                serde_json::from_str(&reply.text).context("invalid video response")?;
            reply.text = video.text;
            reply.handoff = video.handoff;
            reply.replay = None;
        }
        ensure!(
            !reply.text.is_empty() || !reply.calls.is_empty(),
            "empty model response"
        );
        meter.first();
        if let Some(replay) = &mut reply.replay {
            replay["model"] = json!(cfg.model);
            replay["base"] = json!(cfg.base);
        }
        Ok(reply)
    }
}

/// The efforts of the selected model, from its listing if the provider gives one.
/// The list that starts with none is a guess for models that Tiny does not know.
pub fn efforts<'a>(cfg: &Config, models: &'a [Model]) -> Vec<&'a str> {
    let mut values = vec!["default"];
    if let Some(m) = models
        .iter()
        .find(|m| m.id == cfg.model && !m.efforts.is_empty())
    {
        values.extend(
            m.efforts
                .iter()
                .map(String::as_str)
                .filter(|&v| v != "default"),
        );
    } else if cfg.wire == Wire::Messages
        || cfg
            .model
            .strip_prefix("openai/")
            .unwrap_or(&cfg.model)
            .starts_with("gpt-6.3-astra")
    {
        values.extend(["low", "medium", "high", "xhigh", "max"]);
    } else {
        values.extend(["none", "minimal", "low", "medium", "high", "xhigh", "max"]);
    }
    values
}

#[derive(Clone, Debug)]
pub struct Model {
    pub id: String,
    pub label: String,
    pub efforts: Vec<String>,
}

pub async fn models(cfg: &Config) -> Result<Vec<Model>> {
    let token = cfg
        .credentials()
        .context("set an API key for this endpoint or /login")?
        .token()
        .await?;
    let base = if cfg.wire == Wire::Messages {
        format!("{}/v1", cfg.base.trim_end_matches("/v1"))
    } else {
        cfg.base.clone()
    };
    let mut request = authorize(
        cfg.http.client()?.get(format!("{base}/models")),
        &token,
        cfg.wire,
    );
    if cfg.wire == Wire::Messages {
        request = request.query(&[("limit", "1000")]);
    }
    let response = request.timeout(Duration::from_secs(12)).send().await?;
    ensure!(
        response.status().is_success(),
        "HTTP {}",
        response.status().as_u16()
    );
    let v: V = response.json().await.context("invalid model list")?;
    let mut items = v["models"]
        .as_array()
        .or_else(|| v["data"].as_array())
        .or_else(|| v.as_array())
        .context("invalid model list")?
        .iter()
        .collect::<Vec<_>>();
    if !v["models"].is_array() {
        items.sort_by_key(|m| std::cmp::Reverse(m["created"].as_u64().unwrap_or(0)));
    }
    let mut seen = HashSet::new();
    let mut list = vec![];
    for m in items {
        if matches!(m["visibility"].as_str(), Some("hide" | "hidden" | "none"))
            || m["supported_in_api"] == false
        {
            continue;
        }
        let Some(id) = m["id"].as_str().or(m["slug"].as_str()).or(m.as_str()) else {
            continue;
        };
        if id.is_empty()
            || id.chars().any(|c| c.is_whitespace() || c.is_control())
            || !seen.insert(id)
        {
            continue;
        }
        let label = m["display_name"]
            .as_str()
            .or(m["name"].as_str())
            .unwrap_or("");
        let efforts = m["supported_reasoning_levels"]
            .as_array()
            .or_else(|| m["supported_reasoning_efforts"].as_array())
            .into_iter()
            .flatten()
            .filter_map(|e| e["effort"].as_str().or(e.as_str()))
            .map(String::from)
            .collect();
        list.push(Model {
            id: id.into(),
            label: label.into(),
            efforts,
        });
    }
    ensure!(!list.is_empty(), "no available models");
    Ok(list)
}
