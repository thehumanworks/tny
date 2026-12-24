use crate::config::Http;
use crate::input::{Input, Mode};
use anyhow::{Context, Result, bail, ensure};
use aws_lc_rs::{
    digest,
    rand::{SecureRandom, SystemRandom},
    signature,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use serde_json::{Value as V, json};
use std::{
    collections::HashMap,
    env,
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use tny_kernel::store;
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
    time::timeout,
};
use url::Url;

pub const OPENAI: &str = "https://api.openai.com/v1";
const AUTH: &str = "https://auth.openai.com";
const DYNAMIC: &str = "dynamic_agent_client";
const DIRECT: &str = "chatgpt.tokens.use.direct";
const DENIED: &str = "3p_login_workspace_scope_denied";
const SCOPE: &str = "openid profile email offline_access resource.invoke chatgpt.tokens.use.direct";
type Params = HashMap<String, String>;

pub fn random<const N: usize>() -> Result<[u8; N]> {
    let mut b = [0; N];
    SystemRandom::new()
        .fill(&mut b)
        .map_err(|_| anyhow::anyhow!("system randomness unavailable"))?;
    Ok(b)
}
fn string<'a>(v: &'a V, key: &str) -> Result<&'a str> {
    v[key]
        .as_str()
        .filter(|s| !s.is_empty())
        .with_context(|| format!("missing {key} in ChatGPT response"))
}
fn plan(a: &V) -> bool {
    a["scopes"]
        .as_array()
        .is_some_and(|s| s.iter().any(|x| x == DIRECT))
}
fn without_tokens(a: &V) -> V {
    let mut a = a.clone();
    for field in [
        "id_token",
        "access_token",
        "refresh_token",
        "scopes",
        "saved_at",
        "expires_at",
        "expires_in",
        "plan_usage",
        "token_type",
    ] {
        if let Some(obj) = a.as_object_mut() {
            obj.remove(field);
        }
    }
    a
}

