//! Streamable HTTP: every message is a POST, answered with JSON or with a stream of
//! server-sent events that may carry the server's own requests before the answer.
use super::{Outgoing, Shared, answer, oauth, outcome, stopped};
use crate::domain::settings::{NetworkSettings, ProxyMode, mcp::McpServer};
use janus::core::Lock;
use reqwest::{
    StatusCode,
    header::{
        ACCEPT, AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue, WWW_AUTHENTICATE,
    },
};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::sync::mpsc;

const SESSION: &str = "mcp-session-id";
const VERSION: &str = "mcp-protocol-version";

struct Endpoint {
    access: Access,
    root: PathBuf,
    shared: Arc<Shared>,
    session: Mutex<Option<String>>,
    version: Mutex<Option<String>>,
    /// What Janus introduced itself with, to do so again when the server forgets the session.
    introduction: Mutex<Option<Value>>,
    /// Held while a new session is opened, so calls that found the old one gone open one.
    reopening: tokio::sync::Mutex<()>,
    /// Answers to the server's own requests that may be on their way at once.
    replies: Arc<tokio::sync::Semaphore>,
    /// Whether the server turned the introduction away as one on the older transport
    /// does: it has no POST at its address, only a GET.
    older: AtomicBool,
}

/// How many answers to a server's own requests may be on their way at once, each for
/// `QUIET_WAIT` at most; past that a request is not answered.
const REPLIES: usize = 64;

/// Why a message was not taken.
struct Refused {
    error: String,
    /// The session it carried, when the server no longer knows it.
    gone: Option<String>,
    /// The status the server answered with, if it answered.
    status: Option<StatusCode>,
}

/// How `serve` ended: for good, or handing the server on to the older transport.
pub(super) enum Served {
    Ended(String),
    /// To be tried on the older transport, with why this one would not do.
    Older(
        mpsc::UnboundedReceiver<Outgoing>,
        mpsc::UnboundedSender<Outgoing>,
        String,
    ),
}

/// What requests to a remote server carry: the configured headers and, unless they bring
/// their own credentials, the access token from signing in. The token is read from where
/// it is kept for every request, so a refresh, a new sign-in or a sign-out reaches every
/// connection to the server at once.
pub(super) struct Access {
    pub(super) client: reqwest::Client,
    pub(super) url: String,
    network: NetworkSettings,
    headers: HeaderMap,
}

impl Access {
    pub(super) fn new(config: &McpServer, network: &NetworkSettings) -> Result<Self, String> {
        let mut headers = HeaderMap::new();
        for (key, value) in &config.headers {
            let name = HeaderName::from_bytes(key.as_bytes())
                .map_err(|_| tf!("请求头 {key} 无效", "The header {key} is not valid"))?;
            let mut value = HeaderValue::from_str(value)
                .map_err(|_| tf!("请求头 {key} 无效", "The header {key} is not valid"))?;
            value.set_sensitive(true);
            headers.insert(name, value);
        }
        Ok(Self {
            client: client(network, &config.url)?,
            url: config.url.clone(),
            network: network.clone(),
            headers,
        })
    }

    /// Whether requests carry the token from signing in: not when the headers bring their
    /// own credentials, nor to a server on plain http elsewhere, where it could be read.
    fn signs_in(&self) -> bool {
        !self.headers.contains_key(AUTHORIZATION) && oauth::secure(&self.url)
    }

    fn with_token(&self, token: Option<&str>) -> HeaderMap {
        let mut headers = self.headers.clone();
        if let Some(Ok(mut value)) =
            token.map(|token| HeaderValue::from_str(&format!("Bearer {token}")))
        {
            value.set_sensitive(true);
            headers.insert(AUTHORIZATION, value);
        }
        headers
    }

