//! Signing in to remote servers that ask for it, as the MCP authorization spec lays out:
//! the server's 401 names its protected-resource metadata, which names the authorization
//! server; Janus registers itself there (dynamic client registration), opens the sign-in
//! page in the browser with PKCE, takes the code on a loopback address, and keeps the
//! tokens in `mcp-auth.json` in the data folder, readable only by the user.
use crate::domain::settings::NetworkSettings;
use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashMap},
    path::PathBuf,
    sync::{Arc, LazyLock, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// How long the browser has to finish signing in.
const SIGN_IN_TIMEOUT: Duration = Duration::from_secs(300);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
/// The most an authorization server's JSON answer is read to.
const ANSWER_LIMIT: usize = 1 << 20;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Tokens {
    pub access_token: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh_token: Option<String>,
    /// When to refresh the access token, a little before it stops working, in seconds
    /// since 1970.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub renew_at: Option<u64>,
    pub token_endpoint: String,
    pub client_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_secret: Option<String>,
}

impl Tokens {
    /// Whether the access token is about to stop working.
    pub(crate) fn expiring(&self) -> bool {
        self.renew_at.is_some_and(|at| at <= now())
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

fn file() -> PathBuf {
    #[cfg(test)]
    return std::env::temp_dir().join(format!("janus-test-mcp-auth-{}.json", std::process::id()));
    #[cfg(not(test))]
    janus::paths::data_directory().join("mcp-auth.json")
}

/// The tokens of every server signed in to, by server address, as last read or written.
static SAVED: LazyLock<Mutex<Option<BTreeMap<String, Tokens>>>> = LazyLock::new(Mutex::default);

fn with_saved<T>(
    work: impl FnOnce(&mut BTreeMap<String, Tokens>) -> Result<T, String>,
) -> Result<T, String> {
    let mut saved = SAVED
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if saved.is_none() {
        *saved = Some(read_saved(&file())?);
    }
    work(saved.as_mut().expect("read above"))
}

/// The sign-ins saved in `path`; none when it does not exist yet.
fn read_saved(path: &std::path::Path) -> Result<BTreeMap<String, Tokens>, String> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes).unwrap_or_else(|_| {
            // Set aside rather than written over, so other servers' sign-ins are not lost.
            let _ = std::fs::rename(path, path.with_extension("json.unreadable"));
            BTreeMap::new()
        })),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
        // Read again next time, and never written over meanwhile: a file that a backup or
        // antivirus program holds for a moment has other servers' sign-ins in it.
        Err(error) => Err(tf!(
            "无法读取已保存的 MCP 登录信息：{error}",
            "Could not read the saved MCP sign-ins: {error}"
        )),
    }
}

/// The tokens kept for the server at `url`.
pub(crate) fn saved(url: &str) -> Option<Tokens> {
    with_saved(|saved| Ok(saved.get(url).cloned()))
        .ok()
        .flatten()
}

/// Keeps `tokens` for the server at `url`, or forgets them.
pub(crate) fn keep(url: &str, tokens: Option<&Tokens>) -> Result<(), String> {
    with_saved(|saved| {
        let mut next = saved.clone();
        match tokens {
            Some(tokens) => next.insert(url.to_owned(), tokens.clone()),
            None => next.remove(url),
        };
        commit(saved, next)
    })
}

/// Keeps `fresh` in place of `old` for the server at `url`, unless they were replaced or
/// forgotten meanwhile: signing in again or out wins over a refresh still under way.
fn replace(url: &str, old: &Tokens, fresh: &Tokens) -> Result<(), String> {
    with_saved(|saved| {
        if saved.get(url) != Some(old) {
            return Ok(());
        }
        // Kept even if it cannot be written: the old refresh token may be spent already.
        saved.insert(url.to_owned(), fresh.clone());
        write(saved)
    })
}

/// Writes `next` and only then takes it as what is kept: a sign-out that could not be
/// written does not look done until the app is next started, nor a sign-in look kept.
fn commit(
    saved: &mut BTreeMap<String, Tokens>,
    next: BTreeMap<String, Tokens>,
) -> Result<(), String> {
    write(&next)?;
    *saved = next;
    Ok(())
}

