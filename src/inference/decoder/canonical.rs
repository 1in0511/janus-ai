//! The loop consumes only the SDK canonical message/delta contract.
use super::{Decoder, Result};
use serde_json::Value;

/// A finish reason under the name it has in Chat Completions, where a gateway passed on the
/// one Anthropic's or Google's format has for a reply cut off by its output limit.
fn finish_reason(reason: &str) -> String {
    match reason {
        "max_tokens" | "MAX_TOKENS" | "max_output_tokens" => "length",
        reason => reason,
    }
    .into()
}

impl Decoder {
    pub(super) fn capture_canonical_complete(&mut self, value: &Value) {
        self.finish_reason = value
            .pointer("/choices/0/finish_reason")
            .and_then(Value::as_str)
            .map(finish_reason);
        let message = &value["choices"][0]["message"];
        self.usage.capture(value);
        let bytes = self.reasoning.capture_complete(value);
        self.reasoning_bytes += bytes;
        self.generated_bytes += bytes;
        if let Some(calls) = message["tool_calls"].as_array() {
            for (index, call) in calls.iter().enumerate() {
                self.tool_calls
                    .insert(index as u64, crate::inference::types::tool_call(call));
            }
        }
    }
    pub(super) fn canonical_event(&mut self, value: &Value) -> Result<Vec<String>> {
        if value.get("error").is_some_and(|e| !e.is_null()) {
            self.error_transient = crate::inference::errors::transient(value);
            self.error_context_limit = crate::inference::errors::context_limit(value);
            self.error_unusable = crate::inference::errors::unusable(value);
            self.error = Some(
                crate::inference::errors::service_message(value).map_or_else(
                    || t!("模型协议返回错误", "The model protocol returned an error").to_owned(),
                    |message| message.into_owned(),
                ),
            );
            return Ok(vec![]);
        }
        // A later event may carry an empty reason beside the usage, which is no reason.
        if let Some(reason) = value
            .pointer("/choices/0/finish_reason")
            .and_then(Value::as_str)
            .filter(|reason| !reason.is_empty())
        {
            self.finish_reason = Some(finish_reason(reason));
        }
        let delta = &value["choices"][0]["delta"];
        self.usage.capture(value);
        let bytes = self.reasoning.capture_event(value);
        self.reasoning_bytes += bytes;
        self.generated_bytes += bytes;
        if let Some(calls) = delta["tool_calls"].as_array() {
            for call in calls {
                let index = self.call_slot(call);
                let entry = self.tool_calls.entry(index).or_default();
                let replace = call["replace"] == true;
                for (key, target) in [
                    ("id", &mut entry.id),
                    ("name", &mut entry.name),
                    ("arguments", &mut entry.arguments),
                ] {
                    let value = if key == "id" {
                        call.get(key)
                    } else {
                        call["function"].get(key)
                    };
                    if let Some(chunk) = value.and_then(Value::as_str) {
                        self.generated_bytes += chunk.len();
                        // No service splits an id or a name, while some repeat them
                        // with every part of the arguments.
                        if replace || key != "arguments" && !chunk.is_empty() {
                            *target = chunk.into();
                        } else {
                            target.push_str(chunk);
                        }
                    }
                }
            }
        }
        let mut texts = Vec::new();
        // A refusal may come beside empty content.
        if let Some(text) = delta["content"]
            .as_str()
            .filter(|s| !s.is_empty())
            .or_else(|| delta["refusal"].as_str().filter(|s| !s.is_empty()))
        {
            texts.push(text);
        }
        if let Some(parts) = delta["content"].as_array() {
            for part in parts.iter().filter(|p| p["type"] == "text") {
                if let Some(text) = part["text"].as_str().filter(|s| !s.is_empty()) {
                    texts.push(text);
                }
            }
        }
        let mut output = Vec::new();
        for text in texts {
            self.generated_bytes += text.len();
            let split = self.inline.push(text);
            self.take_split(split, &mut output);
        }
        Ok(output)
    }
}

impl Decoder {
    /// Which call a Chat Completions tool-call delta adds to. Its index names it, except
    /// that a delta under an index already in use that names a tool and has an id of its
    /// own starts another call, as from services that number parallel calls all 0; one
    /// with no index adds to the call with its id, or else to the latest one.
    fn call_slot(&mut self, call: &Value) -> u64 {
        let id = call["id"].as_str().filter(|id| !id.is_empty());
        let starts = call["function"]["name"]
            .as_str()
            .is_some_and(|name| !name.is_empty());
        let next = self
            .tool_calls
            .keys()
            .next_back()
            .map_or(0, |last| last.saturating_add(1));
        let Some(wire) = call["index"].as_u64() else {
            let known = id.and_then(|id| {
                self.tool_calls
                    .iter()
                    .find(|(_, known)| known.id == id)
                    .map(|(slot, _)| *slot)
            });
            return match (known, id, self.tool_calls.keys().next_back()) {
                (Some(slot), _, _) => slot,
                (None, Some(_), _) | (None, None, None) => next,
                (None, None, Some(last)) => *last,
            };
        };
        if call["replace"] == true {
            return wire;
        }
        let slot = match self.call_slots.get(&wire) {
            Some(&slot)
                if starts
                    && id.is_some_and(|id| {
                        self.tool_calls
                            .get(&slot)
                            .is_some_and(|known| !known.id.is_empty() && known.id != id)
                    }) =>
            {
                next
            }
            Some(&slot) => slot,
            None if self.tool_calls.contains_key(&wire) => next,
            None => wire,
        };
        self.call_slots.insert(wire, slot);
        slot
    }
}
