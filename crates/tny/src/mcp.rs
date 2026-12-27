//! Inbound MCP calls use the workspace and credentials selected by the server.
use crate::{
    Args, Config,
    agent::{self, Notice, Notify, Prompt},
    control, delegate,
};
use anyhow::{Result, ensure};
use axum::{
    Router,
    extract::Request,
    http::{StatusCode, header},
    middleware::{self, Next},
    response::Response,
};
use rmcp::{
    RoleServer, ServiceExt,
    handler::server::wrapper::Parameters,
    model::{CallToolResult, ProgressNotificationParam},
    schemars,
    service::RequestContext,
    tool, tool_router,
    transport::{
        stdio_pipes,
        streamable_http_server::{
            StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager,
        },
    },
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    sync::{Arc, Mutex},
    thread,
    time::Duration,
};
use tny_kernel::{controller, store};
use tokio::{
    net::TcpListener,
    sync::mpsc::{self, error::TrySendError},
    task::block_in_place,
};

/// How many milliseconds a turn waits in total for a client that has stopped reading its
/// progress updates. Each queued update earns some back, so a client that keeps up does
/// not run out in a long turn, and a slow one costs at most that much per command.
const PATIENCE: u32 = 500;
const EARNED: u32 = 10;

#[derive(Clone)]
struct Server {
    cfg: Arc<Config>,
    http: bool,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct Ask {
    /// Self-contained assignment for Tiny. Must be nonblank and at most 4 MiB in UTF-8 bytes.
    prompt: String,
    /// Start a detached job in a private Git snapshot and immediately return a job ID for tny_job.
    #[serde(default)]
    background: bool,
    /// Saved agent name for a new turn or job, not a file path.
    agent: Option<String>,
    /// Resume a foreground turn with an explicit saved session ID, not "last" or a job ID.
    /// Omit agent. Leave background unset or false. Omit session_id to start fresh.
    session_id: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct Job {
    /// Job ID returned by tny_ask with background=true.
    id: String,
    /// show returns status. diff returns the patch. apply writes it to the workspace and revert
    /// undoes that. retry reruns a failed job. Review the diff before you apply.
    #[serde(default)]
    action: Action,
}

#[derive(Clone, Copy, Default, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
#[schemars(inline)]
enum Action {
    #[default]
    Show,
    Diff,
    Apply,
    Revert,
    Retry,
}

impl Action {
    fn word(self) -> &'static str {
        match self {
            Self::Show => "show",
            Self::Diff => "diff",
            Self::Apply => "apply",
            Self::Revert => "revert",
            Self::Retry => "retry",
        }
    }
}

#[tool_router(server_handler)]
impl Server {
    /// Ask Tiny to work in the server workspace. Returns output and session_id, or a job ID for background work. Can execute commands and edit files.
    #[tool]
    async fn tny_ask(
        &self,
        Parameters(ask): Parameters<Ask>,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, String> {
        self.ask(ask, context).await.map_err(|e| format!("{e:#}"))
    }

    /// Check a background job's state, result and whether it produced changes, or act on it. Review the patch with action=diff before action=apply.
    #[tool]
    async fn tny_job(&self, Parameters(job): Parameters<Job>) -> Result<CallToolResult, String> {
        self.job(job).await.map_err(|e| format!("{e:#}"))
    }
}

fn job_result(output: delegate::Output) -> Result<CallToolResult> {
    let status = serde_json::from_str(&output.text)?;
    Ok(if output.launch_failed {
        CallToolResult::structured_error(status)
    } else {
        CallToolResult::structured(status)
    })
}

/// One bounded line naming a command, without control characters.
fn running(command: &str) -> String {
    let end = command.floor_char_boundary(200);
    let cut = if end < command.len() { "…" } else { "" };
    // single() leaves the Unicode line and paragraph separators in place.
    let line = tny_ui::single(&command[..end]).replace(['\u{2028}', '\u{2029}'], " ");
    format!("$ {line}{cut}")
}

impl Server {
    async fn job(&self, Job { id, action }: Job) -> Result<CallToolResult> {
        ensure!(
            !self.cfg.confirm || matches!(action, Action::Show | Action::Diff),
            "--permission-mode ask refuses job {}: nobody can confirm it over MCP",
            action.word()
        );
        let cfg = self.cfg.clone();
        // Job actions read, write and sync files. Keep them off the async workers.
        tokio::task::spawn_blocking(move || {
            let output = delegate::jobs(&cfg, &[action.word(), &id])?;
            if matches!(action, Action::Diff) {
                let result = json!({"id":id, "patch":output.text});
                return Ok(CallToolResult::structured(result));
            }
            job_result(output)
        })
        .await?
    }

