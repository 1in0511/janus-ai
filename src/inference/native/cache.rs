//! Marks for the services that cache a request only as far as marks in it say, and read a
//! later one from the cache as far as it begins with the same blocks.
use serde_json::{Map, Value, json};

const KEY: &str = "cache_control";
/// How many marks a request may carry. With one more the service refuses it.
pub(super) const MARKS: usize = 4;

pub(super) fn ephemeral() -> Value {
    json!({"type":"ephemeral"})
}

/// Marks the last of `blocks` that can carry a mark, if any. Thinking cannot, and a blank
/// text is refused with one.
pub(super) fn mark(blocks: &mut [Value]) -> bool {
    let takes_mark = |block: &&mut Value| match block["type"].as_str() {
        Some("text") => block["text"].as_str().is_some_and(|t| !t.trim().is_empty()),
        Some("image" | "document" | "tool_result" | "tool_use") => true,
        _ => false,
    };
    let last = blocks.iter_mut().rev().find(takes_mark);
    last.map(|block| block[KEY] = ephemeral()).is_some()
}

/// Marks the end of the conversation, up to where the next request of a tool loop repeats
/// this one. Of the marks set before, the latest are kept, `most` in all.
pub(super) fn mark_end(messages: &mut [Value], most: usize) {
    let mut contents = messages.iter_mut().rev().filter_map(content);
    contents.any(|blocks| mark(blocks));
    let mut marked = marked(messages.iter_mut().filter_map(content).flatten());
    let extra = marked.len().saturating_sub(most);
    for block in &mut marked[..extra] {
        block.remove(KEY);
    }
}

/// Gives the marks in `body` what the service's own parameters set for the whole request,
/// as how long the cache lives; null takes them out. The service marks the end of such a
/// request itself, so none is left there.
pub(crate) fn follow(body: &mut Value, own: &Value) {
    let mut marks = Vec::new();
    for (part, value) in body.as_object_mut().into_iter().flatten() {
        let Some(items) = value.as_array_mut() else {
            continue;
        };
        match part.as_str() {
            "system" => marks.extend(marked(items.iter_mut())),
            "messages" => {
                let mut found = marked(items.iter_mut().filter_map(content).flatten());
                if let Some(end) = found.pop() {
                    end.remove(KEY);
                }
                marks.extend(found);
            }
            _ => {}
        }
    }
    for block in marks {
        if own.is_null() {
            block.remove(KEY);
        } else {
            block.insert(KEY.into(), own.clone());
        }
    }
}

/// The blocks or parts of `message`, where its content is a list.
fn content(message: &mut Value) -> Option<&mut Vec<Value>> {
    message.get_mut("content")?.as_array_mut()
}

/// Those of `blocks` that carry a mark.
fn marked<'a>(blocks: impl Iterator<Item = &'a mut Value>) -> Vec<&'a mut Map<String, Value>> {
    blocks
        .filter_map(Value::as_object_mut)
        .filter(|block| block.contains_key(KEY))
        .collect()
}
