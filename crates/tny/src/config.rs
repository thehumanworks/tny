use crate::auth::{Auth, OPENAI, Registration};
use anyhow::{Context, Result, bail, ensure};
use clap::Parser;
use reqwest::Client;
use serde_json::Value;
use std::{
    env,
    path::PathBuf,
    sync::{Arc, OnceLock},
    time::Duration,
};
use tny_kernel::store;

#[derive(Parser, Debug)]
#[command(
    name = "tny",
    args_override_self = true,
    version,
    about = "Tiny · a programmable terminal agent"
)]
pub struct Args {
    /// openai, anthropic or a compatible provider
    #[arg(long)]
    pub provider: Option<String>,
    /// OpenAI defaults to gpt-6.3-astra
    #[arg(long)]
    pub model: Option<String>,
    // Legacy file-only option also supports extensionless paths and resumed sessions.
    #[arg(long, hide = true)]
    pub harness: Option<PathBuf>,
    /// Run a delegate in a private workspace and return its durable job ID
    #[arg(long)]
    pub background: bool,
    /// Serve MCP over Streamable HTTP at /mcp instead of stdio
    #[arg(long)]
    pub http: bool,
    /// HTTP bind host (default 127.0.0.1). Non-loopback requires TNY_MCP_TOKEN.
    #[arg(long, requires = "http")]
    pub host: Option<String>,
    /// HTTP bind port (default 8080, 0 selects an available port)
    #[arg(long, requires = "http")]
    pub port: Option<u16>,
    /// Show what mcp install would run, without changing settings
    #[arg(long)]
    pub dry_run: bool,
    /// Save an agent in this project
    #[arg(long, conflicts_with = "global")]
    pub project: bool,
    /// Save an agent across projects (default)
    #[arg(long)]
    pub global: bool,
    /// Start with a saved agent or a Lua file (e.g. reviewer or ./reviewer.lua)
    #[arg(long, value_name = "NAME|FILE", conflicts_with_all = ["harness", "resume"])]
    pub agent: Option<String>,
    #[arg(long,value_parser=["chat","responses","messages"])]
    pub wire_api: Option<String>,
    /// Set the model’s reasoning effort
    #[arg(long)]
    pub effort: Option<String>,
    /// Override the provider endpoint
    #[arg(long)]
    pub base_url: Option<String>,
    /// Choose the local project directory
    #[arg(long)]
    pub cwd: Option<PathBuf>,
    /// Run all workspace commands over SSH
    #[arg(long)]
    pub remote: Option<String>,
    /// Choose the working directory on the SSH host
    #[arg(long)]
    pub remote_cwd: Option<String>,
    /// Resume the latest foreground session in this workspace (same as --resume last)
    #[arg(short = 'c', long = "continue", conflicts_with_all = ["resume", "agent"])]
    pub continue_session: bool,
    /// Continue a saved session by ID
    #[arg(long)]
    pub resume: Option<String>,
    /// Keep this conversation in memory
    #[arg(long)]
    pub ephemeral: bool,
    /// Pin the composer to the bottom without switching terminal buffers
    #[arg(long)]
    pub fullscreen: bool,
    /// Machine-readable answer, requests, metrics and tool results
    #[arg(long)]
    pub json: bool,
    /// Stream native UI JSON lines for a literal piped prompt. Commands are denied.
    #[arg(long, conflicts_with_all = ["json", "attach"])]
    pub ui: bool,
    /// Limit steps per turn (model requests or independent Lua batches). Zero means unlimited.
    #[arg(long, default_value_t = 0)]
    pub max_steps: usize,
    /// Let goal planners see up to six recent foreground session titles
    #[arg(long)]
    pub goal_activity: bool,
    /// Review each command with ask. Defaults to auto.
    #[arg(long,value_parser=["ask","auto"])]
    pub permission_mode: Option<String>,
    /// Set the context budget in tokens
    #[arg(long)]
    pub context_window: Option<usize>,
    /// Print the sign-in link without opening a browser
    #[arg(long)]
    pub no_browser: bool,
    /// Paste the callback URL from a browser on another device
    #[arg(long)]
    pub device: bool,
    /// Sign in without reusing the saved account identity
    #[arg(long)]
    pub new: bool,
    /// Remove the saved account on logout
    #[arg(long)]
    pub forget: bool,
    /// Attach a local image, audio clip or video. Repeat for more files.
    #[arg(long)]
    pub attach: Vec<PathBuf>,
    /// Use raw 24 kHz mono signed 16-bit PCM on stdin/stdout for voice
    #[arg(long)]
    pub pcm: bool,
    /// Choose the Realtime model for speech
    #[arg(long)]
    pub voice_model: Option<String>,
    #[arg(value_name = "COMMAND")]
    pub words: Vec<String>,
}

