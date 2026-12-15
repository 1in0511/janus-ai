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

/// How long the stream may take to answer and say where messages go.
const ENDPOINT_TIMEOUT: Duration = Duration::from_secs(30);
/// How long one message may take to be taken; the answer comes on the stream.
const POST_TIMEOUT: Duration = Duration::from_secs(60);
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
    mut failed: mpsc::UnboundedReceiver<Posted>,
) {
    let deadline = tokio::time::Instant::now() + ENDPOINT_TIMEOUT;
    let opened = tokio::time::timeout_at(deadline, open(&access)).await;
    let reason = match opened {
        Err(_) => t!(
            "服务器没有响应事件流请求",
            "The server did not answer the request for its event stream"
        )
        .to_owned(),
        Ok(Err(reason)) => reason,
        Ok(Ok(mut response)) => {
            let mut endpoint = Some(endpoint);
            let mut events = Events::default();
            loop {
                let lines = tokio::select! {
                    chunk = response.chunk() => match chunk {
                        Ok(Some(chunk)) => {
                            let lines = events.take(&chunk);
                            if events.too_large() {
                                break super::too_large();
                            }
                            lines
                        }
                        Ok(None) => break t!("服务器关闭了事件流", "The server closed the event stream").to_owned(),
                        Err(error) => break super::http::describe(&error),
                    },
                    posted = failed.recv() => match posted {
                        Some(Posted::Answer(line)) => vec![line],
                        Some(Posted::Gone(reason)) => break reason,
                        // The connection is being closed from this side: nothing to say.
                        None => return,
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

/// What posting tells the stream: an answer for a request that could not be posted, or
/// that the server has forgotten the session.
enum Posted {
    Answer(String),
    Gone(String),
}

/// Marks an `endpoint` event among the lines `Events::take` gives.
const ENDPOINT: &str = "\0endpoint ";

/// Server-sent events, read as they come in pieces.
#[derive(Default)]
struct Events {
    buffer: Vec<u8>,
    /// How much of `buffer` holds no line end, so a long line is not searched again with
    /// every piece of it that comes.
    searched: usize,
    /// Whether the stream's first bytes, which may be a byte order mark, have come.
    started: bool,
    event: String,
    data: String,
}

impl Events {
    /// The messages that `chunk` completes, one JSON message per line; an `endpoint`
    /// event's address follows `ENDPOINT`. Lines end in CRLF, LF or CR alone.
    fn take(&mut self, chunk: &[u8]) -> Vec<String> {
        self.buffer.extend_from_slice(chunk);
        if !self.started && self.buffer.len() >= 3 {
            self.started = true;
            if self.buffer.starts_with(b"\xEF\xBB\xBF") {
                self.buffer.drain(..3);
                self.searched = 0;
            }
        }
        let mut messages = Vec::new();
        loop {
            let Some(end) = self.buffer[self.searched..]
                .iter()
                .position(|&byte| byte == b'\n' || byte == b'\r')
                .map(|at| at + self.searched)
            else {
                self.searched = self.buffer.len();
                break;
            };
            let next = match (self.buffer[end], self.buffer.get(end + 1)) {
                (b'\r', Some(b'\n')) => end + 2,
                // A CR at the end of what has come may be the first half of a CRLF.
                (b'\r', None) => {
                    self.searched = end;
                    break;
                }
                _ => end + 1,
            };
            self.searched = 0;
            let line: Vec<u8> = self.buffer.drain(..next).take(end).collect();
            let line = String::from_utf8_lossy(&line);
            if line.is_empty() {
                let (event, data) = (
                    std::mem::take(&mut self.event),
                    std::mem::take(&mut self.data),
                );
                if data.is_empty() {
                    // An event without data is not dispatched.
                } else if event == "endpoint" {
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

    /// Whether an unfinished line or event has grown past what a message may be.
    fn too_large(&self) -> bool {
        self.buffer.len() + self.data.len() > super::MAX_MESSAGE
    }
}

/// Whether the address offers the older transport's event stream; asked of a server set
/// up without saying which transport it speaks, once the newer one was turned away.
pub(super) async fn offered(access: &Access) -> bool {
    let opened = tokio::time::timeout(Duration::from_secs(10), open(access)).await;
    // Dropped unread: the connection that follows opens a stream of its own.
    opened.is_ok_and(|opened| {
        opened.is_ok_and(|response| {
            response
                .headers()
                .get(CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .is_some_and(|kind| kind.to_ascii_lowercase().starts_with("text/event-stream"))
        })
    })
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
    let body = super::http::error_body(response).await;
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
    failures: mpsc::UnboundedSender<Posted>,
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
                    .timeout(POST_TIMEOUT)
                    .body(line.clone())
            })
            .await;
        let reason = match sent {
            Ok(response) if response.status().is_success() => continue,
            Ok(response) => {
                let status = response.status();
                let body = super::http::error_body(response).await;
                let body: String = body.trim().chars().take(300).collect();
                let reason = match body.is_empty() {
                    true => format!("HTTP {}", status.as_u16()),
                    false => format!("HTTP {}: {body}", status.as_u16()),
                };
                // The server no longer knows this connection's session: it ends, and
                // the next request connects again.
                if matches!(
                    status,
                    StatusCode::BAD_REQUEST | StatusCode::NOT_FOUND | StatusCode::GONE
                ) {
                    let _ = failures.send(Posted::Gone(reason));
                    return;
                }
                reason
            }
            Err(reason) => reason,
        };
        let Ok(message) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if let (Some(id), Some(_)) = (message.get("id"), message.get("method")) {
            let answer =
                json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32000, "message": reason}});
            let _ = failures.send(Posted::Answer(answer.to_string()));
        }
    }
}

#[cfg(test)]
mod tests;