    /// The headers as they stand, without refreshing anything: for saying goodbye.
    pub(super) fn current(&self) -> HeaderMap {
        let token = self.signs_in().then(|| oauth::saved(&self.url)).flatten();
        self.with_token(token.as_ref().map(|tokens| tokens.access_token.as_str()))
    }

    /// Sends the request `build` makes with these headers. A server that turns it away
    /// for want of signing in gets it once more if a fresh token can be had; one that
    /// still does is noted as asking to be signed in to, which the settings page offers.
    pub(super) async fn send(
        &self,
        build: impl Fn(HeaderMap) -> reqwest::RequestBuilder,
    ) -> Result<reqwest::Response, String> {
        let token = match self.signs_in() {
            true => oauth::token(&self.url, &self.network, None).await,
            false => None,
        };
        let mut response = build(self.with_token(token.as_deref()))
            .send()
            .await
            .map_err(|error| describe(&error))?;
        if response.status() == StatusCode::UNAUTHORIZED
            && response.headers().contains_key(WWW_AUTHENTICATE)
            && !self.headers.contains_key(AUTHORIZATION)
            && !oauth::secure(&self.url)
        {
            return Err(t!(
                "服务器要求登录，但它的地址是不加密的 http：Janus 只在 https（或本机）服务器上登录，以免令牌被人截获；请改用它的 https 地址，或在 headers 里填写 Authorization",
                "The server requires sign-in, but its address uses unencrypted http: Janus signs in only over https (or on this computer), so tokens cannot be read on the way. Use its https address, or put Authorization in headers"
            )
            .into());
        }
        if response.status() != StatusCode::UNAUTHORIZED || !self.signs_in() {
            return Ok(response);
        }
        let mut sent = token;
        if let Some(used) = &sent {
            let fresh = oauth::token(&self.url, &self.network, Some(used)).await;
            if fresh.as_ref().is_some_and(|fresh| fresh != used) {
                response = build(self.with_token(fresh.as_deref()))
                    .send()
                    .await
                    .map_err(|error| describe(&error))?;
                if response.status() != StatusCode::UNAUTHORIZED {
                    return Ok(response);
                }
                sent = fresh;
            }
        }
        // Only while what was sent is still what is kept: a sign-in that finished
        // meanwhile is not undone by a request sent before it.
        let kept = oauth::saved(&self.url).map(|tokens| tokens.access_token);
        if kept.is_none() || kept == sent {
            let challenge = response
                .headers()
                .get(WWW_AUTHENTICATE)
                .and_then(|v| v.to_str().ok())
                .unwrap_or_default();
            oauth::asked(&self.url, challenge);
        }
        Err(t!(
            "需要登录：在“设置 → 工作区与工具 → MCP 服务器”里点“登录”",
            "Sign-in needed: click Sign in under Settings → Workspace and tools → MCP servers"
        )
        .into())
    }
}

