use super::{
    config::{Entry, Server, variable},
    oauth,
};
use anyhow::{Context, Result, bail, ensure};
use reqwest::{
    header::{HeaderName, HeaderValue},
    redirect,
};
use rmcp::{
    RoleClient, ServiceError, ServiceExt,
    model::{
        CallToolRequestParams, CallToolResponse, ClientConfig, GetPromptRequestParams,
        GetPromptResponse, Implementation, JsonObject, ReadResourceRequestParams,
        ReadResourceResponse,
    },
    service::RunningService,
    transport::{
        StreamableHttpClientTransport, TokioChildProcess,
        streamable_http_client::StreamableHttpClientTransportConfig,
    },
};
use serde_json::{Value, json};
use std::{collections::HashMap, process::Stdio, time::Duration};
use tny_kernel::terminal::{Output, Workspace};
use tokio::time::timeout;

const LIMIT: usize = 4 << 20;
const PAGES: usize = 64;
type Service = RunningService<RoleClient, ClientConfig>;

pub(super) enum Request {
    Tools,
    Resources,
    Templates,
    Prompts,
    Read(String),
    Prompt(String, JsonObject),
    Call(String, JsonObject),
}

impl Request {
    pub fn parse(op: &str, args: &[String]) -> Result<Self> {
        let arguments = || {
            serde_json::from_str(args.get(1).map_or("{}", String::as_str))
                .context("expected a JSON object")
        };
        Ok(match op {
            "tools" => Self::Tools,
            "resources" => Self::Resources,
            "templates" => Self::Templates,
            "prompts" => Self::Prompts,
            "read" => Self::Read(args[0].clone()),
            "prompt" => Self::Prompt(args[0].clone(), arguments()?),
            "call" => Self::Call(args[0].clone(), arguments()?),
            _ => bail!("unknown MCP operation"),
        })
    }

    async fn send(self, peer: &Service) -> Result<Value, ServiceError> {
        // No automatic input/approval follow-ups. A single terminal command
        // grants exactly one call, even if the server asks for more input.
        Ok(match self {
            Self::Tools => json!(peer.list_all_tools_with_max_pages(PAGES).await?.items),
            Self::Resources => json!(peer.list_all_resources_with_max_pages(PAGES).await?.items),
            Self::Templates => json!(
                peer.list_all_resource_templates_with_max_pages(PAGES)
                    .await?
                    .items
            ),
            Self::Prompts => json!(peer.list_all_prompts_with_max_pages(PAGES).await?.items),
            Self::Read(uri) => match peer
                .read_resource_once(ReadResourceRequestParams::new(uri))
                .await?
            {
                ReadResourceResponse::Complete(r) => json!(r),
                _ => return Err(ServiceError::UnexpectedResponse),
            },
            Self::Prompt(name, args) => match peer
                .get_prompt_once(GetPromptRequestParams::new(name).with_arguments(args))
                .await?
            {
                GetPromptResponse::Complete(r) => json!(r),
                _ => return Err(ServiceError::UnexpectedResponse),
            },
            Self::Call(name, args) => match peer
                .call_tool_once(CallToolRequestParams::new(name).with_arguments(args))
                .await?
            {
                CallToolResponse::Complete(r) => json!(r),
                _ => return Err(ServiceError::UnexpectedResponse),
            },
        })
    }
}

fn client_info() -> ClientConfig {
    ClientConfig::new(
        Default::default(),
        Implementation::new("tny", env!("CARGO_PKG_VERSION")),
    )
}

fn http_transport(
    server: &Server,
    token: Option<&str>,
) -> Result<StreamableHttpClientTransport<reqwest::Client>> {
    let mut headers = HashMap::new();
    for (key, value) in &server.headers {
        let name = HeaderName::from_bytes(key.as_bytes())?;
        ensure!(
            !matches!(
                name.as_str(),
                "host"
                    | "accept"
                    | "content-length"
                    | "content-type"
                    | "transfer-encoding"
                    | "mcp-session-id"
                    | "mcp-protocol-version"
            ),
            "reserved MCP header"
        );
        let mut field = HeaderValue::from_str(value)?;
        field.set_sensitive(true);
        ensure!(
            headers.insert(name, field).is_none(),
            "duplicate MCP header"
        );
    }
    let mut options =
        StreamableHttpClientTransportConfig::with_uri(server.url.clone().context("missing URL")?)
            .custom_headers(headers)
            .max_json_response_size(LIMIT)
            .max_sse_event_size(LIMIT)
            .reinit_on_expired_session(false);
    if let Some(token) = token {
        options = options.auth_header(token);
    }
    let http = reqwest::Client::builder()
        .redirect(redirect::Policy::none())
        .retry(reqwest::retry::never())
        .build()?;
    Ok(StreamableHttpClientTransport::with_client(http, options))
}

// OAuth metadata can be advertised only on an unauthorized initialize POST.
// Use the same transport (including routing headers), never a tool call.
pub(super) async fn challenge(server: &Server) -> Result<Option<String>> {
    let transport = http_transport(server, None)?;
    match client_info().serve(transport).await {
        Ok(mut peer) => {
            let _ = peer.close_with_timeout(Duration::from_secs(2)).await;
            Ok(None)
        }
        Err(error) => Ok(error.auth_challenge().map(str::to_owned)),
    }
}

