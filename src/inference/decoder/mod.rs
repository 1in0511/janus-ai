#[cfg(test)]
#[cfg(test)]
use super::protocol::Api;
mod canonical;
mod framing;
mod inline;
mod text;

pub(super) use text::response_text;

/// The key in a turn's provider output for thinking the model wrote inside its reply.
pub(crate) const INLINE_THINKING: &str = "janus_inline_thinking";

/// The most requests made for the rest of one reply.
const MAX_PARTS: usize = 8;

use super::{
    Result,
    reasoning::Reasoning,
    types::{ToolCall, Turn},
    usage::TokenUsage,
};
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub(super) struct Decoder {
    codec: super::codec::Codec,
    framer: framing::Framer,
    pub(super) done: bool,
    pub(super) finish_reason: Option<String>,
    pub(super) error: Option<String>,
    /// The service's error says to try again later (overloaded, rate limited, down).
    pub(super) error_transient: bool,
    /// The service's error says the request was too long for the model.
    pub(super) error_context_limit: bool,
    /// The service's error says the model's answer was unusable, as a malformed call.
    pub(super) error_unusable: bool,
    pub(super) tool_calls: BTreeMap<u64, ToolCall>,
    /// Which of `tool_calls` a Chat Completions delta's index stands for now.
    call_slots: std::collections::HashMap<u64, u64>,
    reasoning: Reasoning,
    inline: inline::Inline,
    /// The thinking taken out of the reply, which goes back to the same model with it.
    inline_thinking: String,
    usage: TokenUsage,
    /// The usage of the requests before this one that the reply was written in.
    usage_before: Option<TokenUsage>,
    /// How many requests for the rest of the reply were made.
    parts: usize,
    pub(super) generated_bytes: usize,
    /// Events that arrived while the model was thinking, most of them showing nothing.
    pub(super) alive_events: u64,
    /// Whether the latest event was one of them.
    pub(super) thinking_open: bool,
    pub(super) reasoning_bytes: usize,
    pub(super) reasoning_finished: bool,
}

impl Decoder {
    #[cfg(test)]
    pub(super) fn new(api: Api) -> Self {
        let settings = super::tests::support::codec_settings(api);
        let mut codec = super::codec::Codec::new(&settings).unwrap();
        codec
            .request(&settings, &json!({"messages":[],"stream":true}))
            .unwrap();
        Self::with_codec(codec)
    }
    pub(super) fn with_codec(codec: super::codec::Codec) -> Self {
        Self {
            codec,
            framer: Default::default(),
            done: false,
            finish_reason: None,
            error: None,
            error_transient: false,
            error_context_limit: false,
            error_unusable: false,
            tool_calls: Default::default(),
            call_slots: Default::default(),
            reasoning: Default::default(),
            inline: Default::default(),
            inline_thinking: String::new(),
            usage: Default::default(),
            usage_before: None,
            parts: 0,
            generated_bytes: 0,
            alive_events: 0,
            thinking_open: false,
            reasoning_bytes: 0,
            reasoning_finished: false,
        }
    }

    pub(super) fn convert_complete(&mut self, value: Value) -> Result<Value> {
        self.codec.complete(value)
    }

    pub(super) fn thinking(&self) -> String {
        self.reasoning.text()
    }

    pub(super) fn take_thinking_update(&mut self) -> Option<crate::domain::execution::TextUpdate> {
        self.reasoning.take_update()
    }

    pub(super) fn into_turn(mut self, mut text: String) -> Turn {
        let mut thinking = self.thinking();
        // Only for a reply that did not open the tag itself, from a service that sent
        // no thinking of its own.
        if !self.inline.opened()
            && thinking.trim().is_empty()
            && let Some((before, after)) = inline::closed_only(&text)
        {
            thinking = before.to_owned();
            self.inline_thinking = before.to_owned();
            text = after.to_owned();
        }
        let thinking_note = self.codec.note();
        let usage = match self.usage_before {
            Some(before) => before.then(self.usage),
            None => self.usage,
        };
        let usage = if self.codec.bills_in_dollars() {
            usage
        } else {
            usage.without_cost()
        };
        let mut output = Vec::new();
        if let Some(opaque) = self.codec.opaque {
            output.push(serde_json::json!({"janus_provider_output":opaque}));
            output.extend(self.codec.binding);
        }
        let inline = self.inline_thinking.trim();
        if !inline.is_empty() {
            output.push(serde_json::json!({ INLINE_THINKING: inline }));
        }
        Turn {
            service_id: None,
            origin: None,
            text,
            calls: self
                .tool_calls
                .into_iter()
                .map(|(index, mut call)| {
                    call.index = index;
                    call
                })
                .collect(),
            output,
            reasoning_content: self.reasoning.content,
            thinking,
            thinking_note,
            usage,
            finish_reason: self.finish_reason,
            unfinished: None,
        }
    }