pub(super) async fn serve(
    config: &McpServer,
    network: &NetworkSettings,
    root: &Path,
    mut receiver: mpsc::UnboundedReceiver<Outgoing>,
    handshake: mpsc::UnboundedSender<Outgoing>,
    shared: Arc<Shared>,
) -> Served {
    let endpoint = match Endpoint::new(config, network, root, shared.clone()) {
        Ok(endpoint) => Arc::new(endpoint),
        Err(error) => return Served::Ended(error),
    };
    // Kept weakly, so the server still stops once no chat holds it.
    let spare = handshake.downgrade();
    let transport = {
        let endpoint = endpoint.clone();
        let receiver = &mut receiver;
        async move {
            while let Some(outgoing) = receiver.recv().await {
                let endpoint = endpoint.clone();
                match outgoing {
                    Outgoing::Request {
                        id,
                        method,
                        params,
                        reply,
                    } => {
                        let message =
                            json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
                        // A call stopped or timed out is dropped with its stream: a
                        // server sends no answer to a cancelled request, and the open
                        // response would otherwise stay for as long as it runs.
                        tokio::spawn(async move {
                            let mut reply = reply;
                            tokio::select! {
                                result = endpoint.call(message) => {
                                    let _ = reply.send(result);
                                }
                                _ = reply.closed() => {}
                            }
                        });
                    }
                    Outgoing::Notification { method, params } => {
                        let message = json!({"jsonrpc": "2.0", "method": method, "params": params});
                        let listener = endpoint.clone();
                        let post = async move {
                            let _ = tokio::time::timeout(QUIET_WAIT, endpoint.post(&message)).await;
                        };
                        // `notifications/initialized` goes before what follows, as a server
                        // may refuse a request that reaches it first; the others, such as a
                        // cancellation sent to a server that stopped answering, hold up no
                        // chat's next call.
                        if method == "notifications/initialized" {
                            post.await;
                            tokio::spawn(listener.listen());
                        } else {
                            tokio::spawn(post);
                        }
                    }
                }
            }
            stopped()
        }
    };
    let reason = super::connected(handshake, transport, &shared).await;
    // A server set up without saying which transport it speaks, at an address that does
    // not end in /sse, may still speak the older one; it is tried there when its address
    // offers an event stream, and otherwise the first answer stands.
    if endpoint.older.load(Ordering::Relaxed)
        && !*shared.closed.borrow()
        && let Some(handshake) = spare.upgrade()
        && super::sse::offered(&endpoint.access).await
    {
        crate::trace::event(|| json!({"event":"mcp_older_transport","server":config.name}));
        return Served::Older(receiver, handshake, reason);
    }
    endpoint.close().await;
    Served::Ended(reason)
}

impl Endpoint {
    fn new(
        config: &McpServer,
        network: &NetworkSettings,
        root: &Path,
        shared: Arc<Shared>,
    ) -> Result<Self, String> {
        Ok(Self {
            access: Access::new(config, network)?,
            root: root.to_path_buf(),
            shared,
            session: Mutex::default(),
            version: Mutex::default(),
            introduction: Mutex::default(),
            reopening: tokio::sync::Mutex::new(()),
            replies: Arc::new(tokio::sync::Semaphore::new(REPLIES)),
            older: AtomicBool::new(false),
        })
    }

    async fn call(self: Arc<Self>, message: Value) -> Result<Value, String> {
        let initialize = message["method"] == "initialize";
        if initialize {
            *self.introduction.locked() = Some(message["params"].clone());
        }
        let session = self.session.locked().clone();
        let response = match self.send(&message, session).await {
            Ok(response) => response,
            // A server restarted or redeployed, or one that ends idle sessions, forgets
            // the session; a new one is opened and the message sent once more.
            Err(Refused {
                gone: Some(gone), ..
            }) if !initialize => {
                self.reopen(&gone).await?;
                let session = self.session.locked().clone();
                self.send(&message, session)
                    .await
                    .map_err(|refused| refused.error)?
            }
            Err(refused) => {
                // As a server whose address takes only a GET answers; one that wants
                // signing in, or more patience, is no such sign.
                let older = refused.status.is_some_and(|status| {
                    status.is_client_error()
                        && !matches!(
                            status,
                            StatusCode::UNAUTHORIZED
                                | StatusCode::FORBIDDEN
                                | StatusCode::PROXY_AUTHENTICATION_REQUIRED
                                | StatusCode::REQUEST_TIMEOUT
                                | StatusCode::TOO_MANY_REQUESTS
                        )
                });
                if initialize && older {
                    self.older.store(true, Ordering::Relaxed);
                }
                return Err(refused.error);
            }
        };
        self.read(response, &message["id"])
            .await
            .inspect(|result| self.introduced(&message, result))
    }

    fn introduced(&self, message: &Value, result: &Value) {
        if message["method"] == "initialize" {
            *self.version.locked() = result["protocolVersion"].as_str().map(str::to_owned);
        }
    }

