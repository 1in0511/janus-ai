//! Claude's newer models bind each thinking block to the conversation before it: the
//! system prompt, the tools and every earlier message. A request that sends a block back
//! after any of that changed is refused ("The block is bound to a different
//! conversation"). Janus changes it in the middle of a request, when older rounds fold
//! into labels or older pictures are left out, so each reply records a digest of the
//! request that produced it, and a later request leaves out the thinking from the first
//! round whose conversation changed on, as the API's own `drop_block` does. Thinking
//! removed from the end of the chain this way is what the API allows.
use serde_json::Value;
use sha2::{Digest, Sha256};

/// The output entry that holds the digest of the request a reply answered.
pub(crate) const PREFIX: &str = "janus_prefix";
/// Marks, while a request is built, an assistant message with the digest of its own.
pub(super) const MARK: &str = "_janus_prefix";

/// Whether replies of `service` are checked this way: Claude with adaptive thinking.
/// Claude with a thinking budget is not bound, and refuses a tool round whose own
/// thinking is not sent back.
pub(crate) fn binds(service: &super::model::ModelService) -> bool {
    service.model.to_ascii_lowercase().contains("claude-")
        && super::reasoning::profile(&service.policy()).is_some_and(|profile| {
            profile.kind == super::reasoning::ReasoningKind::AnthropicAdaptive
        })
}

fn thinking(block: &Value) -> bool {
    matches!(
        block["type"].as_str(),
        Some("thinking" | "redacted_thinking")
    )
}

/// `value` without the cache breakpoints, which move with every request.
fn uncached(value: &Value) -> Value {
    match value {
        Value::Object(map) => Value::Object(
            map.iter()
                .filter(|(key, _)| *key != "cache_control" && *key != MARK)
                .map(|(key, value)| (key.clone(), uncached(value)))
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.iter().map(uncached).collect()),
        other => other.clone(),
    }
}

/// The digest of the conversation before each message of `body`, and after the last:
/// the system prompt, the tools and the messages, with their thinking left out, as a
/// block's own binding leaves out the thinking before it.
pub(crate) fn prefixes(body: &Value) -> Vec<String> {
    let mut hasher = Sha256::new();
    hasher.update(uncached(&body["system"]).to_string());
    hasher.update([0]);
    hasher.update(uncached(&body["tools"]).to_string());
    let mut digests = Vec::new();
    let finish = |hasher: &Sha256| format!("{:x}", hasher.clone().finalize())[..32].to_owned();
    for message in body["messages"].as_array().into_iter().flatten() {
        digests.push(finish(&hasher));
        let mut message = uncached(message);
        if let Some(blocks) = message["content"].as_array_mut() {
            blocks.retain(|block| !thinking(block));
        }
        hasher.update([0]);
        hasher.update(message.to_string());
    }
    digests.push(finish(&hasher));
    digests
}

/// Leaves out the thinking of every assistant message from the first whose
/// conversation is not the one it was written in, by the digest it was marked with; and
/// takes the marks out.
pub(super) fn unbind(body: &mut Value) {
    let digests = prefixes(body);
    let Some(messages) = body["messages"].as_array_mut() else {
        return;
    };
    let mut changed = false;
    for (message, digest) in messages.iter_mut().zip(digests) {
        let Some(fields) = message.as_object_mut() else {
            continue;
        };
        if let Some(mark) = fields.remove(MARK) {
            changed |= mark.as_str() != Some(digest.as_str());
        }
        if changed && let Some(blocks) = fields.get_mut("content").and_then(Value::as_array_mut) {
            blocks.retain(|block| !thinking(block));
        }
    }
}

/// Leaves out all thinking sent back, for a service that refused a block as bound to
/// another conversation where no recorded digest showed the change.
pub(crate) fn unbind_all(body: &mut Value) {
    for message in body["messages"].as_array_mut().into_iter().flatten() {
        if let Some(blocks) = message["content"].as_array_mut() {
            blocks.retain(|block| !thinking(block));
        }
    }
}

/// The digest an assistant reply to `history`'s turn `index` recorded, if any.
pub(super) fn recorded(history: &Value, index: usize) -> Option<String> {
    history.get(index)?["output"]
        .as_array()?
        .iter()
        .find_map(|output| output[PREFIX].as_str())
        .map(str::to_owned)
}
