use super::Options;
use crate::config::Config;
use anyhow::{Context, Result, bail, ensure};
use aws_lc_rs::digest::{SHA256, digest};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    env,
    fs::{self, File},
    path::{Path, PathBuf},
};
use tny_kernel::store;
use url::Url;

#[derive(Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub(super) struct Server {
    #[serde(
        rename = "type",
        alias = "transport",
        skip_serializing_if = "Option::is_none"
    )]
    kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(alias = "httpUrl", skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(alias = "http_headers", skip_serializing_if = "BTreeMap::is_empty")]
    pub headers: BTreeMap<String, String>,
    #[serde(
        alias = "bearer_token_env_var",
        skip_serializing_if = "Option::is_none"
    )]
    pub bearer_token_env_var: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub oauth: Option<OAuth>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timeout: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    disabled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    enabled: Option<bool>,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub(super) struct OAuth {
    #[serde(alias = "expectedIssuer", skip_serializing_if = "Option::is_none")]
    pub issuer: Option<String>,
    #[serde(alias = "client_id", skip_serializing_if = "Option::is_none")]
    pub client_id: Option<String>,
    #[serde(alias = "client_secret_env", skip_serializing_if = "Option::is_none")]
    pub client_secret_env: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub scopes: Vec<String>,
    #[serde(alias = "callback_port", skip_serializing_if = "Option::is_none")]
    pub callback_port: Option<u16>,
}

pub(super) fn variable(name: &str) -> Result<String> {
    ensure!(
        !name.is_empty() && name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_'),
        "invalid MCP environment variable name"
    );
    crate::config::var(name).with_context(|| format!("set {name} for this server"))
}

// Expand only after approval. Never evaluate shell expressions or recursively
// expand variable contents. Only the original references go on disk.
fn expand(mut text: &str, directory: &Path) -> Result<String> {
    let mut result = String::new();
    while let Some((prefix, rest)) = text.split_once("${") {
        result.push_str(prefix);
        let (key, suffix) = rest.split_once('}').context("unclosed MCP variable")?;
        text = suffix;
        if key == "workspaceFolder" {
            result.push_str(directory.to_str().context("workspace path is not UTF-8")?);
            continue;
        }
        let key = key.strip_prefix("env:").unwrap_or(key);
        let (name, fallback) = key
            .split_once(":-")
            .map_or((key, None), |(k, v)| (k, Some(v)));
        match (variable(name), fallback) {
            (Ok(value), _) => result.push_str(&value),
            (Err(_), Some(default)) => result.push_str(default),
            (Err(e), None) => return Err(e),
        }
    }
    result.push_str(text);
    Ok(result)
}

pub(super) fn endpoint(url: &str, authenticated: bool) -> Result<Url> {
    let parsed = Url::parse(url).context("invalid MCP URL")?;
    ensure!(
        matches!(parsed.scheme(), "https" | "http")
            && parsed.has_host()
            && parsed.username().is_empty()
            && parsed.password().is_none()
            && parsed.fragment().is_none(),
        "expected an HTTP(S) URL without user info or fragment"
    );
    let loopback = match parsed.host() {
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        Some(url::Host::Domain("localhost")) => true,
        _ => false,
    };
    ensure!(
        !authenticated || parsed.scheme() == "https" || loopback,
        "MCP credentials require HTTPS or loopback HTTP"
    );
    Ok(parsed)
}

impl Server {
    pub fn has_authorization(&self) -> bool {
        self.bearer_token_env_var.is_some()
            || self
                .headers
                .keys()
                .any(|k| k.eq_ignore_ascii_case("authorization"))
    }

    fn validate_url(&self) -> Result<()> {
        if let Some(url) = &self.url {
            endpoint(url, self.has_authorization() || self.oauth.is_some())?;
        }
        Ok(())
    }