async fn connect(
    workspace: &Workspace,
    entry: &Entry,
    server: &Server,
    token: Option<&str>,
) -> Result<Service> {
    let info = client_info();
    let service = if let Some(command) = &server.command {
        let mut cmd = workspace.stdio_peer(command)?;
        let cwd = server
            .cwd
            .as_ref()
            .map(|dir| entry.directory.join(dir))
            .unwrap_or_else(|| entry.directory.clone());
        cmd.current_dir(cwd).args(&server.args).envs(&server.env);
        let (transport, _) = TokioChildProcess::builder(cmd)
            .process_tree_cleanup(true)
            .stderr(Stdio::null())
            .max_line_length(LIMIT)
            .spawn()
            .context("could not launch stdio MCP server")?;
        info.serve(transport).await
    } else {
        info.serve(http_transport(server, token)?).await
    };
    match service {
        Ok(peer) => Ok(peer),
        Err(e) if e.is_authorization_required() => {
            bail!(
                "authorization required. Run tny mcp login {}",
                super::shell_name(&entry.name)
            )
        }
        Err(_) => bail!(
            "MCP initialization failed for {}. Check its transport, command and credentials",
            entry.name
        ),
    }
}

#[derive(Default)]
pub struct Client {
    // A new runner owns each turn. A changed definition, logout or token
    // rotation must not inherit the previous authenticated connection.
    sessions: HashMap<String, (String, Service)>,
}

pub(super) fn session_key(entry: &Entry, server: &Server, token: Option<&str>) -> Result<String> {
    Ok(super::config::hash(&serde_json::to_vec(&(
        &entry.id, server, token,
    ))?))
}

impl Client {
    pub async fn close(&mut self) {
        let sessions = self.sessions.drain().map(|(_, (_, mut peer))| async move {
            let _ = peer.close_with_timeout(Duration::from_secs(2)).await;
        });
        futures_util::future::join_all(sessions).await;
    }

    pub(super) async fn run(
        &mut self,
        workspace: &Workspace,
        entry: &Entry,
        request: Request,
        compact: bool,
    ) -> Result<Output> {
        let server = entry.resolve()?;
        let duration = Duration::from_millis(server.timeout.unwrap_or(60_000).clamp(1, 600_000));
        let peer = timeout(duration, self.session(workspace, entry, &server))
            .await
            .context("timed out opening MCP server")??;
        let call = matches!(request, Request::Call(..));
        let result = timeout(duration, request.send(peer)).await;
        let data = match result {
            Ok(Ok(data)) => data,
            // rmcp reports a lost stream followed by HTTP 404 as a JSON-RPC
            // internal error. We cannot infer that a side effect failed.
            Ok(Err(ServiceError::McpError(e)))
                if !call || e.code != rmcp::model::ErrorCode::INTERNAL_ERROR =>
            {
                bail!("server returned {e}")
            }
            Ok(Err(e)) if e.is_authorization_required() => {
                bail!(
                    "authorization required. Run tny mcp login {}",
                    super::shell_name(&entry.name)
                )
            }
            other => {
                self.sessions.remove(&entry.name);
                let why = if other.is_err() {
                    "timed out"
                } else {
                    "did not receive a complete response"
                };
                let mut output = Output::failure(format!("MCP {why}"));
                if call {
                    output.unknown = true;
                    output
                        .text
                        .push_str(". Tool outcome unknown. Inspect effects before retrying.");
                }
                return Ok(output);
            }
        };
        let ok = data["isError"] != true;
        let text = if compact {
            serde_json::to_string(&data)?
        } else {
            serde_json::to_string_pretty(&data)?
        };
        ensure!(text.len() <= LIMIT, "MCP result exceeds 4 MiB");
        Ok(Output {
            text,
            ok,
            unknown: false,
            truncated: false,
            code: i32::from(!ok),
        })
    }

    async fn session(
        &mut self,
        workspace: &Workspace,
        entry: &Entry,
        server: &Server,
    ) -> Result<&Service> {
        let token = if let Some(name) = &server.bearer_token_env_var {
            Some(variable(name)?)
        } else if server.url.is_some()
            && !server
                .headers
                .keys()
                .any(|k| k.eq_ignore_ascii_case("authorization"))
        {
            oauth::token(entry, server).await?
        } else {
            None
        };
        let key = session_key(entry, server, token.as_deref())?;
        if !self
            .sessions
            .get(&entry.name)
            .is_some_and(|(id, peer)| *id == key && !peer.is_closed())
        {
            self.sessions.remove(&entry.name);
            ensure!(
                self.sessions.len() < 16,
                "too many live MCP connections in this turn"
            );
            let peer = connect(workspace, entry, server, token.as_deref()).await?;
            self.sessions.insert(entry.name.clone(), (key, peer));
        }
        Ok(&self.sessions[&entry.name].1)
    }
}