    async fn ask(&self, ask: Ask, context: RequestContext<RoleServer>) -> Result<CallToolResult> {
        ensure!(
            !ask.prompt.trim().is_empty() && ask.prompt.len() <= 4 << 20,
            "provide a prompt up to 4 MiB"
        );
        if let Some(id) = &ask.session_id {
            ensure!(
                id != "last" && !ask.background && ask.agent.is_none(),
                "use an explicit session_id without background or agent"
            );
        }
        let mut cfg = (*self.cfg).clone();
        if let Some(name) = ask.agent {
            // Only the operator can select a controller file via --agent.
            store::name(&name)?;
            cfg.agent = Some(name);
        }
        if ask.background {
            let source =
                control::initial(&cfg, None)?.unwrap_or_else(|| controller::DEFAULT.to_owned());
            let name = cfg.agent.as_deref().unwrap_or("default");
            return job_result(delegate::submit(&cfg, name, source, ask.prompt)?);
        }

        let mut session = control::open(&cfg, ask.session_id.as_deref())?;
        // Over HTTP a notification would turn the JSON response into an event stream.
        let token = context.meta.get_progress_token().filter(|_| !self.http);
        let (updates, mut queued) = mpsc::channel(32);
        if token.is_none() {
            queued.close();
        }
        let patience = Mutex::new(PATIENCE);
        // MCP owns stdin and stdout. A caller cannot approve its own commands.
        let notify: Notify = Arc::new(move |notice| match notice {
            Notice::Confirm(_, response) => {
                let _ = response.send(false);
            }
            Notice::Running(command) => {
                let mut patience = patience.lock().unwrap();
                let mut update = running(&command);
                // Quick commands can outrun a client that keeps up, so wait for room.
                // Once patience runs out, updates are dropped.
                loop {
                    match updates.try_send(update) {
                        Err(TrySendError::Full(back)) if *patience > 0 => {
                            update = back;
                            *patience -= 1;
                            block_in_place(|| thread::sleep(Duration::from_millis(1)));
                        }
                        Ok(()) => {
                            *patience = PATIENCE.min(*patience + EARNED);
                            break;
                        }
                        Err(_) => break,
                    }
                }
            }
            _ => {}
        });
        // The turn owns the session and the sender. Its end releases the session and
        // closes the queue, even if the client has stopped reading. It runs as its own
        // task because built-in commands never yield to a forwarder sharing theirs.
        let turn = tokio::spawn(async move {
            Box::pin(agent::turn(
                &cfg,
                &mut session,
                Prompt::new(&cfg, ask.prompt, vec![]),
                &agent::Inputs::default(),
                &notify,
                context.ct.cancelled(),
            ))
            .await
        });
        // Each send is awaited here, so no progress can follow the response.
        let forward = async move {
            let Some(token) = token else { return };
            let mut progress = 0.0;
            while let Some(message) = queued.recv().await {
                progress += 1.0;
                let update =
                    ProgressNotificationParam::new(token.clone(), progress).with_message(message);
                // Progress is advisory: a cancelled request or a closed client is fine.
                let _ = context.peer.notify_progress(update).await;
            }
        };
        let (report, ()) = tokio::join!(turn, forward);
        let report = report?;
        let mut result = json!({"session_id":report.session_id, "output":report.output});
        if let Some(error) = report.error {
            result["error"] = json!(error);
            return Ok(CallToolResult::structured_error(result));
        }
        Ok(CallToolResult::structured(result))
    }
}

pub async fn serve(cfg: Config, args: &Args) -> Result<()> {
    ensure!(args.words == ["mcp"], "use tny mcp [--http]");
    ensure!(
        args.resume.is_none() && args.harness.is_none() && args.attach.is_empty(),
        "use tny mcp --help for supported options"
    );
    let server = Server {
        cfg: Arc::new(cfg),
        http: args.http,
    };
    if !args.http {
        server.serve(stdio_pipes()).await?.waiting().await?;
        return Ok(());
    }

    let host = args.host.as_deref().unwrap_or("127.0.0.1");
    let listener = TcpListener::bind((host, args.port.unwrap_or(8080))).await?;
    let address = listener.local_addr()?;
    let token = match std::env::var("TNY_MCP_TOKEN") {
        Err(std::env::VarError::NotPresent) => None,
        Ok(value) if !value.is_empty() && value.bytes().all(|b| b.is_ascii_graphic()) => {
            Some(value)
        }
        _ => anyhow::bail!("TNY_MCP_TOKEN must be nonempty printable ASCII without spaces"),
    };
    ensure!(
        address.ip().is_loopback() || token.is_some(),
        "set TNY_MCP_TOKEN to serve HTTP beyond loopback"
    );
    let mut config = StreamableHttpServerConfig::default()
        .with_legacy_session_mode(false)
        .with_json_response(true)
        .enforce_origin_validation();
    if address.ip().is_unspecified() {
        // A wildcard bind accepts any interface, always with bearer authentication.
        config = config.disable_allowed_hosts();
    } else {
        config
            .allowed_hosts
            .extend([host.to_owned(), address.ip().to_string()]);
    }
    let service = StreamableHttpService::new(
        move || Ok(server.clone()),
        Arc::new(LocalSessionManager::default()),
        config,
    );
    let mut router = Router::new().route_service("/mcp", service);
    if let Some(token) = token {
        let expected = Arc::new(format!("Bearer {token}"));
        router = router.layer(middleware::from_fn(move |request: Request, next: Next| {
            let expected = expected.clone();
            async move {
                let authorized =
                    request
                        .headers()
                        .get(header::AUTHORIZATION)
                        .is_some_and(|value| {
                            aws_lc_rs::constant_time::verify_slices_are_equal(
                                value.as_bytes(),
                                expected.as_bytes(),
                            )
                            .is_ok()
                        });
                if !authorized {
                    return Err((
                        StatusCode::UNAUTHORIZED,
                        [(header::WWW_AUTHENTICATE, "Bearer")],
                    ));
                }
                Ok::<Response, _>(next.run(request).await)
            }
        }));
    }
    eprintln!("tny MCP listening at http://{address}/mcp");
    axum::serve(listener, router).await?;
    Ok(())
}
