//! Anthropic's newer models bind each thinking block to what it was written after: the
//! system prompt, the tools, every earlier message, and the thinking block before it. A
//! request that sends one back somewhere else is refused ("The block is bound to a
//! different conversation"). Janus changes the conversation in the middle of a request,
//! when older rounds fold into labels or older pictures are left out, so each reply
//! records what it was written after, taken from the request as it was sent. A later
//! request sends the newest thinking that still stands where it was written, and before it
//! the run it followed, as far back as that stands too: thinking may be left out from
//! either end of a run, not from between. OpenRouter passes the signed blocks and the
//! refusal on in OpenAI's Chat format, so requests in that one are held to the same.
use super::model::Api;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// The output entry that records what a reply was written after: the digest of the
/// conversation, and with it, under `AFTER`, the last thinking block the request sent.
pub(crate) const PREFIX: &str = "janus_prefix";
/// The digest of that thinking block, empty where the request sent none. Replies recorded
/// by older versions have no such field.
const AFTER: &str = "janus_after";
/// Marks, while a request is built, an assistant message with its own record.
pub(super) const MARK: &str = "_janus_prefix";
/// Marks a message that ends a part of the conversation the next requests begin with
/// again, as the user's request does while the labels after it change. No service is sent
/// the mark: those that cache a request only up to marks of their own get one there.
pub(crate) const CACHE_POINT: &str = "_janus_cache_point";

/// Where a message in OpenAI's Chat format carries thinking: in signed blocks, and the same
/// as plain text.
const DETAILS: &str = "reasoning_details";
const THINKING: [&str; 3] = [DETAILS, "reasoning", "reasoning_content"];

/// Whether the replies of `service` are checked this way. The other models take all their
/// thinking back wherever it stands, and those that think within a budget refuse a tool
/// round without its own.
pub(crate) fn binds(service: &super::model::ModelService, api: Api) -> bool {
    matches!(api, Api::Anthropic | Api::Chat) && super::claude::checks_thinking(&service.model)
}

pub(super) fn thinking(block: &Value) -> bool {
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

fn finish(hasher: Sha256) -> String {
    format!("{:x}", hasher.finalize())[..32].to_owned()
}

/// The digest of the conversation before each message of `body`, and after the last:
/// the system prompt, the tools and the messages, with their thinking left out, as a
/// block's own binding leaves out the thinking before it.
fn prefixes(body: &Value) -> Vec<String> {
    let mut hasher = Sha256::new();
    hasher.update(uncached(&body["system"]).to_string());
    hasher.update([0]);
    hasher.update(uncached(&body["tools"]).to_string());
    let mut digests = Vec::new();
    for message in body["messages"].as_array().into_iter().flatten() {
        digests.push(finish(hasher.clone()));
        let mut message = uncached(message);
        leave_out(&mut message);
        hasher.update([0]);
        hasher.update(message.to_string());
    }
    digests.push(finish(hasher));
    digests
}

/// The digest of the last thinking block in `message`, by its signature or, where the
/// thinking is withheld, its data.
fn last_thinking(message: &Value) -> Option<String> {
    let listed = |field: &str| message[field].as_array().into_iter().flatten();
    let blocks = listed("content").filter(|block| thinking(block));
    let block = blocks.chain(listed(DETAILS)).next_back()?;
    let signature = block["signature"].as_str().or(block["data"].as_str());
    Some(finish(Sha256::new_with_prefix(signature.unwrap_or(""))))
}

/// The entry a reply to `body`, the request as it was sent, is recorded with.
pub(crate) fn record(body: &Value) -> Value {
    let after = body["messages"]
        .as_array()
        .and_then(|messages| messages.iter().rev().find_map(last_thinking));
    json!({ PREFIX: prefixes(body).pop(), AFTER: after.unwrap_or_default() })
}

/// Whether the request a reply was recorded with sent any thinking.
pub(crate) fn sent_thinking(record: &Value) -> bool {
    record[AFTER]
        .as_str()
        .is_some_and(|after| !after.is_empty())
}

/// A reply with thinking in a request being built.
struct Reply {
    message: usize,
    /// Whether what stands before it is what it was written after.
    unchanged: bool,
    last: String,
    after: String,
}

/// Leaves out the thinking that no longer stands where it was written, by the record each
/// reply was marked with, and takes the marks out.
pub(super) fn unbind(body: &mut Value) {
    let digests = prefixes(body);
    let Some(messages) = body["messages"].as_array_mut() else {
        return;
    };
    let mut replies: Vec<Reply> = Vec::new();
    // Whether every reply so far stands where it was written.
    let mut whole = true;
    for (index, (message, digest)) in messages.iter_mut().zip(digests).enumerate() {
        let mark = message
            .as_object_mut()
            .and_then(|fields| fields.remove(MARK))
            .unwrap_or_default();
        let Some(last) = last_thinking(message) else {
            continue;
        };
        let before = replies.last().map(|reply| reply.last.clone());
        let before = before.unwrap_or_default();
        // Without a record of the thinking before it, a reply is taken to follow all of
        // it, which holds only as long as nothing before it changed.
        let recorded = mark[AFTER].as_str().map(str::to_owned);
        let unchanged = (recorded.is_some() || whole)
            && mark[PREFIX].as_str().is_none_or(|prefix| prefix == digest);
        let after = recorded.unwrap_or_else(|| before.clone());
        whole &= unchanged;
        replies.push(Reply {
            message: index,
            unchanged,
            last,
            after,
        });
    }
    // From the newest back, each kept one names the one that must stand before it.
    let mut wanted: Option<String> = None;
    let mut ended = false;
    for reply in replies.into_iter().rev() {
        let next = wanted.as_ref().is_none_or(|wanted| *wanted == reply.last);
        if next && reply.unchanged && !ended {
            wanted = Some(reply.after);
            continue;
        }
        ended |= next && wanted.is_some();
        leave_out(&mut messages[reply.message]);
    }
}

/// Takes the thinking out of `message`.
fn leave_out(message: &mut Value) {
    let Some(fields) = message.as_object_mut() else {
        return;
    };
    THINKING.iter().for_each(|field| {
        fields.remove(*field);
    });
    if let Some(blocks) = fields.get_mut("content").and_then(Value::as_array_mut) {
        blocks.retain(|block| !thinking(block));
    }
}

/// Leaves out all thinking sent back, for a service that refused a block as bound to
/// another conversation where no record showed the change.
pub(crate) fn unbind_all(body: &mut Value) {
    for field in ["messages", "input"] {
        // OpenAI's Responses format has thinking as items of its own.
        let Some(items) = body.get_mut(field).and_then(Value::as_array_mut) else {
            continue;
        };
        items.retain(|item| item["type"] != "reasoning");
        items.iter_mut().for_each(leave_out);
    }
}

/// What the assistant reply to `history`'s turn `index` was recorded with, if anything.
pub(super) fn recorded(history: &Value, index: usize) -> Option<Value> {
    history.get(index)?["output"]
        .as_array()?
        .iter()
        .find(|output| output.get(PREFIX).is_some())
        .cloned()
}