    pub(super) fn capture_complete(&mut self, value: &Value) {
        self.capture_canonical_complete(value);
        self.done = self
            .codec
            .complete_done
            .unwrap_or(self.finish_reason.is_some());
    }

    /// The request for the rest of a reply that the service wrote only a part of, if it is
    /// one and has not gone on for too long; see `Codec::rest`.
    pub(super) fn rest(
        &mut self,
        settings: &crate::domain::Settings,
        body: &Value,
    ) -> Result<Option<crate::inference::wire_types::WireRequest>> {
        if self.parts >= MAX_PARTS {
            return Ok(None);
        }
        self.codec.rest(settings, body)
    }

    pub(super) fn codec(&self) -> &super::codec::Codec {
        &self.codec
    }

    /// Reads on with the answer to that request.
    pub(super) fn read_on(&mut self) {
        self.parts += 1;
        self.done = false;
        self.finish_reason = None;
        self.framer = Default::default();
        let part = std::mem::take(&mut self.usage);
        self.usage_before = Some(match self.usage_before {
            Some(before) => before.then(part),
            None => part,
        });
    }

    pub(super) fn feed(&mut self, bytes: &[u8]) -> Result<Vec<String>> {
        self.framer.push(bytes)?;
        let mut output = Vec::new();
        while let Some(frame) = self
            .framer
            .next(self.codec.framing == crate::inference::wire_types::Framing::Ndjson)?
        {
            let value = match frame {
                framing::Frame::Value(v) => v,
                framing::Frame::Done => json!({"janus_stream_done":true}),
            };
            let event = self.codec.event(value)?;
            for value in event.events {
                output.extend(self.canonical_event(&value)?);
            }
            self.done = event.done;
            self.thinking_open = event.alive;
            self.alive_events += u64::from(event.alive);
            self.reasoning_finished |= event.reasoning_finished;
            if self.done || self.error.is_some() {
                break;
            }
        }
        if self.done {
            let split = self.inline.finish();
            self.take_split(split, &mut output);
        }
        Ok(output)
    }

    /// Whether the event that failed to be read stops partway, as one the connection cut
    /// off does, rather than being whole but unreadable.
    pub(super) fn cut_off(&self) -> bool {
        self.framer.cut
    }

    /// A whole reply's text, with thinking written at its start taken out.
    pub(super) fn split_complete(&mut self, text: String) -> String {
        let mut output = Vec::new();
        let split = self.inline.push(&text);
        self.take_split(split, &mut output);
        let split = self.inline.finish();
        self.take_split(split, &mut output);
        output.concat()
    }

    /// Sends the reply's part of `split` out and keeps its thinking.
    fn take_split(&mut self, split: inline::Split, output: &mut Vec<String>) {
        self.reasoning_bytes += self.reasoning.append_inline(&split.thinking);
        self.inline_thinking.push_str(&split.thinking);
        self.reasoning_finished |= split.closed;
        if !split.reply.is_empty() {
            output.push(split.reply);
        }
    }
    pub(super) fn finish_stream(&mut self) -> Result<Vec<String>> {
        if self.done {
            return Ok(vec![]);
        }
        let event = self.codec.event(json!({"janus_stream_eof":true}))?;
        let mut output = Vec::new();
        for value in event.events {
            output.extend(self.canonical_event(&value)?);
        }
        self.done = event.done;
        self.reasoning_finished |= event.reasoning_finished;
        if self.done {
            let split = self.inline.finish();
            self.take_split(split, &mut output);
        }
        Ok(output)
    }
}

#[cfg(test)]
impl Default for Decoder {
    fn default() -> Self {
        Self::new(Api::Chat)
    }
}
