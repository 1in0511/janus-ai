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

/// What the user answered to the model's questions, as words of theirs, where a tool
/// result holds the answers: a request that leaves the tool round out keeps them.
pub(crate) fn answers_note(output: &str) -> Option<String> {
    let value = serde_json::from_str::<Value>(output).ok()?;
    let listed = |key: &str| value.get(key).is_some_and(Value::is_array);
    (listed("questions") && listed("answers"))
        .then(|| format!("My answers to your earlier questions: {value}"))
}

#[derive(Clone, Debug, Hash)]
pub(crate) struct Replay {
    pub turn: RecordedTurn,
    pub results: Vec<String>,
}

/// The largest tool result a chat without a workspace sends whole; a larger one keeps
/// its head and tail, in the request that called it and in every later one.
pub(crate) const RESULT_BYTES: usize = 32 * 1024;

/// What a tool result says of a picture sent after its round.
pub(crate) const PICTURE_FOLLOWS: &str = ": it follows in the next message]";
/// What it says once the picture is no longer sent, in later requests.
pub(crate) const PICTURE_SENT_BEFORE: &str =
    ": it was shown when the tool ran and is no longer sent]";

/// `output` whole, or its head and tail when it is longer than `RESULT_BYTES`.
pub(crate) fn clipped(output: &str) -> String {
    clipped_to(output, RESULT_BYTES)
}

/// `output` whole, or its head and tail when it is longer than `bytes`.
pub(crate) fn clipped_to(output: &str, bytes: usize) -> String {
    if output.len() <= bytes {
        return output.to_owned();
    }
    let boundary = |mut at: usize| {
        while !output.is_char_boundary(at) {
            at -= 1;
        }
        at
    };
    let head = boundary(bytes * 3 / 4);
    let tail = boundary(output.len() - bytes / 4).max(head);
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
