//! Streamable HTTP: every message is a POST, answered with JSON or with a stream of
//! server-sent events that may carry the server's own requests before the answer.
use super::{Outgoing, Shared, State, answer, oauth, outcome, stopped};
use crate::domain::settings::{NetworkSettings, ProxyMode, mcp::McpServer};
use reqwest::{
    StatusCode,
    header::{
        ACCEPT, AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue, WWW_AUTHENTICATE,
    },
};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex, atomic::Ordering},
    time::Duration,
};
use tokio::sync::mpsc;

const SESSION: &str = "mcp-session-id";
const VERSION: &str = "mcp-protocol-version";

struct Endpoint {
    client: reqwest::Client,
    url: String,
    headers: HeaderMap,
    root: PathBuf,
    shared: Arc<Shared>,
    session: Mutex<Option<String>>,
    version: Mutex<Option<String>>,
    /// The tokens from signing in, unless `headers` brings its own credentials.
    tokens: Mutex<Option<oauth::Tokens>>,
}

pub(super) async fn serve(
    config: &McpServer,
    network: &NetworkSettings,
    root: &Path,
    mut receiver: mpsc::UnboundedReceiver<Outgoing>,
    handshake: mpsc::UnboundedSender<Outgoing>,
    shared: Arc<Shared>,
) -> String {
    let endpoint = match Endpoint::new(config, network, root, shared.clone()) {
        Ok(endpoint) => Arc::new(endpoint),
        Err(error) => return error,
    };
    let transport = {
        let endpoint = endpoint.clone();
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
                        tokio::spawn(async move {
                            let _ = reply.send(endpoint.call(message).await);
                        });
                    }
                    Outgoing::Notification { method, params } => {
                        let message = json!({"jsonrpc": "2.0", "method": method, "params": params});
                        tokio::spawn(async move {
                            let _ = endpoint.post(&message).await;
                        });
                    }
                }
            }
            stopped()
        }
    };
    let reason = super::connected(handshake, transport, &shared).await;
    endpoint.close().await;
    reason
}

impl Endpoint {
    fn new(
        config: &McpServer,
        network: &NetworkSettings,
        root: &Path,
        shared: Arc<Shared>,
    ) -> Result<Self, String> {
        let mut headers = HeaderMap::new();
        for (key, value) in &config.headers {
            let name = HeaderName::from_bytes(key.as_bytes())
                .map_err(|_| tf!("请求头 {key} 无效", "The header {key} is not valid"))?;
            let mut value = HeaderValue::from_str(value)
                .map_err(|_| tf!("请求头 {key} 无效", "The header {key} is not valid"))?;
            value.set_sensitive(true);
            headers.insert(name, value);
        }
        let tokens = if headers.contains_key(AUTHORIZATION) {
            None
        } else {
            oauth::saved(&config.url)
        };
        Ok(Self {
            client: client(network, &config.url)?,
            url: config.url.clone(),
            headers,
            root: root.to_path_buf(),
            shared,
            session: Mutex::default(),
            version: Mutex::default(),
            tokens: Mutex::new(tokens),
        })
    }

    async fn call(self: Arc<Self>, message: Value) -> Result<Value, String> {
        let response = self.post(&message).await?;
        let result = self.read(response, &message["id"]).await;
        if message["method"] == "initialize" {
            if let Ok(result) = &result {
                *self.version.lock().unwrap() =
                    result["protocolVersion"].as_str().map(str::to_owned);
            }
        }
        result
    }

    /// The headers every request carries: the configured ones, and the access token from
    /// signing in, refreshed first when it is about to stop working.
    async fn headers(&self) -> HeaderMap {
        let mut headers = self.headers.clone();
        let tokens = self.tokens.lock().unwrap().clone();
        if let Some(mut tokens) = tokens {
            if tokens.expiring() && tokens.refresh_token.is_some() {
                if let Ok(fresh) = oauth::refresh(&self.client, &self.url, &tokens).await {
                    *self.tokens.lock().unwrap() = Some(fresh.clone());
                    tokens = fresh;
                }
            }
            if let Ok(mut value) = HeaderValue::from_str(&format!("Bearer {}", tokens.access_token))
            {
                value.set_sensitive(true);
                headers.insert(AUTHORIZATION, value);
            }
        }
        headers
    }

    async fn post(&self, message: &Value) -> Result<reqwest::Response, String> {
        let mut refreshed = false;
        loop {
            let response = self.send(message).await?;
            if response.status() != StatusCode::UNAUTHORIZED
                || self.headers.contains_key(AUTHORIZATION)
            {
                return self.answer(response).await;
            }
            // Turned away for want of signing in: once more with a fresh token if there
            // is a refresh token, else the settings page offers to sign in.
            let tokens = self.tokens.lock().unwrap().clone();
            if let Some(tokens) =
                tokens.filter(|tokens| !refreshed && tokens.refresh_token.is_some())
            {
                refreshed = true;
                if let Ok(fresh) = oauth::refresh(&self.client, &self.url, &tokens).await {
                    *self.tokens.lock().unwrap() = Some(fresh);
                    continue;
                }
            }
            let challenge = response
                .headers()
                .get(WWW_AUTHENTICATE)
                .and_then(|v| v.to_str().ok())
                .unwrap_or_default();
            oauth::asked(&self.url, challenge);
            return Err(t!(
                "需要登录：在设置 → 工作区与工具 → MCP 服务器里点“登录”",
                "Sign-in needed: click Sign in under Settings → Workspace and tools → MCP servers"
            )
            .into());
        }
    }