    /// Opens a new session in place of `gone`, unless another call already has.
    async fn reopen(self: &Arc<Self>, gone: &str) -> Result<(), String> {
        let _reopening = self.reopening.lock().await;
        if self.session.locked().as_deref() != Some(gone) {
            return Ok(());
        }
        let params = self.introduction.locked().clone();
        let introduce = json!({
            "jsonrpc": "2.0",
            "id": "janus-reopen",
            "method": "initialize",
            "params": params.unwrap_or_default(),
        });
        let reopened = async {
            let response = self
                .send(&introduce, None)
                .await
                .map_err(|refused| refused.error)?;
            let result = self.read(response, &introduce["id"]).await?;
            self.introduced(&introduce, &result);
            let ready =
                json!({"jsonrpc": "2.0", "method": "notifications/initialized", "params": {}});
            self.post(&ready).await.map(drop)
        };
        reopened
            .await
            .inspect(|()| {
                tokio::spawn(self.clone().listen());
            })
            .inspect_err(|error| {
                // The next request starts the server again.
                self.shared.fail(error.clone());
            })
    }

    async fn post(&self, message: &Value) -> Result<reqwest::Response, String> {
        let session = self.session.locked().clone();
        self.send(message, session)
            .await
            .map_err(|refused| refused.error)
    }

    /// Sends `message` in `session`, or in none.
    async fn send(
        &self,
        message: &Value,
        session: Option<String>,
    ) -> Result<reqwest::Response, Refused> {
        let version = self.version.locked().clone();
        let body = message.to_string();
        let response = self
            .access
            .send(|headers| {
                let mut request = self
                    .access
                    .client
                    .post(&self.access.url)
                    .headers(headers)
                    .header(ACCEPT, "application/json, text/event-stream")
                    .header(CONTENT_TYPE, "application/json")
                    .body(body.clone());
                if let Some(session) = &session {
                    request = request.header(SESSION, session);
                }
                if let Some(version) = &version {
                    request = request.header(VERSION, version);
                }
                request
            })
            .await
            .map_err(|error| Refused {
                error,
                gone: None,
                status: None,
            })?;
        self.answer(response, session).await
    }

    async fn answer(
        &self,
        response: reqwest::Response,
        session: Option<String>,
    ) -> Result<reqwest::Response, Refused> {
        if let Some(id) = response
            .headers()
            .get(SESSION)
            .and_then(|v| v.to_str().ok())
        {
            *self.session.locked() = Some(id.to_owned());
        }
        let status = response.status();
        if status.is_success() {
            return Ok(response);
        }
        let body = error_body(response).await;
        let body: String = body.trim().chars().take(300).collect();
        let error = match status {
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => tf!(
                "服务器拒绝了访问（HTTP {}），请检查 headers 中的凭据",
                "The server refused access (HTTP {}); check the credentials in headers",
                status.as_u16()
            ),
            _ if body.is_empty() => format!("HTTP {}", status.as_u16()),
            _ => format!("HTTP {}: {body}", status.as_u16()),
        };
        // The protocol answers a session the server no longer knows with 404; servers
        // built on the official SDKs answer one they never knew with 400.
        let forgotten = status == StatusCode::NOT_FOUND
            || (status == StatusCode::BAD_REQUEST && body.to_ascii_lowercase().contains("session"));
        Err(Refused {
            error,
            gone: session.filter(|_| forgotten),
            status: Some(status),
        })
    }

