//! The loop consumes only the SDK canonical message/delta contract.
use super::{Decoder, Result};
use serde_json::Value;
impl Decoder {
    pub(super) fn capture_canonical_complete(&mut self, value: &Value) {
        self.finish_reason = value
            .pointer("/choices/0/finish_reason")
            .and_then(Value::as_str)
            .map(str::to_owned);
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
            self.error = Some(
                crate::inference::errors::service_message(value)
                    .unwrap_or(t!(
                        "模型协议返回错误",
                        "The model protocol returned an error"
                    ))
                    .into(),
            );
            return Ok(vec![]);
        }
        if let Some(reason) = value
            .pointer("/choices/0/finish_reason")
            .and_then(Value::as_str)
        {
            self.finish_reason = Some(reason.into());
        }
        let delta = &value["choices"][0]["delta"];
        self.usage.capture(value);
        let bytes = self.reasoning.capture_event(value);
        self.reasoning_bytes += bytes;
        self.generated_bytes += bytes;
        if let Some(calls) = delta["tool_calls"].as_array() {
            for call in calls {
                let index = call["index"]
                    .as_u64()
                    .ok_or(t!("工具调用缺少序号", "The tool call is missing its index"))?;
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
                        if replace {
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