#[derive(Clone)]
pub struct Auth {
    pub endpoint: String,
    issuer: String,
    root: PathBuf,
    http: Http,
}
impl Auth {
    pub fn new(root: PathBuf, http: Http) -> Result<Self> {
        let issuer = env::var("TNY_OPENAI_OAUTH_ISSUER")
            .ok()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| AUTH.into());
        let (root, endpoint) = if issuer == AUTH {
            (root, OPENAI.into())
        } else {
            let port = issuer
                .strip_prefix("http://127.0.0.1:")
                .and_then(|s| s.parse::<u16>().ok())
                .filter(|p| *p > 0)
                .context("invalid OpenAI issuer")?;
            ensure!(
                issuer == format!("http://127.0.0.1:{port}"),
                "invalid OpenAI issuer"
            );
            (
                root.join(format!("loopback-{port}")),
                format!("{issuer}/v1"),
            )
        };
        Ok(Self {
            root,
            issuer,
            endpoint,
            http,
        })
    }
    fn selected(&self) -> Result<String> {
        Ok(store::read(&self.root.join("current"))?.unwrap_or_else(|| "default".into()))
    }
    fn path(&self, name: &str) -> Result<PathBuf> {
        store::name(name)?;
        Ok(self.root.join("accounts").join(format!("{name}.json")))
    }
    fn load(&self, path: &Path) -> Result<V> {
        let Some(data) = store::read(path)? else {
            return Ok(V::Null);
        };
        let a: V = serde_json::from_str(&data)?;
        ensure!(
            a["issuer"] == self.issuer && string(&a, "client_id")? != DYNAMIC,
            "invalid ChatGPT registration"
        );
        string(&a, "subject")?;
        Ok(a)
    }
    async fn lock(&self) -> Result<File> {
        let f = store::private(&self.root.join("lock"))?;
        tokio::task::spawn_blocking(move || {
            f.lock()?;
            Ok(f)
        })
        .await?
    }
    pub fn status(&self) -> Result<String> {
        let name = self.selected()?;
        let a = self.load(&self.path(&name)?)?;
        if a["access_token"].as_str().is_none() {
            return Ok("/login  Continue with ChatGPT".into());
        }
        Ok(format!(
            "ChatGPT ({name}){}",
            if plan(&a) {
                ""
            } else {
                "  plan access disabled"
            }
        ))
    }
    // Pin a specific registration for the turn. A switch in another window must
    // never redirect a running job's messages to another account.
    pub fn registration(&self) -> Result<Registration> {
        let path = self.path(&self.selected()?)?;
        let a = self.load(&path)?;
        ensure!(
            a["access_token"].is_string(),
            "run tny login or set OPENAI_API_KEY"
        );
        Ok(Registration {
            auth: self.clone(),
            path,
            client: string(&a, "client_id")?.into(),
        })
    }
    async fn identity(&self, id: &str, client: &str, nonce: Option<&str>) -> Result<V> {
        let (signed, sig) = id.rsplit_once('.').context("invalid ID token")?;
        let (header, payload) = signed.split_once('.').context("invalid ID token")?;
        let h: V = serde_json::from_slice(&B64.decode(header)?)?;
        ensure!(h["alg"] == "RS256", "unexpected ChatGPT signing algorithm");
        let kid = string(&h, "kid")?;
        let jwks: V = self
            .http
            .client()?
            .get(format!("{}/.well-known/jwks.json", self.issuer))
            .timeout(Duration::from_secs(20))
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        let k = jwks["keys"]
            .as_array()
            .and_then(|keys| {
                keys.iter().find(|k| {
                    k["kid"] == kid
                        && k["kty"] == "RSA"
                        && (k["use"].is_null() || k["use"] == "sig")
                        && (k["alg"].is_null() || k["alg"] == "RS256")
                })
            })
            .context("missing ChatGPT signing key")?;
        let key = signature::RsaPublicKeyComponents {
            n: B64.decode(string(k, "n")?)?,
            e: B64.decode(string(k, "e")?)?,
        };
        key.verify(
            &signature::RSA_PKCS1_2048_8192_SHA256,
            signed.as_bytes(),
            &B64.decode(sig)?,
        )
        .map_err(|_| anyhow::anyhow!("invalid ChatGPT signature"))?;
        let c: V = serde_json::from_slice(&B64.decode(payload)?)?;
        let aud = &c["aud"];
        ensure!(
            c["iss"] == self.issuer
                && (aud == client
                    || aud
                        .as_array()
                        .is_some_and(|a| a.iter().any(|v| v == client)))
                && c["exp"]
                    .as_i64()
                    .is_some_and(|exp| exp > OffsetDateTime::now_utc().unix_timestamp())
                && nonce.is_none_or(|s| c["nonce"] == s),
            "invalid ChatGPT identity"
        );
        string(&c, "sub")?;
        Ok(c)
    }

    async fn exchange(
        &self,
        path: &Path,
        mut a: V,
        fields: &[(&str, &str)],
        nonce: Option<&str>,
    ) -> Result<String> {
        let client = string(&a, "client_id")?.to_string();
        let mut form = fields.to_vec();
        form.extend([("client_id", client.as_str()), ("resource", OPENAI)]);
        let response = self
            .http
            .client()?
            .post(format!("{}/api/accounts/oauth/token", self.issuer))
            .form(&form)
            .timeout(Duration::from_secs(30))
            .send()
            .await?;
        let status = response.status();
        let t: V = response.json().await.context("invalid token response")?;
        if !status.is_success() {
            if nonce.is_none() && t["error"] == "invalid_grant" {
                store::publish(path, serde_json::to_vec(&without_tokens(&a))?)?;
            }
            bail!("ChatGPT token exchange failed ({status}). Run tny login.")
        }
        if nonce.is_some() || t["id_token"].is_string() {
            let claims = self
                .identity(string(&t, "id_token")?, &client, nonce)
                .await?;
            ensure!(
                a["subject"].is_null() || a["subject"] == claims["sub"],
                "Different ChatGPT account. Use tny login --new."
            );
            a["subject"] = claims["sub"].clone();
            if claims["email"].is_string() {
                a["email"] = claims["email"].clone()
            }
            a["id_token"] = t["id_token"].clone();
        }
        let access = string(&t, "access_token")?.to_owned();
        if nonce.is_some() || t["refresh_token"].is_string() {
            a["refresh_token"] = json!(string(&t, "refresh_token")?);
        }
        string(&a, "refresh_token")?;
        if nonce.is_some() || t["scope"].is_string() {
            a["scopes"] = json!(
                t["scope"]
                    .as_str()
                    .context("missing scopes")?
                    .split_whitespace()
                    .collect::<Vec<_>>()
            );
        }
        let ttl = t["expires_in"]
            .as_i64()
            .filter(|s| (1..=31536000).contains(s))
            .context("invalid token lifetime")?;
        ensure!(
            t["token_type"]
                .as_str()
                .unwrap_or("Bearer")
                .eq_ignore_ascii_case("bearer"),
            "invalid token type"
        );
        let now = OffsetDateTime::now_utc().replace_nanosecond(0)?;
        a["access_token"] = json!(access);
        a["token_type"] = json!("Bearer");
        a["saved_at"] = json!(now.format(&Rfc3339)?);
        a["expires_at"] = json!((now + time::Duration::seconds(ttl)).format(&Rfc3339)?);
        a["expires_in"] = json!(ttl);
        a["plan_usage"] = json!(plan(&a));
        store::publish(path, serde_json::to_vec(&a)?)?;
        ensure!(
            plan(&a),
            "ChatGPT plan access disabled. Run tny login to grant access."
        );
        Ok(access)
    }

    pub async fn logout(&self, forget: bool) -> Result<()> {
        let _lock = self.lock().await?;
        let path = self.path(&self.selected()?)?;
        let a = self.load(&path)?;
        if a.is_null() {
            return Ok(());
        }
        let mut revoked = true;
        if let Some(token) = a["refresh_token"].as_str() {
            revoked = if let Ok(client) = self.http.client() {
                client
                    .post(format!("{}/api/accounts/oauth/revoke", self.issuer))
                    .form(&[
                        ("token_type_hint", "refresh_token"),
                        ("token", token),
                        ("client_id", string(&a, "client_id")?),
                    ])
                    .timeout(Duration::from_secs(15))
                    .send()
                    .await
                    .is_ok_and(|r| r.status().is_success())
            } else {
                false
            };
        }
        if forget {
            fs::remove_file(path)?
        } else {
            store::publish(&path, serde_json::to_vec(&without_tokens(&a))?)?;
        }
        ensure!(
            revoked,
            "signed out locally. Revocation unconfirmed. Disconnect tny in ChatGPT settings."
        );
        Ok(())
    }
    async fn host(&self, previous: &V) -> Result<String> {
        let _lock = self.lock().await?;
        let path = self.root.join("host-id");
        let host = if let Some(id) = store::read(&path)? {
            id.trim().to_string()
        } else {
            let id = if let Some(id) = previous["ext_agent_host_id"].as_str() {
                id.to_owned()
            } else {
                let mut b = random::<16>()?;
                b[6] = b[6] & 15 | 64;
                b[8] = b[8] & 63 | 128;
                let id = format!("{:032x}", u128::from_be_bytes(b));
                format!(
                    "urn:uuid:{}-{}-{}-{}-{}",
                    &id[..8],
                    &id[8..12],
                    &id[12..16],
                    &id[16..20],
                    &id[20..]
                )
            };
            store::publish(&path, &id)?;
            id
        };
        ensure!(
            host.starts_with("urn:uuid:")
                && host.len() == 45
                && host[9..]
                    .bytes()
                    .all(|c| c.is_ascii_hexdigit() || c == b'-'),
            "invalid ChatGPT host ID"
        );
        Ok(host)
    }

    pub async fn login(
        &self,
        input: &mut Input,
        mut name: String,
        open: bool,
        device: bool,
    ) -> Result<()> {
        if name.is_empty() {
            let current = self.selected()?;
            if !self.path(&current)?.exists() {
                name = current
            } else if input.tty && open && !device {
                print!(
                    "Enter for a new ChatGPT account or workspace.\nTo reconnect, type a saved name (current: {current}) > "
                );
                io::stdout().flush()?;
                name = input.line().await?;
            }
        }
        loop {
            if matches!(name.as_str(), "" | "+" | "--new") {
                let mut n = 1;
                while self.path(&format!("account-{n}"))?.exists() {
                    n += 1
                }
                name = format!("account-{n}");
            }
            let path = self.path(&name)?;
            let prior = self.load(&path)?;
            let host = self.host(&prior).await?;
            let listener = match TcpListener::bind("127.0.0.1:1455").await {
                Ok(l) => l,
                Err(_) => TcpListener::bind("127.0.0.1:0").await?,
            };
            let uri = format!("http://{}/auth/callback", listener.local_addr()?);
            let state = B64.encode(random::<32>()?);
            let nonce = B64.encode(random::<32>()?);
            let verifier = B64.encode(random::<48>()?);
            let client = prior["client_id"].as_str();
            let mut url = Url::parse(&format!("{}/api/accounts/authorize", self.issuer))?;
            url.query_pairs_mut()
                .append_pair("response_type", "code")
                .append_pair("client_id", client.unwrap_or(DYNAMIC));
            if client.is_none() {
                url.query_pairs_mut().append_pair("agent_name_hint", "tny");
            } else if prior["plan_usage"] == false {
                url.query_pairs_mut().append_pair("prompt", "consent");
            }
            url.query_pairs_mut().extend_pairs([
                ("ext_agent_host_id", host.as_str()),
                ("redirect_uri", &uri),
                ("scope", SCOPE),
                ("resource", OPENAI),
                ("state", &state),
                ("nonce", &nonce),
                ("code_challenge_method", "S256"),
                (
                    "code_challenge",
                    &B64.encode(digest::digest(&digest::SHA256, verifier.as_bytes())),
                ),
            ]);
            let hidden = input.tty.then(|| Mode::enter(false)).transpose()?;
            println!(
                "Continue with ChatGPT\nChoose your account in the browser. For a passkey, enter its email there.\n{url}"
            );
            if input.tty || device {
                println!("Paste the full callback URL here and press Enter. Input is hidden.");
                if client.is_some() {
                    println!("Workspace denied in the browser? Type + here to start fresh.");
                }
            }
            io::stdout().flush()?;
            if open && !device && self.issuer == AUTH {
                let mut browser = crate::host::Host::Browser.command();
                if let Ok(mut child) = browser
                    .arg(url.as_str())
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
                {
                    tokio::spawn(async move {
                        let _ = child.wait().await;
                    });
                }
            }
            let params = timeout(
                Duration::from_secs(300),
                wait(listener, input, &uri, &state, device, client.is_some()),
            )
            .await
            .context("sign-in timed out")??;
            drop(hidden);
            let Some(params) = params else {
                name = "--new".into();
                continue;
            };
            if params.values().any(|v| v == DENIED) {
                bail!(
                    "ChatGPT denied workspace access ({DENIED}). Run tny login --new to choose a different workspace."
                );
            }
            ensure!(
                !params.contains_key("error") && !params.contains_key("error_code"),
                "ChatGPT authorization denied"
            );
            let code = params
                .get("code")
                .filter(|s| !s.is_empty())
                .context("missing authorization code")?;
            let issued = params.get("client_id").map(String::as_str);
            let client = client.or(issued).context("missing ChatGPT client ID")?;
            ensure!(
                !client.is_empty() && client != DYNAMIC && issued.is_none_or(|i| i == client),
                "mismatched ChatGPT client"
            );
            let _lock = self.lock().await?;
            ensure!(
                self.load(&path)? == prior,
                "Account changed during login. Try again."
            );
            let mut a = if prior.is_null() {
                json!({"version":1,"issuer":self.issuer,"ext_agent_host_id":host,"client_id":client})
            } else {
                prior
            };
            a["ext_agent_host_id"] = json!(host);
            self.exchange(
                &path,
                a,
                &[
                    ("grant_type", "authorization_code"),
                    ("code", code),
                    ("code_verifier", &verifier),
                    ("redirect_uri", &uri),
                ],
                Some(&nonce),
            )
            .await?;
            store::publish(&self.root.join("current"), &name)?;
            println!("Signed in with ChatGPT ({name})");
            return Ok(());
        }
    }
}