    pub fn transport(&self) -> Result<&'static str> {
        match (&self.command, &self.url, self.kind.as_deref()) {
            (Some(cmd), None, None | Some("stdio")) if !cmd.is_empty() => {
                ensure!(
                    self.headers.is_empty()
                        && self.bearer_token_env_var.is_none()
                        && self.oauth.is_none(),
                    "stdio does not accept HTTP settings"
                );
                Ok("stdio")
            }
            (None, Some(_), None | Some("http" | "streamable-http" | "streamableHttp")) => {
                ensure!(
                    self.args.is_empty() && self.env.is_empty() && self.cwd.is_none(),
                    "HTTP does not accept command settings"
                );
                ensure!(
                    self.headers
                        .keys()
                        .filter(|k| k.eq_ignore_ascii_case("authorization"))
                        .count()
                        + usize::from(self.bearer_token_env_var.is_some())
                        + usize::from(self.oauth.is_some())
                        <= 1,
                    "choose one HTTP authorization method"
                );
                if let Some(oauth) = &self.oauth {
                    ensure!(
                        oauth.client_secret_env.is_none()
                            || (oauth.client_id.as_ref().is_some_and(|id| !id.is_empty())
                                && oauth.issuer.is_some()),
                        "client secret requires --client-id and --issuer (oauth.clientId and oauth.issuer)"
                    );
                    if let Some(issuer) = &oauth.issuer {
                        ensure!(
                            endpoint(issuer, true)?.query().is_none(),
                            "OAuth issuer must not contain a query"
                        );
                    }
                }
                Ok("http")
            }
            _ => bail!("expected a stdio command or Streamable HTTP URL"),
        }
    }

    pub fn disabled(&self) -> bool {
        self.disabled == Some(true) || self.enabled == Some(false)
    }

    fn new(options: &Options, args: &[String]) -> Result<Self> {
        let mut s = Server {
            kind: options.transport.clone(),
            ..Self::default()
        };
        if let Some(url) = &options.url {
            ensure!(args.is_empty(), "choose a command or --url");
            s.url = Some(url.clone());
        } else if let [url] = args
            && (options.transport.as_deref() == Some("http")
                || url.starts_with("http://")
                || url.starts_with("https://"))
        {
            s.url = Some(url.clone());
        } else if let [command, args @ ..] = args {
            s.command = Some(command.clone());
            s.args = args.to_vec();
        }
        for pair in &options.env {
            let (name, value) = pair.split_once('=').context("use --env KEY=VALUE")?;
            ensure!(!name.is_empty(), "missing environment variable name");
            s.env.insert(name.into(), value.into());
        }
        for pair in &options.header {
            let (name, value) = pair.split_once(':').context("use --header 'Name: Value'")?;
            reqwest::header::HeaderName::from_bytes(name.as_bytes())?;
            s.headers.insert(name.into(), value.trim().into());
        }
        s.bearer_token_env_var = options.bearer.clone();
        if options.client_id.is_some()
            || options.issuer.is_some()
            || options.client_secret_env.is_some()
            || !options.scopes.is_empty()
            || options.callback_port.is_some()
        {
            s.oauth = Some(OAuth {
                issuer: options.issuer.clone(),
                client_id: options.client_id.clone(),
                client_secret_env: options.client_secret_env.clone(),
                scopes: options.scopes.clone(),
                callback_port: options.callback_port,
            });
        }
        s.kind = Some(s.transport()?.to_owned());
        s.validate_url()?;
        Ok(s)
    }
}

pub(super) struct Entry {
    pub name: String,
    pub path: PathBuf,
    pub project: bool,
    pub directory: PathBuf,
    pub state: PathBuf,
    pub id: String,
    raw: Value,
}

pub(super) fn hash(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(digest(&SHA256, bytes))
}

impl Entry {
    fn new(
        cfg: &Config,
        path: &Path,
        project: bool,
        directory: &Path,
        name: &str,
        raw: Value,
    ) -> Result<Self> {
        let source = hash(path.as_os_str().as_encoded_bytes());
        let key = hash(&serde_json::to_vec(&(source, project, name))?);
        let id = hash(&serde_json::to_vec(&(&key, &raw))?);
        Ok(Self {
            name: name.into(),
            path: path.into(),
            project,
            directory: directory.into(),
            state: cfg.root.join("mcp-state").join(key),
            id,
            raw,
        })
    }

    pub(super) fn parse(&self) -> Result<Server> {
        serde_json::from_value(self.raw.clone())
            .map_err(|_| anyhow::anyhow!("invalid server {} in {}", self.name, self.path.display()))
    }

