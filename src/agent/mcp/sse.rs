//! The older HTTP+SSE transport (MCP 2024-11-05), which many hosted servers still offer:
//! a GET opens an event stream whose first `endpoint` event says where to POST messages,
//! and the answers come back on the stream. It is carried the way a program's standard
//! input and output are, one JSON message per line, so the same code serves both.
use super::{Connection, http::Access};
use crate::domain::settings::{NetworkSettings, mcp::McpServer};
use reqwest::{
    StatusCode,
    header::{ACCEPT, CONTENT_TYPE},
};
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream},
    sync::{mpsc, oneshot},
};

/// How long the stream may take to say where messages go.
const ENDPOINT_TIMEOUT: Duration = Duration::from_secs(30);
const PIPE_BYTES: usize = 1 << 20;

/// Opens the event stream and the way back, as a program's pipes. Runs inside the
/// server's runtime, whose end ends them.
pub(super) fn connect(config: &McpServer, network: &NetworkSettings) -> Result<Connection, String> {
    let access = Arc::new(Access::new(config, network)?);
    let (incoming, reader) = tokio::io::duplex(PIPE_BYTES);
    let (writer, outgoing) = tokio::io::duplex(PIPE_BYTES);
    let (errors, stderr) = tokio::io::duplex(4096);
    let (endpoint, endpoint_known) = oneshot::channel();
    let (failures, failed) = mpsc::unbounded_channel();
    tokio::spawn(listen(access.clone(), incoming, errors, endpoint, failed));
    tokio::spawn(post(access, outgoing, endpoint_known, failures));
    Ok(Connection {
        reader: Box::new(reader),
        writer: Box::new(writer),
        stderr: Some(Box::new(stderr)),
        child: None,
    })
}

/// Reads the event stream into `incoming`, one message per line, along with the answers
/// made up for requests that could not be posted; why it ended goes to `errors`. Its end
/// closes `incoming`, which ends the connection.
async fn listen(
    access: Arc<Access>,
    mut incoming: DuplexStream,
    mut errors: DuplexStream,
    endpoint: oneshot::Sender<String>,
    mut failed: mpsc::UnboundedReceiver<String>,
) {
    let reason = match open(&access).await {
        Err(reason) => reason,
        Ok(mut response) => {
            let mut endpoint = Some(endpoint);
            let deadline = tokio::time::Instant::now() + ENDPOINT_TIMEOUT;
            let mut events = Events::default();
            loop {
                let lines = tokio::select! {
                    chunk = response.chunk() => match chunk {
                        Ok(Some(chunk)) => events.take(&chunk),
                        Ok(None) => break t!("服务器关闭了事件流", "The server closed the event stream").to_owned(),
                        Err(error) => break super::http::describe(&error),
                    },
                    line = failed.recv() => match line {
                        Some(line) => vec![line],
                        None => break super::stopped(),
                    },
                    _ = tokio::time::sleep_until(deadline), if endpoint.is_some() => break t!(
                        "服务器没有给出消息地址（endpoint 事件）",
                        "The server did not say where to send messages (the endpoint event)"
                    ).to_owned(),
                };
                let mut bad_endpoint = false;
                for line in lines {
                    let Some(address) = line.strip_prefix(ENDPOINT) else {
                        if incoming
                            .write_all(format!("{line}\n").as_bytes())
                            .await
                            .is_err()
                        {
                            return;
                        }
                        continue;
                    };
                    match (endpoint.take(), resolve(&access.url, address)) {
                        (Some(sender), Some(address)) => {
                            let _ = sender.send(address);
                        }
                        (Some(_), None) => bad_endpoint = true,
                        (None, _) => {}
                    }
                }
                if bad_endpoint {
                    break t!(
                        "服务器给出的消息地址无效或不在同一站点",
                        "The server named a message address that is not valid or not on the same site"
                    )
                    .to_owned();
                }
            }
        }
    };
    let _ = errors.write_all(reason.as_bytes()).await;
}