#[derive(Clone, Copy, Eq, PartialEq, Debug)]
pub enum Wire {
    Responses,
    Chat,
    Messages,
}
// Loading system certificates is unnecessary for local commands and the first frame.
#[derive(Clone, Default)]
pub struct Http(Arc<OnceLock<Client>>);

impl Http {
    pub fn client(&self) -> Result<&Client> {
        if let Some(client) = self.0.get() {
            return Ok(client);
        }
        let client = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(20))
            .read_timeout(Duration::from_secs(180))
            .user_agent(concat!("tny/", env!("CARGO_PKG_VERSION")))
            .build()?;
        Ok(self.0.get_or_init(|| client))
    }
}

#[derive(Clone)]
pub struct Config {
    pub goal_activity: bool,
    pub goal_worker: bool,
    pub delegated: bool,
    pub job_instructions: Option<String>,
    pub pins: tny_kernel::goals::Pins,
    pub strong: tny_kernel::goals::Pins,
    pub home: PathBuf,
    pub root: PathBuf,
    pub agent: Option<String>,
    pub cwd: PathBuf,
    pub provider: String,
    pub wire: Wire,
    pub base: String,
    pub model: String,
    pub voice_model: String,
    pub effort: Option<String>,
    pub auth: Auth,
    pub http: Http,
    key: Option<String>,
    key_name: String,
    pub ephemeral: bool,
    pub max_steps: usize,
    pub confirm: bool,
    pub window: usize,
    pub remote: Option<String>,
    pub remote_cwd: Option<String>,
}
#[derive(Clone, PartialEq)]
pub enum Credentials {
    Key(String),
    Account(Registration),
}
impl Credentials {
    pub async fn token(&self) -> Result<String> {
        match self {
            Self::Key(k) => Ok(k.clone()),
            Self::Account(r) => r.token().await,
        }
    }
}

fn endpoint(base: &str) -> Result<()> {
    let parsed = url::Url::parse(base).context("set a provider base URL")?;
    ensure!(
        matches!(parsed.scheme(), "http" | "https")
            && parsed.host().is_some()
            && parsed.username().is_empty()
            && parsed.password().is_none()
            && parsed.query().is_none()
            && parsed.fragment().is_none(),
        "invalid base URL"
    );
    Ok(())
}

impl Args {
    /// Refuse values that Config refuses in any project, environment and settings.json.
    pub fn check(&self) -> Result<()> {
        if let Some(name) = &self.provider {
            store::name(name)?;
        }
        if let Some(base) = &self.base_url {
            endpoint(base)?;
        }
        ensure!(
            self.context_window != Some(0),
            "context window must be positive"
        );
        let cwd = self.cwd.clone().unwrap_or_default();
        ensure!(
            cwd.is_relative() || cwd.is_dir(),
            "invalid project directory"
        );
        tny_kernel::terminal::Workspace {
            cwd,
            remote: self.remote.clone(),
            remote_cwd: self.remote_cwd.clone(),
        }
        .validate()
    }
}