#[derive(Clone)]
pub struct Registration {
    auth: Auth,
    path: PathBuf,
    client: String,
}
// Tokens refresh in place. The saved account and its client identify it.
impl PartialEq for Registration {
    fn eq(&self, other: &Self) -> bool {
        self.path == other.path && self.client == other.client
    }
}
impl Registration {
    pub async fn token(&self) -> Result<String> {
        let _lock = self.auth.lock().await?;
        let a = self.auth.load(&self.path)?;
        ensure!(
            a["client_id"] == self.client && a["access_token"].is_string(),
            "ChatGPT login changed. Start a new turn."
        );
        ensure!(plan(&a), "run tny login to grant ChatGPT plan access");
        let expires = OffsetDateTime::parse(string(&a, "expires_at")?, &Rfc3339)?;
        if expires > OffsetDateTime::now_utc() + time::Duration::seconds(180) {
            return Ok(string(&a, "access_token")?.to_string());
        }
        let refresh = string(&a, "refresh_token")?.to_owned();
        self.auth
            .exchange(
                &self.path,
                a,
                &[("grant_type", "refresh_token"), ("refresh_token", &refresh)],
                None,
            )
            .await
    }
}

fn parse(url: &str, uri: &str, state: &str) -> Option<Params> {
    let query = url.strip_prefix(uri)?.strip_prefix('?')?;
    if query.contains('#')
        || query.match_indices('%').any(|(i, _)| {
            query
                .as_bytes()
                .get(i + 1..i + 3)
                .is_none_or(|s| !s.iter().all(u8::is_ascii_hexdigit))
        })
    {
        return None;
    }
    let mut map = Params::new();
    for (k, v) in url::form_urlencoded::parse(query.as_bytes()) {
        if map.insert(k.into_owned(), v.into_owned()).is_some() {
            return None;
        }
    }
    (map.get("state")? == state
        && ["code", "error", "error_code"]
            .iter()
            .any(|&s| map.contains_key(s)))
    .then_some(map)
}