fn write(saved: &BTreeMap<String, Tokens>) -> Result<(), String> {
    let bytes = serde_json::to_vec_pretty(saved).map_err(|error| error.to_string())?;
    write_private(&file(), &bytes).map_err(|error| {
        tf!(
            "无法保存登录信息：{error}",
            "Could not save the sign-in: {error}"
        )
    })
}

/// One refresh at a time per server, so a refresh token a server hands out only once is
/// not spent twice.
static REFRESHING: LazyLock<Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>> =
    LazyLock::new(Default::default);
/// The access token whose refresh last failed, by server, and when: the requests that
/// waited on it do not each try again.
static REFUSED: LazyLock<Mutex<HashMap<String, (String, std::time::Instant)>>> =
    LazyLock::new(Default::default);
const REFRESH_PAUSE: Duration = Duration::from_secs(30);

/// The access token for the server at `url`, if signed in to it: refreshed first when it
/// is about to stop working, or when `failed`, the token a request was just turned away
/// with, is still the one kept. The same token back means no better one could be had.
pub(super) async fn token(
    url: &str,
    network: &NetworkSettings,
    failed: Option<&str>,
) -> Option<String> {
    let due = |tokens: &Tokens| {
        tokens.refresh_token.is_some()
            && (failed == Some(tokens.access_token.as_str()) || tokens.expiring())
    };
    let tokens = saved(url)?;
    if !due(&tokens) {
        return Some(tokens.access_token);
    }
    let lock = REFRESHING
        .lock()
        .unwrap()
        .entry(url.to_owned())
        .or_default()
        .clone();
    let _turn = lock.lock().await;
    // Another request may have refreshed it, or failed to, while this one waited.
    let tokens = saved(url)?;
    let refused =
        REFUSED.lock().unwrap().get(url).is_some_and(|(token, at)| {
            *token == tokens.access_token && at.elapsed() < REFRESH_PAUSE
        });
    if !due(&tokens) || refused {
        return Some(tokens.access_token);
    }
    match refresh(network, url, &tokens).await {
        Ok(fresh) => {
            REFUSED.lock().unwrap().remove(url);
            let _ = replace(url, &tokens, &fresh);
        }
        Err(_) => {
            REFUSED.lock().unwrap().insert(
                url.to_owned(),
                (tokens.access_token, std::time::Instant::now()),
            );
        }
    }
    saved(url).map(|tokens| tokens.access_token)
}

/// Writes `bytes` to `path` in one step, readable and writable by the user only.
fn write_private(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let partial = path.with_extension("json.partial");
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(&partial)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(&partial, path)
}

/// Where signing in to a server has got to, for the settings page.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum SignIn {
    /// Finding the server's sign-in page.
    Preparing,
    /// The sign-in page, for the interface to open in the browser.
    Open(String),
    /// Waiting for the browser; the page, to open it again.
    Waiting(String),
    Failed(String),
}

static SIGN_INS: LazyLock<Mutex<HashMap<String, SignIn>>> = LazyLock::new(Default::default);
/// Servers that answered that they need signing in to: what their `WWW-Authenticate` said.
static ASKED: LazyLock<Mutex<HashMap<String, String>>> = LazyLock::new(Default::default);

/// Notes that the server at `url` turned a request away for want of signing in.
pub(crate) fn asked(url: &str, challenge: &str) {
    ASKED
        .lock()
        .unwrap()
        .insert(url.to_owned(), challenge.to_owned());
}

/// Whether the server at `url` has asked to be signed in to.
pub(crate) fn asks_sign_in(url: &str) -> bool {
    ASKED.lock().unwrap().contains_key(url)
}

/// Where signing in to the server at `url` has got to, while it is under way or failed.
pub(crate) fn progress(url: &str) -> Option<SignIn> {
    SIGN_INS.lock().unwrap().get(url).cloned()
}

/// The sign-in page to open now, once: the browser is then waited for.
pub(crate) fn take_page(url: &str) -> Option<String> {
    let mut sign_ins = SIGN_INS.lock().unwrap();
    let entry = sign_ins.get_mut(url)?;
    let SignIn::Open(page) = entry.clone() else {
        return None;
    };
    *entry = SignIn::Waiting(page.clone());
    Some(page)
}

