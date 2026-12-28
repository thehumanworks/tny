//! Browser flow and per-definition credentials. The SDK owns discovery,
//! PKCE, resource indicators, issuer checks, code exchange and token rotation.
use super::{
    Options,
    config::{Entry, Server, endpoint, hash, variable},
};
use crate::{
    auth,
    input::{Input, Mode},
};
use anyhow::{Context, Result, anyhow, ensure};
use oauth2::TokenResponse;
use rmcp::transport::auth::{
    AuthError, AuthorizationManager, AuthorizationRequest, AuthorizationSession, CredentialStore,
    OAuthClientConfig, StoredCredentials,
};
use serde::{Deserialize, Serialize};
use std::{
    io::{self, Write},
    path::PathBuf,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tny_kernel::store;
use tokio::{net::TcpListener, time::timeout};
use url::Url;

#[derive(Serialize, Deserialize)]
struct Saved {
    binding: String,
    endpoint: String,
    credentials: StoredCredentials,
}

// Entry::lock serializes login, logout, refresh and removal across processes.
// Include the expanded URL so changing an environment variable cannot redirect
// a saved bearer credential. Never save the URL's query parameters.
struct FileStore {
    path: PathBuf,
    binding: String,
    endpoint: String,
}

impl FileStore {
    fn new(entry: &Entry, url: &str) -> Self {
        Self {
            path: entry.credentials(),
            binding: hash(format!("{}\n{url}", entry.id).as_bytes()),
            endpoint: String::new(),
        }
    }

    fn read(&self) -> Result<Option<Saved>> {
        let Some(data) = store::read(&self.path)? else {
            return Ok(None);
        };
        let saved: Saved = serde_json::from_str(&data)
            .map_err(|_| anyhow!("invalid saved MCP credentials. Log in again"))?;
        Ok((saved.binding == self.binding).then_some(saved))
    }
}

#[async_trait::async_trait]
impl CredentialStore for FileStore {
    async fn load(&self) -> Result<Option<StoredCredentials>, AuthError> {
        self.read()
            .map(|s| s.map(|s| s.credentials))
            .map_err(|_| AuthError::CredentialStoreError("cannot read credentials".into()))
    }

    async fn save(&self, credentials: StoredCredentials) -> Result<(), AuthError> {
        let saved = Saved {
            binding: self.binding.clone(),
            endpoint: self.endpoint.clone(),
            credentials,
        };
        let bytes = serde_json::to_vec(&saved)
            .map_err(|_| AuthError::CredentialStoreError("invalid credentials".into()))?;
        store::publish(&self.path, bytes)
            .map_err(|_| AuthError::CredentialStoreError("cannot save credentials".into()))
    }

    async fn clear(&self) -> Result<(), AuthError> {
        super::forget(&self.path)
            .map_err(|_| AuthError::CredentialStoreError("cannot clear credentials".into()))
    }
}

async fn discover(server: &Server, store: &mut FileStore) -> Result<AuthorizationManager> {
    let url = server.url.as_deref().context("missing MCP endpoint")?;
    endpoint(url, true)?;
    let mut manager = AuthorizationManager::new(url)
        .await
        .map_err(|_| anyhow!("cannot create OAuth client"))?;
    // Pin before discovery and before reading a confidential client's secret.
    // The resource server cannot choose which issuer receives that secret.
    if let Some(issuer) = server.oauth.as_ref().and_then(|o| o.issuer.as_deref()) {
        manager.set_expected_issuer(issuer)?;
    }
    let challenge = super::connection::challenge(server).await?;
    let metadata = manager
        .resolve_metadata_from_challenge(challenge.as_deref())
        .await
        .map_err(|_| {
            anyhow!("OAuth discovery failed. Check the MCP URL, resource and issuer metadata")
        })?
        .metadata;
    ensure!(
        metadata
            .code_challenge_methods_supported
            .as_ref()
            .is_some_and(|methods| methods.iter().any(|s| s == "S256")),
        "OAuth issuer must advertise S256 PKCE"
    );
    store.endpoint = hash(metadata.token_endpoint.as_bytes());
    manager.set_metadata(metadata);
    Ok(manager)
}

pub(super) async fn login(entry: &Entry, options: &Options, no_browser: bool) -> Result<()> {
    let server = entry.resolve()?;
    let url = server
        .url
        .as_deref()
        .context("login requires an HTTP server")?;
    ensure!(
        !server.has_authorization(),
        "remove static authorization before OAuth login"
    );
    let port = options
        .callback_port
        .or_else(|| server.oauth.as_ref().and_then(|o| o.callback_port))
        .unwrap_or(0);
    let listener = TcpListener::bind(("127.0.0.1", port)).await?;
    let callback = format!("http://{}/auth/callback", listener.local_addr()?);
    let mut store = FileStore::new(entry, url);
    let mut manager = timeout(Duration::from_secs(30), discover(&server, &mut store))
        .await
        .context("OAuth discovery timed out")??;
    manager.set_credential_store(store);
    let oauth = server.oauth.unwrap_or_default();
    let mut request = AuthorizationRequest::new(&callback)
        .with_client_name("Tiny")
        .with_initial_scope_selection();
    if let Some(id) = oauth.client_id {
        request = request.with_preregistered_client(id);
    }
    if let Some(name) = oauth.client_secret_env {
        request = request.with_client_secret(variable(&name)?);
    }
    let scopes = if options.scopes.is_empty() {
        oauth.scopes
    } else {
        options.scopes.clone()
    };
    if !scopes.is_empty() {
        request = request.with_scopes(scopes);
    }
    let session = timeout(
        Duration::from_secs(30),
        AuthorizationSession::new(manager, request),
    )
    .await
    .context("OAuth registration timed out")?
    .map_err(|_| anyhow!("OAuth setup failed. Check client registration, scopes and callback port, or configure a pre-registered client ID"))?;
    let authorize = Url::parse(session.get_authorization_url())?;
    let state = authorize
        .query_pairs()
        .find(|(k, _)| k == "state")
        .context("OAuth state missing")?
        .1;
    let mut input = Input::new()?;
    let hidden = input.tty.then(|| Mode::enter(false)).transpose()?;
    println!("Authorize {} in your browser\n{authorize}", entry.name);
    if input.tty {
        println!("You can paste the full callback URL here. Input is hidden.");
    }
    io::stdout().flush()?;
    if !no_browser {
        auth::open_browser(&authorize);
    }
    let params = timeout(
        Duration::from_secs(300),
        auth::wait(listener, &mut input, &callback, &state, false, false),
    )
    .await
    .context("MCP login timed out")??
    .context("MCP login cancelled")?;
    drop(hidden);
    ensure!(!params.contains_key("error"), "MCP authorization denied");
    let code = params.get("code").context("authorization code missing")?;
    timeout(
        Duration::from_secs(30),
        session.handle_callback_with_issuer(code, &state, params.get("iss").map(String::as_str)),
    )
    .await
    .context("OAuth exchange timed out")?
    .map_err(|_| {
        anyhow!("OAuth exchange failed. Check the issuer, callback and client credentials")
    })?;
    Ok(())
}

pub(super) async fn token(entry: &Entry, server: &Server) -> Result<Option<String>> {
    let url = server.url.as_deref().context("missing MCP endpoint")?;
    let mut store = FileStore::new(entry, url);
    let login = || {
        anyhow!(
            "authorization required. Run tny mcp login {}",
            super::shell_name(&entry.name)
        )
    };
    if !store.path.exists() && server.oauth.is_none() {
        return Ok(None);
    }
    let _guard = entry.lock()?;
    let saved = store.read()?.ok_or_else(login)?;
    let credentials = saved.credentials;
    let token = credentials.token_response.as_ref().ok_or_else(login)?;
    let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
    let expired = token.expires_in().is_some_and(|ttl| {
        let age = now.saturating_sub(credentials.token_received_at.unwrap_or_default());
        ttl.as_secs().saturating_sub(age) < (ttl.as_secs() / 2).clamp(1, 30)
    });
    if !expired {
        return Ok(Some(token.access_token().secret().to_owned()));
    }
    let mut manager = discover(server, &mut store).await?;
    ensure!(
        store.endpoint == saved.endpoint,
        "OAuth token endpoint changed. Log in again"
    );
    manager.set_credential_store(store);
    let mut config = OAuthClientConfig::new(credentials.client_id, url);
    if let Some(name) = server
        .oauth
        .as_ref()
        .and_then(|o| o.client_secret_env.as_deref())
    {
        config = config.with_client_secret(variable(name)?);
    }
    manager.configure_client(config).map_err(|_| login())?;
    Ok(Some(manager.get_access_token().await.map_err(|_| login())?))
}

// Export actual trust, credential and connection identity decisions into TLC.
// Both definitions have the same file and name. Only the endpoint changes.
#[tokio::test]
async fn mcp_identity_observations() -> Result<()> {
    use super::{config::catalog, connection::session_key};
    use crate::config::{Args, Config};
    use clap::Parser;

    let home = std::env::temp_dir().join(format!("tny-mcp-{}", tny_kernel::journal::id()?));
    std::fs::create_dir(&home)?;
    let mut cfg = Config::new(&Args::try_parse_from(["tny"])?, home.clone())?;
    cfg.cwd = home.clone();
    let path = home.join(".mcp.json");
    let mut entries = Vec::new();
    for url in ["https://a.example/mcp", "https://b.example/mcp"] {
        store::publish(
            &path,
            serde_json::to_vec(&serde_json::json!({"mcpServers":{"same":{"url":url}}}))?,
        )?;
        let entry = catalog(&cfg, Some(true))?.remove("same").unwrap();
        assert!(!entry.trusted()?);
        entries.push(entry);
    }
    let mut approved = Vec::new();
    let mut bound = Vec::new();
    let mut keys = Vec::new();
    for (i, old) in entries.iter().enumerate() {
        let from = i + 1;
        old.authorize(true)?;
        let server = old.resolve()?;
        let saved = FileStore::new(old, server.url.as_deref().unwrap());
        saved
            .save(StoredCredentials::new("test".into(), None, vec![], None))
            .await?;
        for (j, new) in entries.iter().enumerate() {
            let to = j + 1;
            let pair = format!("<<{from},{to}>>");
            if new.trusted()? {
                approved.push(pair.clone());
            }
            let destination = FileStore::new(new, new.parse()?.url.as_deref().unwrap());
            if destination.read()?.is_some() {
                bound.push(pair);
            }
        }
        for (auth, token) in [(0, None), (from, Some("fixture"))] {
            keys.push((
                format!("<<{from},{auth}>>"),
                session_key(old, &server, token)?,
            ));
        }
    }
    std::fs::remove_dir_all(home)?;
    let mut reuse = Vec::new();
    for (a, left) in &keys {
        for (b, right) in &keys {
            if left == right {
                reuse.push(format!("<<{a},{b}>>"));
            }
        }
    }
    assert_eq!(approved, ["<<1,1>>", "<<2,2>>"]);
    assert_eq!(bound, approved);
    assert_eq!(reuse.len(), keys.len());
    if let Some(path) = std::env::var_os("TNY_MCP_TLA") {
        std::fs::write(
            path,
            format!(
                "---- MODULE RustMcp ----\nApprovedPairs == {{{}}}\nTokenPairs == {{{}}}\nReusePairs == {{{}}}\n====\n",
                approved.join(","),
                bound.join(","),
                reuse.join(",")
            ),
        )?;
    }
    Ok(())
}
