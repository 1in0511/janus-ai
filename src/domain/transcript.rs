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
    /// What it says it is doing where its text is empty: some models write their
    /// progress as thinking.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

impl RecordedTurn {
    /// The model's own words beside its calls.
    pub(crate) fn said(&self) -> &str {
        if self.text.trim().is_empty() {
            self.note.as_deref().unwrap_or_default()
        } else {
            &self.text
        }
    }
}

/// What a tool result without a confirmed end says to the model.
pub(crate) fn unconfirmed(last_progress: Option<&str>) -> String {
    let mut result = serde_json::json!({
        "error": "No confirmed result was recorded. The action may have been interrupted after producing side effects. Inspect the current state before deciding whether to repeat it.",
        "execution_status": "unknown",
    });
    if let Some(progress) = last_progress.filter(|progress| !progress.is_empty()) {
        result["last_progress"] = progress.into();
    }
    result.to_string()
}

/// The model's questions with the user's answers, out of the call that asked them and its
/// result; earlier versions wrote the questions in the result too. A result that holds
/// anything else is another tool's.
pub(crate) fn answered(arguments: &Value, output: &Value) -> Option<Value> {
    let ours = ["questions", "answers", "skipped", "note"];
    let mut answered = output.as_object()?.clone();
    if !answered.keys().all(|name| ours.contains(&name.as_str())) {
        return None;
    }
    // What Janus says of the call is no word of the user's.
    answered.remove("note");
    if let Some(questions) = arguments.get("questions") {
        answered.entry("questions").or_insert(questions.clone());
    }
    let listed = |name: &str| answered.get(name).is_some_and(Value::is_array);
    (listed("questions") && listed("answers")).then(|| answered.into())
}

/// What the user answered to the model's questions, as words of theirs, where a call and
/// its result hold them: a request that leaves the tool round out keeps them.
pub(crate) fn answers_note(arguments: &str, output: &str) -> Option<String> {
    let parsed = |text: &str| serde_json::from_str::<Value>(text).unwrap_or_default();
    let answered = answered(&parsed(arguments), &parsed(output))?;
    Some(format!("My answers to your earlier questions: {answered}"))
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
    let head = janus_context::byte_floor(output, bytes * 3 / 4);
    let tail = janus_context::byte_floor(output, output.len() - bytes / 4);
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