fn set(url: &str, state: Option<SignIn>) {
    let mut sign_ins = SIGN_INS.lock().unwrap();
    match state {
        Some(state) => sign_ins.insert(url.to_owned(), state),
        None => sign_ins.remove(url),
    };
}

/// Signs in to the server at `url` on a thread of its own; `progress` follows it. Once
/// signed in, the server is connected again with its tokens.
pub(crate) fn start(url: String, network: NetworkSettings) {
    if matches!(
        progress(&url),
        Some(SignIn::Preparing | SignIn::Open(_) | SignIn::Waiting(_))
    ) {
        return;
    }
    set(&url, Some(SignIn::Preparing));
    let address = url.clone();
    let spawned = std::thread::Builder::new()
        .name("mcp-sign-in".into())
        .spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build();
            let result = match runtime {
                Ok(runtime) => runtime.block_on(sign_in(&url, &network, |page| {
                    set(&url, Some(SignIn::Open(page)));
                })),
                Err(error) => Err(error.to_string()),
            };
            match result.and_then(|tokens| keep(&url, Some(&tokens))) {
                Ok(()) => {
                    ASKED.lock().unwrap().remove(&url);
                    super::reconnect(&url);
                    set(&url, None);
                }
                Err(error) => set(&url, Some(SignIn::Failed(error))),
            }
        });
    if let Err(error) = spawned {
        set(&address, Some(SignIn::Failed(error.to_string())));
    }
}

/// Forgets the tokens for the server at `url` and connects it again without them; the
/// settings page then offers to sign in again.
pub(crate) fn sign_out(url: &str) -> Result<(), String> {
    keep(url, None)?;
    asked(url, "");
    super::reconnect(url);
    Ok(())
}

/// Where a server sends people to sign in, and where codes become tokens.
struct Endpoints {
    authorization: String,
    token: String,
    registration: Option<String>,
    scope: Option<String>,
    /// The authorization server's issuer, when its metadata names it.
    issuer: Option<String>,
    /// Whether it says the browser comes back naming it (RFC 9207).
    names_issuer: bool,
}

/// Signs in to the server at `url`: `open` is given the page to show in the browser.
pub(super) async fn sign_in(
    url: &str,
    network: &NetworkSettings,
    open: impl FnOnce(String),
) -> Result<Tokens, String> {
    if !secure(url) {
        return Err(t!(
            "只能登录使用 https 的服务器（本机上的除外），否则令牌会以明文传输",
            "Janus signs in only to servers on https, or on this computer: a token sent over plain http can be read on the way"
        )
        .into());
    }
    let resource = resource_of(url);
    let challenge = ASKED.lock().unwrap().get(url).cloned();
    let endpoints = discover(network, url, challenge.as_deref()).await?;
    let Some(registration) = &endpoints.registration else {
        return Err(t!(
            "这个服务器不支持自动注册客户端，暂时无法登录；如果它提供访问令牌，可以填在 headers 的 Authorization 里",
            "This server does not let clients register themselves, so Janus cannot sign in; if it offers an access token, put it in headers as Authorization"
        )
        .into());
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|error| error.to_string())?;
    let port = listener
        .local_addr()
        .map_err(|error| error.to_string())?
        .port();
    let redirect = format!("http://127.0.0.1:{port}/callback");
    let registered = send(
        poster(network, registration)?
            .post(registration)
            .json(&json!({
                "client_name": "Janus",
                "redirect_uris": [redirect],
                "grant_types": ["authorization_code", "refresh_token"],
                "response_types": ["code"],
                "token_endpoint_auth_method": "none",
            })),
        t!("注册客户端", "Registering the client"),
    )
    .await?;
    let client_id = registered["client_id"]
        .as_str()
        .filter(|id| !id.is_empty())
        .ok_or(t!(
            "服务器没有返回客户端 ID",
            "The server gave no client ID"
        ))?
        .to_owned();
    let client_secret = registered["client_secret"].as_str().map(str::to_owned);
    let verifier = random_text(32)?;
    let state = random_text(16)?;
    let mut page = reqwest::Url::parse(&endpoints.authorization).map_err(|_| {
        t!(
            "服务器的登录地址无效",
            "The server's sign-in address is not valid"
        )
    })?;
    {
        let mut query = page.query_pairs_mut();
        query
            .append_pair("response_type", "code")
            .append_pair("client_id", &client_id)
            .append_pair("redirect_uri", &redirect)
            .append_pair("code_challenge", &challenge_of(&verifier))
            .append_pair("code_challenge_method", "S256")
            .append_pair("state", &state)
            .append_pair("resource", &resource);
        if let Some(scope) = &endpoints.scope {
            query.append_pair("scope", scope);
        }
    }
    open(page.to_string());
    let expected = Return {
        state,
        issuer: endpoints.issuer.clone(),
        names_issuer: endpoints.names_issuer,
    };
    let code = tokio::time::timeout(SIGN_IN_TIMEOUT, callback(&listener, &expected))
        .await
        .map_err(|_| {
            t!(
                "等待浏览器登录超时，请再试一次",
                "Timed out waiting for the browser; try again"
            )
        })??;
    let mut form = vec![
        ("grant_type", "authorization_code"),
        ("code", code.as_str()),
        ("redirect_uri", redirect.as_str()),
        ("client_id", client_id.as_str()),
        ("code_verifier", verifier.as_str()),
        ("resource", resource.as_str()),
    ];
    if let Some(secret) = &client_secret {
        form.push(("client_secret", secret));
    }
    let answer = send(
        poster(network, &endpoints.token)?
            .post(&endpoints.token)
            .form(&form),
        t!("换取令牌", "Getting the token"),
    )
    .await?;
    tokens(
        &answer,
        None,
        endpoints.token.clone(),
        client_id,
        client_secret,
    )
}

