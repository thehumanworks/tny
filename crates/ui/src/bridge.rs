//! One controller per child process. No terminal detection or filesystem I/O
//! is performed on behalf of the peer. See docs/ui-bridge.md for the wire format.
use crate::display::{Assets, ImageMode, theme};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    io::{self, BufRead, Write},
    time::{SystemTime, UNIX_EPOCH},
};
use tny_ui::{
    clip, document,
    ui::{Event, Images, Outcome, Session, Theme},
};

const MAX_LINE: usize = 1 << 20;
const MAX_ID: u64 = (1 << 53) - 1;
const MAX_INSTANCES: usize = 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Address {
    session: String,
    instance: String,
    revision: u64,
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "lowercase", deny_unknown_fields)]
enum Operation {
    Open {
        source: String,
        viewport: Option<Viewport>,
    },
    Replace {
        source: String,
    },
    Render {
        viewport: Viewport,
    },
    Input {
        event: Event,
    },
    Answer {
        values: Value,
    },
    Transcript,
    Close,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Viewport {
    width: Option<usize>,
    height: Option<usize>,
    theme: Option<String>,
    tokens: Option<Value>,
    images: Option<ImageMode>,
    ansi: bool,
}

struct View {
    width: usize,
    height: usize,
    theme: Theme,
    images: Images,
    ansi: bool,
}

impl Viewport {
    fn prepare(self) -> Check<View> {
        let width = self.width.unwrap_or(72);
        let height = self.height.unwrap_or(40);
        if !(1..=512).contains(&width) || !(1..=512).contains(&height) || width * height > 65536 {
            return Err((
                "viewport",
                "Choose 1 to 512 rows and columns within 65536 cells".into(),
            ));
        }
        let theme = theme(self.theme.as_deref(), self.tokens.as_ref())
            .map_err(|e| ("viewport", e.to_string()))?;
        // A host embedding tny-ui supplies its own capability decision. The
        // helper never reads TERM and never sends a probe through the pipe.
        let images = match self.images {
            Some(ImageMode::Kitty) => Images::Kitty,
            Some(ImageMode::Unicode) => Images::Unicode,
            _ => Images::Text,
        };
        Ok(View {
            width,
            height,
            theme,
            images,
            ansi: self.ansi,
        })
    }
}

struct Live {
    ui: Session,
    view: View,
}

impl Live {
    fn snapshot(&mut self, updated: bool, outcome: Option<&Outcome>) -> Value {
        let Self { ui, view } = self;
        let mut result = json!({
            "instance":ui.instance(), "revision":ui.revision(),
            "interactive":ui.interactive(), "focus":ui.focus(), "values":ui.values(),
            "draft":ui.draft(), "outcome":outcome
        });
        if updated {
            result["document"] = json!(ui.document());
        }
        if outcome.is_none() {
            let frame = ui.render(view.width, view.height, &view.theme, view.images);
            result["plain"] = json!(frame.plain());
            if view.ansi {
                result["ansi"] = json!(frame.ansi());
            }
            result["frame"] = json!(frame);
        }
        result
    }
}

struct Bridge {
    epoch: String,
    sequence: u64,
    used: HashSet<String>,
    live: Option<Live>,
    assets: Assets,
}

type Check<T> = Result<T, (&'static str, String)>;

fn compile(source: &str) -> Check<document::Document> {
    document::parse(source).map_err(|diag| ("document", diag.to_string()))
}

impl Bridge {
    fn new(assets: Assets) -> Self {
        // A generation marker for stale requests, not an authentication token.
        // Only the parent controlling both private pipes is trusted.
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        Self {
            epoch: format!("{:x}-{now:x}", std::process::id()),
            sequence: 0,
            used: HashSet::new(),
            live: None,
            assets,
        }
    }

    fn execute(&mut self, id: u64, mut body: Value) -> Check<Value> {
        if body["v"] != 1 {
            return Err(("version", "Expected bridge v1".into()));
        }
        if id <= self.sequence {
            return Err(("duplicate", "Use a new, increasing request ID".into()));
        }
        self.sequence = id;
        let map = body
            .as_object_mut()
            .ok_or(("invalid", "Expected an object".into()))?;
        map.remove("v");
        map.remove("id");
        if map.get("op").and_then(Value::as_str) == Some("hello") {
            if map.len() != 1 {
                return Err(("invalid", "Unexpected handshake fields".into()));
            }
            return Ok(json!({
                "session": self.epoch, "version": env!("CARGO_PKG_VERSION"),
                "maxLine": MAX_LINE, "maxInstances": MAX_INSTANCES,
                "operations":["open","replace","render","input","answer","transcript","close"]
            }));
        }
        let address = json!({
            "session":map.remove("session"),"instance":map.remove("instance"),
            "revision":map.remove("revision")
        });
        let Address {
            session,
            instance,
            revision,
        } = serde_json::from_value(address)
            .map_err(|_| ("invalid", "Supply session, instance and revision".into()))?;
        if session != self.epoch {
            return Err(("session", "Session lost. Request a fresh review".into()));
        }
        if !(1..=128).contains(&instance.len())
            || !instance.bytes().all(|b| b.is_ascii_graphic())
            || !(1..=MAX_ID).contains(&revision)
        {
            return Err((
                "invalid",
                "Expected a short instance ID and a positive revision".into(),
            ));
        }
        let command = serde_json::from_value::<Operation>(body)
            .map_err(|_| ("invalid", "Invalid operation or arguments".into()))?;
        let mut updated = false;
        let mut outcome = None;
        if let Operation::Open { source, viewport } = command {
            if self.live.is_some() {
                return Err(("busy", "Finish the active review first".into()));
            }
            if self.used.contains(&instance) {
                return Err(("reused", "Open a fresh instance".into()));
            }
            if self.used.len() >= MAX_INSTANCES {
                return Err((
                    "limit",
                    "Start a new helper for additional documents".into(),
                ));
            }
            let view = viewport.unwrap_or_default().prepare()?;
            let mut ui = Session::new(compile(&source)?, &instance, revision);
            self.assets
                .bind(&mut ui)
                .map_err(|e| ("asset", e.to_string()))?;
            self.used.insert(instance);
            self.live = Some(Live { ui, view });
            updated = true;
        } else {
            let Live { ui, view } = self
                .live
                .as_mut()
                .ok_or(("inactive", "No active review".into()))?;
            if ui.instance() != instance
                || if matches!(command, Operation::Replace { .. }) {
                    revision <= ui.revision()
                } else {
                    revision != ui.revision()
                }
            {
                return Err(("stale", "Instance or revision does not match".into()));
            }
            match command {
                Operation::Replace { source } => {
                    ui.replace(compile(&source)?, revision)
                        .map_err(|e| ("stale", e))?;
                    updated = true;
                }
                Operation::Render { viewport } => *view = viewport.prepare()?,
                Operation::Input { event } => {
                    outcome = ui.handle(event).map_err(|e| ("event", e))?
                }
                Operation::Answer { values } => {
                    outcome = Some(ui.answer(&values).map_err(|e| ("event", e))?)
                }
                Operation::Transcript => {
                    return Ok(json!({"instance":instance, "revision":revision,
                        "text":ui.transcript(view.width).join("\n")}));
                }
                Operation::Close => {
                    self.live = None;
                    return Ok(json!({"closed":true}));
                }
                Operation::Open { .. } => unreachable!(),
            }
        }
        let result = self
            .live
            .as_mut()
            .expect("live review established above")
            .snapshot(updated, outcome.as_ref());
        if outcome.is_some() {
            self.live = None;
        }
        Ok(result)
    }

    fn request(&mut self, bytes: &[u8]) -> Value {
        if bytes.len() > MAX_LINE {
            return failure(None, "limit", "Request exceeds 1 MiB");
        }
        let Ok(msg) = serde_json::from_slice::<Value>(bytes) else {
            return failure(None, "json", "Invalid JSON");
        };
        let Some(id) = msg["id"].as_u64().filter(|n| (1..=MAX_ID).contains(n)) else {
            return failure(
                None,
                "id",
                "Use a positive integer request ID up to 2^53 - 1",
            );
        };
        match self.execute(id, msg) {
            Ok(result) => json!({"v":1,"id":id,"ok":true,"result":result}),
            Err((code, text)) => {
                let mut error = failure(Some(id), code, &text);
                // A rejected edit can move focus, change validation notices
                // and invalidate pointer geometry. Redraw before accepting
                // any further user input. Never leak state on stale IDs.
                if code == "event"
                    && let Some(live) = self.live.as_mut()
                {
                    error["error"]["state"] = live.snapshot(false, None);
                }
                error
            }
        }
    }
}

fn failure(id: Option<u64>, code: &str, message: &str) -> Value {
    json!({"v":1,"id":id,"ok":false,"error":{"code":code,"message":clip(message,240)}})
}

/// Read through an oversized message without retaining it. A truncated last
/// line at EOF is never an action. Do not accept a second request until the
/// first response has been flushed.
fn serve(mut input: impl BufRead, mut output: impl Write, mut state: Bridge) -> io::Result<()> {
    let mut line = Vec::new();
    loop {
        let buf = input.fill_buf()?;
        if buf.is_empty() {
            return Ok(());
        }
        let end = buf.iter().position(|&b| b == b'\n');
        let take = end.unwrap_or(buf.len());
        let n = take.min(MAX_LINE + 1 - line.len());
        line.extend_from_slice(&buf[..n]);
        input.consume(take + usize::from(end.is_some()));
        if end.is_some() {
            let response = state.request(&line);
            line.clear();
            let mut bytes = serde_json::to_vec(&response)?;
            if bytes.len() > MAX_LINE {
                // A frame that cannot be delivered must never leave hidden,
                // interactive controls. Reopening needs a new instance.
                state.live = None;
                bytes = serde_json::to_vec(&failure(
                    response["id"].as_u64(),
                    "limit",
                    "Response exceeds 1 MiB. Reopen at a smaller size",
                ))?;
            }
            output.write_all(&bytes)?;
            output.write_all(b"\n")?;
            output.flush()?;
        }
    }
}

pub fn run(assets: Assets) -> io::Result<()> {
    match serve(io::stdin().lock(), io::stdout().lock(), Bridge::new(assets)) {
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => Ok(()),
        status => status,
    }
}