    async fn send(&self, message: &Value) -> Result<reqwest::Response, String> {
        let session = self.session.lock().unwrap().clone();
        let version = self.version.lock().unwrap().clone();
        let mut request = self
            .client
            .post(&self.url)
            .headers(self.headers().await)
            .header(ACCEPT, "application/json, text/event-stream")
            .header(CONTENT_TYPE, "application/json")
            .body(message.to_string());
        if let Some(session) = &session {
            request = request.header(SESSION, session);
        }
        if let Some(version) = version {
            request = request.header(VERSION, version);
        }
        request.send().await.map_err(|error| describe(&error))
    }

    async fn answer(&self, response: reqwest::Response) -> Result<reqwest::Response, String> {
        let session = self.session.lock().unwrap().clone();
        if let Some(id) = response
            .headers()
            .get(SESSION)
            .and_then(|v| v.to_str().ok())
        {
            *self.session.lock().unwrap() = Some(id.to_owned());
        }
        let status = response.status();
        if status.is_success() {
            return Ok(response);
        }
        let body = response.text().await.unwrap_or_default();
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
        // A session the server no longer knows cannot be resumed; the next request starts over.
        if status == StatusCode::NOT_FOUND && session.is_some() {
            self.shared.state.send_replace(State::Failed(error.clone()));
        }
        Err(error)
    }

    /// The answer to the request with `id`, from a JSON body or an event stream.
    async fn read(
        self: &Arc<Self>,
        mut response: reqwest::Response,
        id: &Value,
    ) -> Result<Value, String> {
        let events = response
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|kind| kind.to_ascii_lowercase().starts_with("text/event-stream"));
        if !events {
            let body = response.bytes().await.map_err(|error| describe(&error))?;
            let body: Value = serde_json::from_slice(&body)
                .map_err(|_| t!("服务器的回应不是 JSON", "The server's answer is not JSON"))?;
            let messages = match body {
                Value::Array(messages) => messages,
                message => vec![message],
            };
            return messages
                .into_iter()
                .find_map(|message| self.receive(message, id))
                .unwrap_or_else(|| {
                    Err(t!("服务器的回应缺少结果", "The server's answer has no result").into())
                });
        }
        let mut buffer: Vec<u8> = Vec::new();
        let mut data = String::new();
        while let Some(chunk) = response.chunk().await.map_err(|error| describe(&error))? {
            buffer.extend_from_slice(&chunk);
            while let Some(end) = buffer.iter().position(|&byte| byte == b'\n') {
                let line: Vec<u8> = buffer.drain(..=end).collect();
                let line = String::from_utf8_lossy(&line);
                let line = line.trim_end_matches(['\n', '\r']);
                if line.is_empty() {
                    if let Some(result) = self.event(&std::mem::take(&mut data), id) {
                        return result;
                    }
                } else if let Some(rest) = line.strip_prefix("data:") {
                    if !data.is_empty() {
                        data.push('\n');
                    }
                    data.push_str(rest.strip_prefix(' ').unwrap_or(rest));
                }
            }
        }
        self.event(&data, id).unwrap_or_else(|| {
            Err(t!(
                "服务器的事件流在回应之前结束了",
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
            if let Some(request) = message.get("id") {
                let reply = answer(request, method, &self.root);
                let endpoint = self.clone();
                tokio::spawn(async move {
                    let _ = endpoint.post(&reply).await;
                });
            } else if method == "notifications/tools/list_changed" {
                self.shared.stale.store(true, Ordering::Relaxed);
            }
            return None;
        }
        (&message["id"] == id).then(|| outcome(&message))
    }

    /// Ends the session, if the server keeps one.
    async fn close(&self) {
        let Some(session) = self.session.lock().unwrap().clone() else {
            return;
        };
        let request = self
            .client
            .delete(&self.url)
            .headers(self.headers().await)
            .header(SESSION, session)
            .send();
        let _ = tokio::time::timeout(Duration::from_secs(2), request).await;
    }
}

pub(super) fn client(network: &NetworkSettings, url: &str) -> Result<reqwest::Client, String> {
    let mut builder = reqwest::Client::builder()
        .user_agent(concat!("Janus/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(15))
        .redirect(reqwest::redirect::Policy::limited(5));
    let loopback = reqwest::Url::parse(url).ok().is_some_and(|url| {
        url.host_str().is_some_and(|host| {
            host.eq_ignore_ascii_case("localhost")
                || host
                    .trim_matches(['[', ']'])
                    .parse::<std::net::IpAddr>()
                    .is_ok_and(|ip| ip.is_loopback())
        })
    });
    builder = match network.for_tools() {
        _ if loopback => builder.no_proxy(),
        ProxyMode::Auto => builder,
        ProxyMode::Direct => builder.no_proxy(),
        ProxyMode::Custom => {
            network.validate()?;
            builder.no_proxy().proxy(
                reqwest::Proxy::all(network.proxy_url.trim())
                    .map_err(|_| t!("代理地址无效", "The proxy URL is not valid"))?,
            )
        }
    };
    builder.build().map_err(|_| {
        t!(
            "无法初始化网络客户端",
            "Could not set up the network client"
        )
        .into()
    })
}

fn describe(error: &reqwest::Error) -> String {
    if error.is_timeout() {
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
