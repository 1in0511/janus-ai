//! Persisted model decisions, separate from the presentation of a reply.
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Debug, Serialize, Deserialize, Hash)]
pub(crate) struct RecordedCall {
    pub index: u64,
    pub id: String,
    pub name: String,
    pub arguments: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, Hash)]
pub(crate) struct RecordedTurn {
    /// Binds signed/opaque provider blocks to the model and connection that issued them.
    pub origin: Option<String>,
    pub text: String,
    pub calls: Vec<RecordedCall>,
    pub output: Vec<Value>,
    pub reasoning: Option<String>,
}

#[derive(Clone, Debug, Hash)]
pub(crate) struct Replay {
    pub turn: RecordedTurn,
    pub results: Vec<String>,
}