async fn http_callback(stream: TcpStream, uri: &str, state: &str) -> Result<Option<Params>> {
    let mut input = BufReader::new(stream).take(16_384);
    let mut line = String::new();
    input.read_line(&mut line).await?;
    let mut words = line.split_ascii_whitespace();
    let params = words
        .next()
        .filter(|s| *s == "GET")
        .and_then(|_| words.next())
        .and_then(|path| {
            parse(
                &format!("{}{path}", uri.trim_end_matches("/auth/callback")),
                uri,
                state,
            )
        });
    loop {
        line.clear();
        if input.read_line(&mut line).await? == 0 || line.trim().is_empty() {
            break;
        }
    }
    let (code, msg) = if params.is_some() {
        ("200 OK", "Return to Tiny to finish signing in.")
    } else {
        ("400 Bad Request", "Invalid callback.")
    };
    let mut stream = input.into_inner().into_inner();
    let _=stream.write_all(format!("HTTP/1.1 {code}\r\nConnection: close\r\nContent-Type: text/plain\r\nCache-Control: no-store\r\nContent-Length: {}\r\n\r\n{msg}",msg.len()).as_bytes()).await;
    Ok(params)
}

async fn wait(
    listener: TcpListener,
    input: &mut Input,
    uri: &str,
    state: &str,
    device: bool,
    reconnect: bool,
) -> Result<Option<Params>> {
    let mut text = Vec::new();
    loop {
        tokio::select! {
            _=tokio::signal::ctrl_c()=>bail!("sign-in cancelled"),
            socket=listener.accept()=>{
                if let Ok(Ok(Some(p)))=timeout(Duration::from_secs(2),http_callback(socket?.0,uri,state)).await{return Ok(Some(p))}
            }
            c=input.byte(),if input.tty||device=>{
                match c{
                    None|Some(3|4)=>bail!("sign-in cancelled"),
                    Some(b'\n'|b'\r')=>{
                        let line=String::from_utf8_lossy(&text);
                        let line=line.trim();
                        if line=="+"&&reconnect{return Ok(None)}
                        if let Some(p)=parse(line,uri,state){return Ok(Some(p))}
                        if !line.is_empty(){println!("Invalid callback. Paste the complete address again.");}
                        text.clear();
                    }
                    Some(8|127)=>{text.pop();}
                    Some(c) if text.len()<16_384=>text.push(c),
                    _=>bail!("callback too long")
                }
            }
        }
    }
}