/// New tokens for the server at `url` from the refresh token.
async fn refresh(network: &NetworkSettings, url: &str, old: &Tokens) -> Result<Tokens, String> {
    let refresh_token = old
        .refresh_token
        .as_deref()
        .ok_or(t!("登录已过期", "The sign-in has expired"))?;
    let resource = resource_of(url);
    let mut form = vec![
        ("grant_type", "refresh_token"),
        ("refresh_token", refresh_token),
        ("client_id", old.client_id.as_str()),
        ("resource", resource.as_str()),
    ];
    if let Some(secret) = &old.client_secret {
        form.push(("client_secret", secret));
    }
    let answer = send(
        poster(network, &old.token_endpoint)?
            .post(&old.token_endpoint)
            .form(&form),
        t!("刷新令牌", "Refreshing the token"),
    )
    .await?;
    tokens(
        &answer,
        old.refresh_token.clone(),
        old.token_endpoint.clone(),
        old.client_id.clone(),
        old.client_secret.clone(),
    )
}

/// A client for posting codes and secrets to `url`: one that follows no redirect, which
/// could carry them to another site.
fn poster(network: &NetworkSettings, url: &str) -> Result<reqwest::Client, String> {
    super::http::client_following(network, url, reqwest::redirect::Policy::none())
}

/// Whether `url` is fit to send codes, secrets and tokens to: https, or plain http on this
/// computer. Anything else could be a page that runs a program, or be read on the way.
pub(super) fn secure(url: &str) -> bool {
    reqwest::Url::parse(url).is_ok_and(|url| {
        url.scheme() == "https" || (url.scheme() == "http" && super::http::loopback(&url))
    })
}

fn tokens(
    answer: &Value,
    refresh_token: Option<String>,
    token_endpoint: String,
    client_id: String,
    client_secret: Option<String>,
) -> Result<Tokens, String> {
    let access_token = answer["access_token"]
        .as_str()
        .filter(|token| !token.is_empty())
        .ok_or(t!(
            "服务器没有返回访问令牌",
            "The server gave no access token"
        ))?;
    Ok(Tokens {
        access_token: access_token.to_owned(),
        // A server may hand out a new refresh token each time, or keep the old one.
        refresh_token: answer["refresh_token"]
            .as_str()
            .map(str::to_owned)
            .or(refresh_token),
        // A minute early, or halfway for a token that lasts under two minutes.
        renew_at: answer["expires_in"]
            .as_u64()
            .map(|seconds| now().saturating_add(seconds - (seconds / 2).min(60))),
        token_endpoint,
        client_id,
        client_secret,
    })
}

