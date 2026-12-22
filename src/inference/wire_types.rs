//! Native provider request, stream and replay representations. Authentication is applied by transport.
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(super) enum Framing {
    Json,
    #[default]
    Sse,
    Ndjson,
}

pub(super) struct WireRequest {
    pub path: String,
    pub body: Value,
    pub framing: Framing,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Event {
    pub events: Vec<Value>,
    pub done: bool,
    /// The model is thinking, whether or not the event shows any of it.
    pub alive: bool,
    pub reasoning_finished: bool,
    pub opaque: Option<Value>,
    pub opaque_patches: Vec<OpaquePatch>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Complete {
    pub response: Value,
    #[serde(default)]
    pub done: Option<bool>,
    pub opaque: Option<Value>,
}

/// Authentication is applied by the host; the codec never receives the secret.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Auth {
    pub header: String,
    pub prefix: String,
    pub headers: std::collections::BTreeMap<String, String>,
}
impl Default for Auth {
    fn default() -> Self {
        Self {
            header: "authorization".into(),
            prefix: "Bearer ".into(),
            headers: Default::default(),
        }
    }
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct OpaquePatch {
    pub path: String,
    pub value: Value,
    #[serde(default)]
    pub append: bool,
}