    /// Listens on the stream a server may keep open for what it sends outside an answer:
    /// word that its tools changed, or a request of its own. A server that keeps none
    /// says so, usually with 405; a stream that ends, or cannot be opened for now (no
    /// connection, a server restarting, one still holding the last stream), is opened
    /// again, less often each time that happens soon. Each session is listened to on
    /// its own, until it is replaced.
    async fn listen(self: Arc<Self>) {
        let session = self.session.locked().clone();
        let mut quick_ends = 0;
        while quick_ends < 5 && *self.session.locked() == session {
            let version = self.version.locked().clone();
            let opened = tokio::time::Instant::now();
            let response = self
                .access
                .send(|headers| {
                    let mut request = self
                        .access
                        .client
                        .get(&self.access.url)
                        .headers(headers)
                        .header(ACCEPT, "text/event-stream");
                    if let Some(session) = &session {
                        request = request.header(SESSION, session);
                    }
                    if let Some(version) = &version {
                        request = request.header(VERSION, version);
                    }
                    request
                })
                .await;
            match response {
                Ok(response) if response.status().is_success() && is_events(&response) => {
                    let _ = events(response, |data| {
                        if let Ok(message) = serde_json::from_str(&data) {
                            // Nothing is awaited on this stream: only what the server
                            // sends of its own is taken.
                            let _ = self.receive(message, &Value::Null);
                        }
                        None::<()>
                    })
                    .await;
                }
                Ok(response)
                    if !response.status().is_server_error()
                        && !matches!(response.status().as_u16(), 408 | 409 | 429) =>
                {
                    return;
                }
                _ => {}
            }
            quick_ends = match opened.elapsed() < Duration::from_secs(60) {
                true => quick_ends + 1,
                false => 0,
            };
            tokio::time::sleep(LISTEN_AGAIN * (1 << quick_ends)).await;
        }
    }

    /// The answer to the request with `id`, from a JSON body or an event stream.
    async fn read(
        self: &Arc<Self>,
        mut response: reqwest::Response,
        id: &Value,
    ) -> Result<Value, String> {
        if !is_events(&response) {
            let mut body: Vec<u8> = Vec::new();
            while let Some(chunk) = response.chunk().await.map_err(|error| describe(&error))? {
                if body.len() + chunk.len() > super::MAX_MESSAGE {
                    return Err(super::too_large());
                }
                body.extend_from_slice(&chunk);
            }
            let body: Value = serde_json::from_slice(&body)
                .map_err(|_| t!("服务器的响应不是 JSON", "The server's answer is not JSON"))?;
            let messages = match body {
                Value::Array(messages) => messages,
                message => vec![message],
            };
            return messages
                .into_iter()
                .find_map(|message| self.receive(message, id))
                .unwrap_or_else(|| {
                    Err(t!("服务器的响应缺少结果", "The server's answer has no result").into())
                });
        }
        events(response, |data| self.event(&data, id))
            .await?
            .unwrap_or_else(|| {
                Err(t!(
                    "服务器的事件流在响应之前结束了",
                    "The server's event stream ended before its answer"
                )
                .into())
            })
    }

    fn event(self: &Arc<Self>, data: &str, id: &Value) -> Option<Result<Value, String>> {
        let message = serde_json::from_str(data).ok()?;
        self.receive(message, id)
    }

    /// Handles one message from the server; returns the answer when it is the one awaited.
    fn receive(self: &Arc<Self>, message: Value, id: &Value) -> Option<Result<Value, String>> {
        if let Some(method) = message["method"].as_str() {
            // A few at a time, each for a while at most: a server sending a flood of
            // requests gets no flood of tasks and connections back.
            if let Some(request) = message.get("id")
                && let Ok(permit) = self.replies.clone().try_acquire_owned()
            {
                let reply = answer(request, method, &self.root);
                let endpoint = self.clone();
                tokio::spawn(async move {
                    let _ = tokio::time::timeout(QUIET_WAIT, endpoint.post(&reply)).await;
                    drop(permit);
                });
            } else if method == "notifications/tools/list_changed" {
                self.shared.stale.store(true, Ordering::Relaxed);
            }
            return None;
        }
        let same = &message["id"] == id
            || super::request_number(&message["id"])
                .is_some_and(|number| super::request_number(id) == Some(number));
        (same && super::answers(&message)).then(|| outcome(&message))
    }