pub fn var(key: &str) -> Option<String> {
    env::var(key).ok().filter(|s| !s.is_empty())
}
impl Config {
    pub fn new(args: &Args, home: PathBuf) -> Result<Self> {
        let cwd = args
            .cwd
            .clone()
            .unwrap_or(env::current_dir()?)
            .canonicalize()?;
        ensure!(cwd.is_dir(), "invalid project directory");
        let root = home.join(".tny");
        let config: Value = serde_json::from_str(
            &store::read(&root.join("settings.json"))?.unwrap_or_else(|| "{}".into()),
        )?;
        let provider = args
            .provider
            .clone()
            .or_else(|| var("TNY_PROVIDER"))
            .unwrap_or_else(|| "openai".into());
        store::name(&provider)?;
        let stem = provider.to_ascii_uppercase().replace('-', "_");
        let profile = &config[&provider];
        let setting = |key: &str| {
            var(&format!("{stem}_{}", key.to_ascii_uppercase()))
                .or_else(|| profile[key].as_str().map(String::from))
        };
        let (default_base, default_wire, default_model) = match provider.as_str() {
            "openai" => (OPENAI, "responses", "gpt-6.3-astra"),
            "anthropic" => ("https://api.anthropic.com", "messages", "claude-sonnet-4-6"),
            "openrouter" => (
                "https://openrouter.ai/api/v1",
                "responses",
                "openai/gpt-6.3-astra",
            ),
            _ => ("", "chat", ""),
        };
        let model = args
            .model
            .clone()
            .or_else(|| setting("model"))
            .unwrap_or_else(|| default_model.into());
        let base = args
            .base_url
            .clone()
            .or_else(|| setting("base_url"))
            .unwrap_or_else(|| default_base.into())
            .trim_end_matches('/')
            .to_string();
        endpoint(&base)?;
        let wire = match args
            .wire_api
            .clone()
            .or_else(|| setting("wire_api"))
            .as_deref()
            .unwrap_or(default_wire)
        {
            "responses" => Wire::Responses,
            "chat" => Wire::Chat,
            "messages" => Wire::Messages,
            _ => bail!("expected responses, messages or chat"),
        };
        let key_name = format!("{stem}_API_KEY");
        let http = Http::default();
        let auth = Auth::new(root.join("auth/openai"), http.clone())?;
        let window = args
            .context_window
            .or_else(|| setting("context_window")?.parse().ok())
            .or_else(|| profile["context_window"].as_u64().map(|n| n as usize))
            .unwrap_or(258000);
        ensure!(window > 0, "context window must be positive");
        Ok(Self {
            goal_activity: args.goal_activity,
            goal_worker: false,
            delegated: false,
            job_instructions: None,
            pins: tny_kernel::goals::Pins {
                model: args.model.clone(),
                effort: args.effort.clone(),
            },
            strong: tny_kernel::goals::Pins {
                model: setting("strong_model"),
                effort: setting("strong_effort"),
            },
            home,
            root,
            agent: args.agent.clone(),
            cwd,
            wire,
            base,
            model,
            voice_model: args
                .voice_model
                .clone()
                .or_else(|| var("TNY_VOICE_MODEL"))
                .unwrap_or_else(|| "gpt-realtime-2.1".into()),
            effort: args
                .effort
                .clone()
                .or_else(|| setting("effort"))
                .filter(|s| s != "default"),
            key: var(&key_name),
            key_name,
            auth,
            http,
            provider,
            window,
            ephemeral: args.ephemeral,
            max_steps: args.max_steps,
            confirm: args.permission_mode.as_deref() == Some("ask"),
            remote: args.remote.clone(),
            remote_cwd: args.remote_cwd.clone(),
        })
    }
    pub fn provider_args(&self) -> Vec<String> {
        let wire = match self.wire {
            Wire::Chat => "chat",
            Wire::Responses => "responses",
            Wire::Messages => "messages",
        };
        vec![
            format!("--provider={}", self.provider),
            format!("--wire-api={wire}"),
            format!("--model={}", self.model),
            format!("--base-url={}", self.base),
        ]
    }
    pub fn workspace(&self) -> tny_kernel::terminal::Workspace {
        tny_kernel::terminal::Workspace {
            cwd: self.cwd.clone(),
            remote: self.remote.clone(),
            remote_cwd: self.remote_cwd.clone(),
        }
    }
    pub fn plan_eligible(&self) -> bool {
        self.provider == "openai" && self.base == self.auth.endpoint && self.wire == Wire::Responses
    }
    // Starting with GPT-6.2, Responses places top-level instructions after input,
    // outside the cacheable prefix. Other endpoints may still prepend them.
    pub fn appends_instructions(&self) -> bool {
        self.plan_eligible()
            && self
                .model
                .strip_prefix("gpt-")
                .and_then(|name| {
                    let version = name.split('-').next()?;
                    let (major, minor) = version.split_once('.').unwrap_or((version, "0"));
                    Some((major.parse::<u16>().ok()?, minor.parse::<u16>().ok()?))
                })
                .is_some_and(|v| v >= (6, 2))
    }
    pub fn credentials(&self) -> Result<Credentials> {
        if let Some(k) = &self.key {
            return Ok(Credentials::Key(k.clone()));
        }
        if self.provider == "local" {
            return Ok(Credentials::Key(String::new()));
        }
        if self.plan_eligible() {
            return Ok(Credentials::Account(self.auth.registration()?));
        }
        bail!("set {}. This endpoint requires an API key.", self.key_name)
    }
    pub fn status(&self) -> Result<String> {
        if self.key.is_some() {
            return Ok("API key".into());
        }
        if self.provider == "local" {
            return Ok("local".into());
        }
        if self.plan_eligible() {
            return self.auth.status();
        }
        Ok(format!("set {}", self.key_name))
    }
}