    pub fn trusted(&self) -> Result<bool> {
        Ok(
            !self.project
                || store::read(&self.state.join("approved"))?.as_deref() == Some(&self.id),
        )
    }

    pub fn resolve(&self) -> Result<Server> {
        ensure!(
            self.trusted()?,
            "review {} then run tny mcp trust {}",
            self.path.display(),
            super::shell_name(&self.name)
        );
        let mut server = self.parse()?;
        ensure!(!server.disabled(), "server disabled");
        server.transport()?;
        for field in server
            .command
            .iter_mut()
            .chain(&mut server.args)
            .chain(server.env.values_mut())
            .chain(&mut server.cwd)
            .chain(&mut server.url)
            .chain(server.headers.values_mut())
        {
            *field = expand(field, &self.directory)?;
        }
        server.validate_url()?;
        Ok(server)
    }

    pub fn credentials(&self) -> PathBuf {
        self.state.join("credentials.json")
    }

    pub fn lock(&self) -> Result<File> {
        let file = store::private(&self.state.join("lock"))?;
        file.try_lock()
            .context("MCP server configuration is busy")?;
        Ok(file)
    }

    pub fn authorize(&self, approve: bool) -> Result<()> {
        ensure!(self.project, "approval is only for project servers");
        if approve {
            self.parse()?.transport()?;
            store::publish(&self.state.join("approved"), &self.id)
        } else {
            forget(&self.state.join("approved"))?;
            forget(&self.credentials())
        }
    }
}

pub(super) fn forget(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        r => Ok(r?),
    }
}

fn project_root(cfg: &Config) -> &Path {
    for dir in cfg.cwd.ancestors() {
        if dir == cfg.home || dir.parent().is_none() {
            break;
        }
        if dir.join(".git").exists() || PROJECT.iter().any(|p| dir.join(p).is_file()) {
            return dir;
        }
    }
    &cfg.cwd
}

const PROJECT: &[&str] = &[
    ".mcp.json",
    "mcp.json",
    ".tny/mcp.json",
    "config/mcp.json",
    ".vscode/mcp.json",
    ".cursor/mcp.json",
];

fn user_files(cfg: &Config) -> Vec<PathBuf> {
    let dir = env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| cfg.home.join(".config"));
    vec![
        dir.join("tny/mcp.json"),
        cfg.root.join("mcp.json"),
        cfg.root.join("config/mcp.json"),
        dir.join("mcp.json"),
    ]
}

fn read(path: &Path) -> Result<Option<(Value, &'static str)>> {
    if !path.is_file() {
        return Ok(None);
    }
    ensure!(
        fs::metadata(path)?.len() <= 1 << 20,
        "MCP file exceeds 1 MiB"
    );
    let doc: Value = serde_json::from_str(&fs::read_to_string(path)?)
        .with_context(|| format!("invalid JSON in {}", path.display()))?;
    let field = if doc.get("mcpServers").is_some() {
        "mcpServers"
    } else {
        "servers"
    };
    ensure!(
        doc[field].is_object(),
        "expected mcpServers or servers in {}",
        path.display()
    );
    Ok(Some((doc, field)))
}

pub(super) fn catalog(cfg: &Config, scope: Option<bool>) -> Result<BTreeMap<String, Entry>> {
    ensure!(
        cfg.remote.is_none(),
        "MCP client requires a local workspace"
    );
    let mut result = BTreeMap::new();
    let root = project_root(cfg);
    let user = user_files(cfg);
    let files = PROJECT
        .iter()
        .map(|p| root.join(p))
        .filter(|p| !user.contains(p))
        .map(|p| (p, true))
        .chain(user.iter().cloned().map(|p| (p, false)));
    for (path, project) in files {
        if scope.is_some_and(|s| s != project) {
            continue;
        }
        if let Some((doc, key)) = read(&path)? {
            for (name, raw) in doc[key].as_object().unwrap() {
                if result.contains_key(name) {
                    continue;
                }
                let entry = Entry::new(
                    cfg,
                    &path,
                    project,
                    if project { root } else { &cfg.cwd },
                    name,
                    raw.clone(),
                )?;
                result.insert(name.clone(), entry);
            }
        }
    }
    Ok(result)
}

