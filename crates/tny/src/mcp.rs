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
use serde::{Deserialize, Deserializer, Serialize, de::IntoDeserializer};
use serde_json::json;
use std::sync::Arc;
use tny_kernel::store;
use tokio::{net::TcpListener, sync::mpsc};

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
    /// Requires a saved local workspace in auto permission mode.
    #[serde(default)]
    background: bool,
    /// With background=true, pin up to four repeatable local shell checks. Each runs twice
    /// in fresh copies before and after repairs. Exit 0 passes, 1 fails. At least one must
    /// fail initially. Only a single tree passing all checks can publish changes.
    #[serde(default)]
    witnesses: Vec<String>,
    /// Saved agent name for a new turn or job, not a file path.
    agent: Option<String>,
    /// Resume a foreground turn with an explicit saved session ID, not "last" or a job ID.
    /// Omit agent. Leave background unset or false. Omit session_id to start fresh.
    /// In ephemeral mode, session_id is null in the result and you cannot resume a session.
    session_id: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct Job {
    /// Job ID returned by tny_ask with background=true.
    id: String,
    /// show returns status and witness evidence. diff returns the patch. apply writes it to the
    /// workspace and revert undoes that. retry reruns a failed job with the same witnesses.
    /// Review the diff before you apply.
    #[serde(default, deserialize_with = "action")]
    action: Action,
}

/// The derived form alone also accepts {"apply":null}.
fn action<'de, D: Deserializer<'de>>(word: D) -> Result<Action, D::Error> {
    Action::deserialize(String::deserialize(word)?.into_deserializer())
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
    /// Ask Tiny to work in the server workspace. Can execute commands and edit files.
    /// Foreground turns return output and session_id. In ephemeral mode, session_id is null and you cannot resume a session.
    /// Background jobs return a job ID and require a saved local workspace in auto permission mode.
    #[tool]
    async fn tny_ask(
        &self,
        Parameters(ask): Parameters<Ask>,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, String> {
        self.ask(ask, context).await.map_err(|e| format!("{e:#}"))
    }

    /// Check a background job's state, result, witness evidence and whether it produced changes, or act on it. Review the patch with action=diff before action=apply.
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
            return job_result(delegate::background(
                &cfg,
                control::initial(&cfg, None)?,
                ask.prompt,
                ask.witnesses,
            )?);
        }
        ensure!(
            ask.witnesses.is_empty(),
            "witnesses require background=true"
        );

        let mut session = control::open(&cfg, ask.session_id.as_deref())?;
        // Over HTTP a notification would turn the JSON response into an event stream.
        let token = context.meta.get_progress_token().filter(|_| !self.http);
        // Room for a burst of 128 full batches, under 2 MB of short lines. A turn never
        // waits, so a client that stops reading misses the rest. So can one that keeps
        // up, if several asks at once each start more instant commands than this.
        let (updates, mut queued) = mpsc::channel(4096);
        // MCP owns stdin and stdout. A caller cannot approve its own commands.
        let notify: Notify = Arc::new(move |notice| match notice {
            Notice::Confirm(_, response) => {
                let _ = response.send(false);
            }
            Notice::Running(command) | Notice::Delegated(command) => {
                let _ = updates.try_send(running(&command));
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