/// Sends a request to an authorization server and reads its JSON answer.
async fn send(request: reqwest::RequestBuilder, step: &str) -> Result<Value, String> {
    let response = request
        .header(reqwest::header::ACCEPT, "application/json")
        .timeout(REQUEST_TIMEOUT)
        .send()
        .await
        .map_err(|_| {
            tf!(
                "{step}失败：无法连接服务器",
                "{step} failed: could not reach the server"
            )
        })?;
    let status = response.status();
    let body: Value = super::http::body_within(response, ANSWER_LIMIT)
        .await
        .and_then(|body| serde_json::from_slice(&body).ok())
        .unwrap_or(Value::Null);
    if !status.is_success() {
        let reason = body["error_description"]
            .as_str()
            .or(body["error"].as_str())
            .map(|reason| reason.chars().take(300).collect::<String>())
            .unwrap_or_else(|| format!("HTTP {}", status.as_u16()));
        return Err(tf!("{step}失败：{reason}", "{step} failed: {reason}"));
    }
    if !body.is_object() {
        return Err(tf!(
            "{step}失败：服务器的回应不是 JSON",
            "{step} failed: the server's answer is not JSON"
        ));
    }
    Ok(body)
}

/// A JSON object from `url`, if it has one and is reached securely.
async fn metadata(network: &NetworkSettings, url: &str) -> Option<Value> {
    if !secure(url) {
        return None;
    }
    let response = super::http::client(network, url)
        .ok()?
        .get(url)
        .header(reqwest::header::ACCEPT, "application/json")
        .timeout(REQUEST_TIMEOUT)
        .send()
        .await
        .ok()
        .filter(|response| response.status().is_success())?;
    let body = super::http::body_within(response, ANSWER_LIMIT).await?;
    serde_json::from_slice::<Value>(&body)
        .ok()
        .filter(Value::is_object)
}

/// The server's address as named to its authorization server (RFC 8707): without a user
/// name, password, query or fragment, which could carry secrets.
fn resource_of(url: &str) -> String {
    match reqwest::Url::parse(url) {
        Ok(mut parsed)
            if parsed.password().is_some()
                || !parsed.username().is_empty()
                || parsed.query().is_some()
                || parsed.fragment().is_some() =>
        {
            let _ = parsed.set_username("");
            let _ = parsed.set_password(None);
            parsed.set_query(None);
            parsed.set_fragment(None);
            parsed.to_string()
        }
        _ => url.to_owned(),
    }
}

/// Whether two issuers are the same, a trailing `/` aside.
fn same_issuer(one: &str, other: &str) -> bool {
    one.trim_end_matches('/') == other.trim_end_matches('/')
}

/// The scheme, host and port of `url`, and its path without a trailing `/`.
fn split(url: &str) -> Option<(String, String)> {
    let url = reqwest::Url::parse(url).ok()?;
    Some((
        url.origin().ascii_serialization(),
        url.path().trim_end_matches('/').to_owned(),
    ))
}