    /// Ends the session, if the server keeps one.
    async fn close(&self) {
        let Some(session) = self.session.locked().clone() else {
            return;
        };
        let request = self
            .access
            .client
            .delete(&self.access.url)
            .headers(self.access.current())
            .header(SESSION, session)
            .send();
        let _ = tokio::time::timeout(Duration::from_secs(2), request).await;
    }
}

/// How soon a stream the server ended is opened again, at first.
const LISTEN_AGAIN: Duration = if cfg!(test) {
    Duration::from_millis(20)
} else {
    Duration::from_secs(2)
};

/// Whether `response` is an event stream.
fn is_events(response: &reqwest::Response) -> bool {
    response
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|kind| kind.to_ascii_lowercase().starts_with("text/event-stream"))
}

/// Reads an event stream, giving `each` the data of every event in turn until it
/// returns something.
async fn events<T>(
    mut response: reqwest::Response,
    mut each: impl FnMut(String) -> Option<T>,
) -> Result<Option<T>, String> {
    let mut buffer: Vec<u8> = Vec::new();
    // How much of `buffer` holds no line end, so a long line is not searched again with
    // every piece of it that comes.
    let mut searched = 0;
    let mut data = String::new();
    while let Some(chunk) = response.chunk().await.map_err(|error| describe(&error))? {
        if buffer.len() + data.len() + chunk.len() > super::MAX_MESSAGE {
            return Err(super::too_large());
        }
        buffer.extend_from_slice(&chunk);
        while let Some(end) = buffer[searched..]
            .iter()
            .position(|&byte| byte == b'\n')
            .map(|at| at + searched)
        {
            searched = 0;
            let line: Vec<u8> = buffer.drain(..=end).collect();
            let line = String::from_utf8_lossy(&line);
            let line = line.trim_end_matches(['\n', '\r']);
            if line.is_empty() {
                if let Some(found) = each(std::mem::take(&mut data)) {
                    return Ok(Some(found));
                }
            } else if let Some(rest) = line.strip_prefix("data:") {
                if !data.is_empty() {
                    data.push('\n');
                }
                data.push_str(rest.strip_prefix(' ').unwrap_or(rest));
            }
        }
        searched = buffer.len();
    }
    Ok(each(data))
}

pub(super) fn client(network: &NetworkSettings, url: &str) -> Result<reqwest::Client, String> {
    client_following(network, url, within_site())
}

/// Follows a server's redirects on its own host, five at most, and never from https to
/// plain http: the headers a server is given, credentials among them, go along with each.
fn within_site() -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(|attempt| {
        let Some(last) = attempt.previous().last() else {
            return attempt.follow();
        };
        let next = attempt.url();
        let upgrade = last.scheme() == "http" && next.scheme() == "https";
        let downgrade = last.scheme() == "https" && next.scheme() != "https";
        let same = next.host_str() == last.host_str()
            && (next.port_or_known_default() == last.port_or_known_default() || upgrade)
            && (next.scheme() == last.scheme() || upgrade);
        if downgrade {
            let place = format!("{}{}", next.origin().ascii_serialization(), next.path());
            let error = tf!(
                "服务器把请求转到了不加密的地址（{place}），Janus 没有跟过去，因为 headers 和登录信息会以明文传输；请让服务器在 https 下直接响应这个地址",
                "The server sent the request on to an unencrypted address ({place}); Janus did not follow, as headers and sign-ins would go in the clear there. Have the server answer this address over https itself"
            );
            attempt.error(error)
        } else if attempt.previous().len() > 5 {
            let error = t!(
                "服务器的重定向太多",
                "The server redirected the request too many times"
            );
            attempt.error(error)
        } else if !same {
            let place = format!("{}{}", next.origin().ascii_serialization(), next.path());
            let error = tf!(
                "服务器把请求转到了别处（{place}），Janus 不会把 headers 和登录信息带过去；如果这是新地址，请直接填写它",
                "The server sent the request elsewhere ({place}); Janus does not take headers or sign-ins along, so if that is its new address, put it in instead"
            );
            attempt.error(error)
        } else {
            attempt.follow()
        }
    })
}