pub(super) fn list(cfg: &Config, scope: Option<bool>, json: bool) -> Result<String> {
    #[derive(Serialize)]
    struct Summary {
        name: String,
        transport: &'static str,
        status: &'static str,
        source: PathBuf,
        scope: &'static str,
    }

    let mut rows = vec![];
    for entry in catalog(cfg, scope)?.into_values() {
        let parsed = entry.parse();
        let kind = parsed
            .as_ref()
            .ok()
            .and_then(|s| s.transport().ok())
            .unwrap_or("unsupported");
        let status = if kind == "unsupported" {
            "invalid"
        } else if parsed.is_ok_and(|s| s.disabled()) {
            "disabled"
        } else if !entry.trusted()? {
            "needs trust"
        } else {
            "configured"
        };
        rows.push(Summary {
            name: entry.name,
            transport: kind,
            status,
            source: entry.path,
            scope: if entry.project { "project" } else { "user" },
        });
    }
    if json {
        return Ok(serde_json::to_string(&rows)?);
    }
    if rows.is_empty() {
        return Ok("No MCP servers. Use tny mcp add NAME -- COMMAND ...".into());
    }
    Ok(rows
        .iter()
        .map(|row| {
            format!(
                "{}  {}  {}  {}",
                tny_ui::single(&row.name),
                row.transport,
                row.status,
                tny_ui::single(&row.source.to_string_lossy())
            )
        })
        .collect::<Vec<_>>()
        .join("\n"))
}

pub(super) fn edit(
    cfg: &Config,
    scope: Option<bool>,
    name: &str,
    add: Option<(&Options, &[String])>,
) -> Result<String> {
    let lock = store::private(&cfg.root.join("mcp-config.lock"))?;
    lock.try_lock().context("MCP configuration is busy")?;
    let project = scope == Some(true);
    let directory = project_root(cfg);
    let selected = if add.is_some() { Some(project) } else { scope };
    let found = catalog(cfg, selected)?.remove(name);
    let path = if let Some(entry) = &found {
        ensure!(
            add.is_none(),
            "server already exists in {}",
            entry.path.display()
        );
        entry.path.clone()
    } else {
        ensure!(add.is_some(), "unknown MCP server {name}");
        let user = user_files(cfg);
        if project {
            PROJECT
                .iter()
                .map(|p| directory.join(p))
                .find(|p| p.is_file() && !user.contains(p))
                .unwrap_or_else(|| directory.join(".mcp.json"))
        } else {
            user[0].clone()
        }
    };
    ensure!(
        !path.is_symlink() && !path.parent().unwrap().is_symlink(),
        "refusing to edit linked MCP configuration"
    );
    let (mut doc, key) = read(&path)?.unwrap_or_else(|| (json!({"mcpServers":{}}), "mcpServers"));
    let servers = doc[key].as_object_mut().unwrap();
    let action = if let Some((options, args)) = add {
        let raw = serde_json::to_value(Server::new(options, args)?)?;
        let entry = Entry::new(cfg, &path, project, directory, name, raw.clone())?;
        ensure!(
            servers.insert(name.into(), raw).is_none(),
            "server already exists"
        );
        let _guard = entry.lock()?;
        let bytes = serde_json::to_vec_pretty(&doc)?;
        ensure!(bytes.len() <= 1 << 20, "MCP file exceeds 1 MiB");
        store::publish(&path, bytes)?;
        if project {
            entry.authorize(true)?;
        }
        "added"
    } else {
        let entry = found.context("unknown server")?;
        let _guard = entry.lock()?;
        ensure!(
            servers.remove(name).as_ref() == Some(&entry.raw),
            "server changed during removal"
        );
        let bytes = serde_json::to_vec_pretty(&doc)?;
        let bytes = if bytes.len() > 1 << 20 {
            serde_json::to_vec(&doc)?
        } else {
            bytes
        };
        forget(&entry.credentials())?;
        forget(&entry.state.join("approved"))?;
        store::publish(&path, bytes)?;
        "removed"
    };
    Ok(format!("{action} {name} · {}", path.display()))
}