/// Marks an `endpoint` event among the lines `Events::take` gives.
const ENDPOINT: &str = "\0endpoint ";

/// Server-sent events, read as they come in pieces.
#[derive(Default)]
struct Events {
    buffer: Vec<u8>,
    event: String,
    data: String,
}

impl Events {
    /// The messages that `chunk` completes, one JSON message per line; an `endpoint`
    /// event's address follows `ENDPOINT`.
    fn take(&mut self, chunk: &[u8]) -> Vec<String> {
        self.buffer.extend_from_slice(chunk);
        let mut messages = Vec::new();
        while let Some(end) = self.buffer.iter().position(|&byte| byte == b'\n') {
            let line: Vec<u8> = self.buffer.drain(..=end).collect();
            let line = String::from_utf8_lossy(&line);
            let line = line.trim_end_matches(['\n', '\r']);
            if line.is_empty() {
                let (event, data) = (
                    std::mem::take(&mut self.event),
                    std::mem::take(&mut self.data),
                );
                if event == "endpoint" {
                    messages.push(format!("{ENDPOINT}{}", data.trim()));
                } else if event.is_empty() || event == "message" {
                    // Written again on one line, whatever lines it came on.
                    if let Ok(message) = serde_json::from_str::<Value>(&data) {
                        messages.push(message.to_string());
                    }
                }
            } else if let Some(rest) = line.strip_prefix("event:") {
                self.event = rest.trim().to_owned();
            } else if let Some(rest) = line.strip_prefix("data:") {
                if !self.data.is_empty() {
                    self.data.push('\n');
                }
                self.data.push_str(rest.strip_prefix(' ').unwrap_or(rest));
            }
        }
        messages
    }
}

/// The event stream.
async fn open(access: &Access) -> Result<reqwest::Response, String> {
    let response = access
        .send(|headers| {
            access
                .client
                .get(&access.url)
                .headers(headers)
                .header(ACCEPT, "text/event-stream")
        })
        .await?;
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    let body = response.text().await.unwrap_or_default();
    let body: String = body.trim().chars().take(300).collect();
    Err(match status {
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => tf!(
            "服务器拒绝了访问（HTTP {}），请检查 headers 中的凭据",
            "The server refused access (HTTP {}); check the credentials in headers",
            status.as_u16()
        ),
        _ if body.is_empty() => format!("HTTP {}", status.as_u16()),
        _ => format!("HTTP {}: {body}", status.as_u16()),
    })
}

/// Where the stream says to post messages, resolved against the stream's own address;
/// only on the same site, so a server cannot have what Janus posts sent elsewhere.
fn resolve(stream: &str, endpoint: &str) -> Option<String> {
    let base = reqwest::Url::parse(stream).ok()?;
    let address = base.join(endpoint).ok()?;
    (address.origin() == base.origin()).then(|| address.to_string())
}

/// Posts each message written to `outgoing` once the stream has said where. A request
/// that cannot be posted is answered with an error at once rather than left waiting.
async fn post(
    access: Arc<Access>,
    outgoing: DuplexStream,
    endpoint: oneshot::Receiver<String>,
    failures: mpsc::UnboundedSender<String>,
) {
    let Ok(endpoint) = endpoint.await else {
        return;
    };
    let mut lines = BufReader::new(outgoing).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        let sent = access
            .send(|headers| {
                access
                    .client
                    .post(&endpoint)
                    .headers(headers)
                    .header(CONTENT_TYPE, "application/json")
                    .body(line.clone())
            })
            .await;
        let reason = match sent {
            Ok(response) if response.status().is_success() => continue,
            Ok(response) => format!("HTTP {}", response.status().as_u16()),
            Err(reason) => reason,
        };
        let Ok(message) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if let (Some(id), Some(_)) = (message.get("id"), message.get("method")) {
            let answer =
                json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32000, "message": reason}});
            let _ = failures.send(answer.to_string());
        }
    }
}

#[cfg(test)]
mod tests;
