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

/// The largest tool result a chat without a workspace sends whole; a larger one keeps
/// its head and tail, in the request that called it and in every later one.
pub(crate) const RESULT_BYTES: usize = 32 * 1024;

/// `output` whole, or its head and tail when it is longer than `RESULT_BYTES`.
pub(crate) fn clipped(output: &str) -> String {
    if output.len() <= RESULT_BYTES {
        return output.to_owned();
    }
    let boundary = |mut at: usize| {
        while !output.is_char_boundary(at) {
            at -= 1;
        }
        at
    };
    let head = boundary(RESULT_BYTES * 3 / 4);
    let tail = boundary(output.len() - RESULT_BYTES / 4);
    format!(
        "{}\n[… {} bytes left out …]\n{}",
        &output[..head],
        tail - head,
        &output[tail..]
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_results_keep_their_head_and_tail() {
        let short = "short".repeat(10);
        assert_eq!(clipped(&short), short);
        let long = format!("{}{}", "页".repeat(RESULT_BYTES), "end");
        let clipped = clipped(&long);
        assert!(clipped.len() < RESULT_BYTES + 100);
        assert!(clipped.starts_with('页') && clipped.ends_with("end"));
        assert!(clipped.contains("bytes left out"));
    }
}
