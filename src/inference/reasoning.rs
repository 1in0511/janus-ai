mod part;
mod updates;

use part::Part;
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Default)]
struct Item {
    summary: BTreeMap<u64, Part>,
    content: BTreeMap<u64, Part>,
}

#[derive(Default)]
pub(super) struct Reasoning {
    pub content: Option<String>,
    chat: Part,
    items: BTreeMap<u64, Item>,
    bytes: usize,
    published: Vec<(updates::Key, usize)>,
}

impl Reasoning {
    pub(super) fn capture_complete(&mut self, value: &Value) -> usize {
        let previous = self.bytes;
        let message = &value["choices"][0]["message"];
        if let Some(text) = message["reasoning_content"].as_str() {
            self.content = Some(text.into());
        }
        if let Some(text) = message["reasoning_content"]
            .as_str()
            .or_else(|| message["reasoning_text"].as_str())
        {
            self.bytes += self.chat.replace(text);
        }
        self.segments(message);
        self.bytes.saturating_sub(previous)
    }
    fn segments(&mut self, value: &Value) {
        if let Some(segments) = value["reasoning_segments"].as_array() {
            for segment in segments {
                let Some(text) = segment["text"].as_str() else {
                    continue;
                };
                let item = self
                    .items
                    .entry(segment["item"].as_u64().unwrap_or(0))
                    .or_default();
                let parts = if segment["kind"] == "content" {
                    &mut item.content
                } else {
                    &mut item.summary
                };
                let target = parts
                    .entry(segment["part"].as_u64().unwrap_or(0))
                    .or_default();
                if segment["replace"] == true {
                    self.bytes += target.replace(text);
                } else {
                    target.append(text);
                    self.bytes += text.len();
                }
            }
        }
    }
    /// Thinking the model wrote inside its reply; it shows like any other, but is not
    /// sent back as `reasoning_content`. Returns its length.
    pub(super) fn append_inline(&mut self, text: &str) -> usize {
        self.chat.append(text);
        self.bytes += text.len();
        text.len()
    }
    pub(super) fn capture_event(&mut self, value: &Value) -> usize {
        let previous = self.bytes;
        let delta = &value["choices"][0]["delta"];
        if let Some(text) = delta["reasoning_content"].as_str() {
            self.content.get_or_insert_default().push_str(text);
        }
        if let Some(text) = delta["reasoning_content"]
            .as_str()
            .or_else(|| delta["reasoning_text"].as_str())
        {
            self.chat.append(text);
            self.bytes += text.len();
        }
        self.segments(delta);
        self.bytes.saturating_sub(previous)
    }
}