/// Finds the server's authorization server and its endpoints: from the protected-resource
/// metadata its 401 named or that sits at the well-known address, else (servers written
/// to the 2025-03-26 spec) the server's own origin.
async fn discover(
    network: &NetworkSettings,
    url: &str,
    challenge: Option<&str>,
) -> Result<Endpoints, String> {
    let (origin, path) =
        split(url).ok_or(t!("服务器地址无效", "The server address is not valid"))?;
    let mut places: Vec<String> = challenge
        .and_then(|challenge| parameter(challenge, "resource_metadata"))
        .filter(|place| secure(place))
        .into_iter()
        .collect();
    if !path.is_empty() {
        places.push(format!(
            "{origin}/.well-known/oauth-protected-resource{path}"
        ));
    }
    places.push(format!("{origin}/.well-known/oauth-protected-resource"));
    let mut resource = None;
    for place in places {
        if let Some(found) = metadata(network, &place).await {
            resource = Some(found);
            break;
        }
    }
    let named = resource
        .as_ref()
        .and_then(|resource| resource["authorization_servers"][0].as_str())
        .map(str::to_owned);
    if let Some(named) = named.as_deref().filter(|named| !secure(named)) {
        return Err(insecure(named));
    }
    let issuer = named.clone().unwrap_or_else(|| origin.clone());
    let scope = challenge
        .and_then(|challenge| parameter(challenge, "scope"))
        .or_else(|| {
            let scopes: Vec<&str> = resource.as_ref()?["scopes_supported"]
                .as_array()?
                .iter()
                .filter_map(Value::as_str)
                .collect();
            (!scopes.is_empty()).then(|| scopes.join(" "))
        });
    let (issuer_origin, issuer_path) =
        split(&issuer).ok_or(t!("服务器地址无效", "The server address is not valid"))?;
    let places = if issuer_path.is_empty() {
        vec![
            format!("{issuer_origin}/.well-known/oauth-authorization-server"),
            format!("{issuer_origin}/.well-known/openid-configuration"),
        ]
    } else {
        vec![
            format!("{issuer_origin}/.well-known/oauth-authorization-server{issuer_path}"),
            format!("{issuer_origin}/.well-known/openid-configuration{issuer_path}"),
            format!("{issuer_origin}{issuer_path}/.well-known/openid-configuration"),
        ]
    };
    // Why the last details found were not used, if they were for another issuer.
    let mut mismatch = None;
    for place in places {
        let Some(found) = metadata(network, &place).await else {
            continue;
        };
        let text = |key: &str| found[key].as_str().map(str::to_owned);
        // Metadata for another issuer than the one named is not to be used (RFC 8414):
        // it could send the sign-in, and its code, somewhere else. The next address
        // may still have the right one.
        if let Some(stated) = text("issuer")
            && named.is_some()
            && !same_issuer(&stated, &issuer)
        {
            mismatch = Some(tf!(
                "授权服务器的信息属于另一个签发者（{stated}），不是 {issuer}，所以没有使用",
                "The authorization server's details belong to another issuer ({stated}), not {issuer}, so they were not used"
            ));
            continue;
        }
        if let Some(methods) = found["code_challenge_methods_supported"].as_array()
            && !methods.iter().any(|method| method == "S256")
        {
            return Err(t!(
                "这个服务器不支持 PKCE（S256），无法安全登录",
                "This server does not support PKCE (S256), so Janus cannot sign in safely"
            )
            .into());
        }
        if let (Some(authorization), Some(token)) =
            (text("authorization_endpoint"), text("token_endpoint"))
        {
            return checked(Endpoints {
                authorization,
                token,
                registration: text("registration_endpoint"),
                scope,
                issuer: text("issuer"),
                names_issuer: found["authorization_response_iss_parameter_supported"] == true,
            });
        }
    }
    if resource.is_none() {
        return checked(Endpoints {
            authorization: format!("{origin}/authorize"),
            token: format!("{origin}/token"),
            registration: Some(format!("{origin}/register")),
            scope,
            issuer: None,
            names_issuer: false,
        });
    }
    Err(mismatch.unwrap_or_else(|| {
        t!(
            "找不到这个服务器的登录信息",
            "Could not find how to sign in to this server"
        )
        .into()
    }))
}

fn checked(endpoints: Endpoints) -> Result<Endpoints, String> {
    let addresses = [&endpoints.authorization, &endpoints.token]
        .into_iter()
        .chain(&endpoints.registration);
    for address in addresses {
        if !secure(address) {
            return Err(insecure(address));
        }
    }
    Ok(endpoints)
}

fn insecure(address: &str) -> String {
    tf!(
        "服务器的登录地址不安全（需要 https）：{address}",
        "The server's sign-in address is not secure (it needs https): {address}"
    )
}

/// The value of `name` in a `WWW-Authenticate` challenge such as
/// `Bearer resource_metadata="https://…", scope="read"`.
fn parameter(challenge: &str, name: &str) -> Option<String> {
    let lower = challenge.to_ascii_lowercase();
    let mut from = 0;
    while let Some(found) = lower[from..].find(&format!("{name}=")) {
        let at = from + found;
        from = at + name.len() + 1;
        let starts_word = lower[..at]
            .chars()
            .next_back()
            .is_none_or(|c| c == ' ' || c == ',');
        if !starts_word {
            continue;
        }
        let rest = &challenge[from..];
        let value = match rest.strip_prefix('"') {
            Some(quoted) => quoted.split('"').next().unwrap_or_default(),
            None => rest.split([',', ' ']).next().unwrap_or_default(),
        };
        return (!value.is_empty()).then(|| value.to_owned());
    }
    None
}