/// What `response` says, if that is no more than `limit` bytes and it all comes.
pub(super) async fn body_within(mut response: reqwest::Response, limit: usize) -> Option<Vec<u8>> {
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        if body.len() + chunk.len() > limit {
            return None;
        }
        body.extend_from_slice(&chunk);
    }
    Some(body)
}

/// Whether `url` names this computer.
pub(super) fn loopback(url: &reqwest::Url) -> bool {
    url.host_str().is_some_and(|host| {
        host.eq_ignore_ascii_case("localhost")
            || host
                .trim_matches(['[', ']'])
                .parse::<std::net::IpAddr>()
                .is_ok_and(|ip| ip.is_loopback())
    })
}

/// How long a notification or the body of a refusal is waited for.
pub(super) const QUIET_WAIT: Duration = Duration::from_secs(30);

/// The start of what a server said with a refusal: as much as comes soon, and no more
/// than is worth showing.
pub(super) async fn error_body(mut response: reqwest::Response) -> String {
    const LIMIT: usize = 64 << 10;
    let mut body = Vec::new();
    let _ = tokio::time::timeout(QUIET_WAIT, async {
        while let Ok(Some(chunk)) = response.chunk().await {
            body.extend_from_slice(&chunk);
            if body.len() >= LIMIT {
                body.truncate(LIMIT);
                break;
            }
        }
    })
    .await;
    String::from_utf8_lossy(&body).into_owned()
}

/// A client for requests to `url`, through the proxy the settings give tools unless `url`
/// is on this computer, following redirects as `redirect` says.
pub(super) fn client_following(
    network: &NetworkSettings,
    url: &str,
    redirect: reqwest::redirect::Policy,
) -> Result<reqwest::Client, String> {
    let mut builder = reqwest::Client::builder()
        .user_agent(concat!("Janus/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(15))
        // A connection left half open, as when the computer slept or changed networks,
        // is found out rather than waited on for as long as a call may take.
        .tcp_keepalive(Duration::from_secs(30))
        .redirect(redirect);
    let loopback = reqwest::Url::parse(url)
        .ok()
        .is_some_and(|url| loopback(&url));
    builder = match network.for_tools() {
        _ if loopback => builder.no_proxy(),
        ProxyMode::Auto => match crate::domain::settings::NetworkSettings::auto_proxies() {
            Some(proxies) => proxies
                .into_iter()
                .fold(builder.no_proxy(), |builder, proxy| builder.proxy(proxy)),
            None => builder,
        },
        ProxyMode::Direct => builder.no_proxy(),
        ProxyMode::Custom => {
            network.validate()?;
            builder.no_proxy().proxy(
                reqwest::Proxy::all(network.proxy_url.trim())
                    .map_err(|_| t!("代理地址无效", "The proxy URL is not valid"))?,
            )
        }
    };
    builder = network.trust(builder)?;
    builder.build().map_err(|_| {
        t!(
            "无法初始化网络客户端",
            "Could not set up the network client"
        )
        .into()
    })
}

pub(super) fn describe(error: &reqwest::Error) -> String {
    if error.is_redirect()
        && let Some(reason) = std::error::Error::source(error)
    {
        reason.to_string()
    } else if error.is_timeout() {
        t!("连接服务器超时", "The connection to the server timed out").into()
    } else if error.is_connect() {
        t!(
            "无法连接服务器，请检查地址、网络和代理",
            "Could not connect to the server; check the address, network and proxy"
        )
        .into()
    } else {
        t!(
            "与服务器的连接中断",
            "The connection to the server was interrupted"
        )
        .into()
    }
}
