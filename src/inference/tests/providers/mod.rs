mod alternation;
mod anthropic;
mod binding;
mod cache;
mod compatibility;
mod discovery;
mod gemini;
mod notes;
mod ollama;
mod presets;

use super::*;
use crate::{domain::settings::Provider, inference::Api};

fn sse(events: &[Value]) -> String {
    events
        .iter()
        .map(|event| format!("data: {event}\n\n"))
        .collect()
}

fn body(request: &str) -> Value {
    serde_json::from_str(request.split_once("\r\n\r\n").unwrap().1).unwrap()
}

fn messages() -> Vec<Message> {
    vec![
        Message {
            replay: None,
            attachments: Vec::new(),
            role: Role::System,
            content: "Reply concisely".into(),
            reasoning_content: None,
        },
        Message {
            replay: None,
            attachments: Vec::new(),
            role: Role::User,
            content: "Create native.txt".into(),
            reasoning_content: None,
        },
    ]
}