/// `bytes` random bytes, as URL-safe text.
fn random_text(bytes: usize) -> Result<String, String> {
    let mut buffer = vec![0; bytes];
    getrandom::getrandom(&mut buffer).map_err(|error| error.to_string())?;
    Ok(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(buffer))
}

/// The PKCE challenge for `verifier`: its SHA-256, URL-safe.
fn challenge_of(verifier: &str) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

/// What the browser coming back from signing in must bring.
#[derive(Clone)]
struct Return {
    state: String,
    /// The authorization server's issuer, which an `iss` it brings must be.
    issuer: Option<String>,
    /// Whether it must bring `iss`, the server having said it always does.
    names_issuer: bool,
}

/// Waits for the browser to come back with the code. Each connection is read on its own,
/// so one left open, by the browser or anything else, holds no other back.
async fn callback(listener: &tokio::net::TcpListener, expected: &Return) -> Result<String, String> {
    let (sender, mut outcomes) = tokio::sync::mpsc::channel(1);
    loop {
        tokio::select! {
            accepted = listener.accept() => match accepted {
                Ok((stream, _)) => {
                    tokio::spawn(come_back(stream, expected.clone(), sender.clone()));
                }
                // Out of connections, say: a moment before trying again.
                Err(_) => tokio::time::sleep(Duration::from_millis(100)).await,
            },
            Some(outcome) = outcomes.recv() => return outcome,
        }
    }
}

/// Answers one connection to the loopback address with a page that says how signing in
/// went; the code or the reason it failed goes to `outcomes`. Requests for anything else,
/// or from another sign-in, are turned away; one from another authorization server than
/// the one asked (RFC 9207) ends the sign-in.
async fn come_back(
    mut stream: tokio::net::TcpStream,
    expected: Return,
    outcomes: tokio::sync::mpsc::Sender<Result<String, String>>,
) {
    let mut request = Vec::new();
    let mut buffer = [0; 2048];
    let _ = tokio::time::timeout(Duration::from_secs(10), async {
        while !request.windows(4).any(|w| w == b"\r\n\r\n") && request.len() < 16 * 1024 {
            match stream.read(&mut buffer).await {
                Ok(count) if count > 0 => request.extend_from_slice(&buffer[..count]),
                _ => break,
            }
        }
    })
    .await;
    let request = String::from_utf8_lossy(&request);
    let target = request.split(' ').nth(1).unwrap_or_default();
    let query = target.strip_prefix("/callback?").unwrap_or_default();
    let pairs: HashMap<String, String> = url::form_urlencoded::parse(query.as_bytes())
        .into_owned()
        .collect();
    let from_elsewhere = match (pairs.get("iss"), &expected.issuer) {
        (Some(named), Some(issuer)) => !same_issuer(named, issuer),
        (None, Some(_)) => expected.names_issuer,
        (_, None) => false,
    };
    let outcome = if pairs.get("state") != Some(&expected.state) {
        None
    } else if from_elsewhere {
        Some(Err(t!(
            "登录回应不是来自这个服务器的授权服务器，已拒绝",
            "The sign-in came back from another authorization server than this server's, so it was turned away"
        )
        .to_owned()))
    } else if let Some(code) = pairs.get("code") {
        Some(Ok(code.clone()))
    } else {
        let reason = pairs
            .get("error_description")
            .or(pairs.get("error"))
            .cloned()
            .unwrap_or_default();
        Some(Err(tf!(
            "登录未完成：{reason}",
            "Sign-in did not finish: {reason}"
        )))
    };
    let (status, message) = match &outcome {
        Some(Ok(_)) => (
            "200 OK",
            t!(
                "已登录，可以回到 Janus 了。",
                "Signed in. You can go back to Janus."
            )
            .to_owned(),
        ),
        Some(Err(error)) => ("200 OK", error.clone()),
        None => ("404 Not Found", String::new()),
    };
    let body = format!(
        "<!doctype html><meta charset=\"utf-8\"><title>Janus</title><p style=\"font: 16px system-ui; margin: 3em\">{}</p>",
        message
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    );
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = tokio::time::timeout(Duration::from_secs(10), async {
        let _ = stream.write_all(response.as_bytes()).await;
        let _ = stream.shutdown().await;
    })
    .await;
    if let Some(outcome) = outcome {
        let _ = outcomes.send(outcome).await;
    }
}

#[cfg(test)]
mod tests;
