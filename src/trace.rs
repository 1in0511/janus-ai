//! `JANUS_TRACE=1` prints one `JANUS_TRACE {json}` line per runtime event (frame sizes,
//! usage, requests sent) to standard output, without message bodies.
use reqwest::Request;
use std::io::{self, Write};
use std::sync::atomic::Ordering;

tokio::task_local! { pub static INVOCATION: u64; }
tokio::task_local! { pub static TASK: (u64,u64); }

pub(crate) fn next_invocation() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

pub(crate) fn event(event: impl FnOnce() -> serde_json::Value) {
    if std::env::var_os("JANUS_TRACE").is_some_and(|s| s == "1") {
        let mut record = event();
        if let Ok((chat, request)) = TASK.try_with(|t| *t) {
            record["chat_id"] = chat.into();
            record["task_id"] = request.into();
        }
        let _ = writeln!(io::stdout().lock(), "JANUS_TRACE {}", record);
    }
}

/// Note the answer to a request: its status, and the number the service's own logs have the
/// request under.
pub(crate) fn answered(response: &reqwest::Response) {
    event(
        || serde_json::json!({"event":"wire_response","invocation":INVOCATION.try_with(|v|*v).ok(),"status":response.status().as_u16(),"request_id":crate::inference::request_id(response.headers(),&serde_json::Value::Null)}),
    );
}

/// Note a request about to be sent: its size, never its headers or body.
pub(crate) fn record(request: &Request) {
    event(
        || serde_json::json!({"event":"wire_request","invocation":INVOCATION.try_with(|v|*v).ok(),"body_bytes":request.body().and_then(reqwest::Body::as_bytes).map(<[u8]>::len)}),
    );
}
