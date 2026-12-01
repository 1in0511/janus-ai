mod budget;
mod prepare;
pub(super) use prepare::messages as prepare_messages;
#[cfg(test)]
mod tests;

mod usage;
pub(super) use usage::turn_usage;

use super::tools::Interaction;
use crate::{
    domain::{Message, Settings},
    inference::{self, Turn},
};
use budget::{MAX_REQUEST_BYTES, request_size};
use serde_json::Value;

/// Input tokens a single request may use: the model's input limit, less the room
/// reserved for its output.
pub(in crate::agent) fn input_limit(settings: &Settings) -> usize {
    let window = settings.context_window() as usize;
    let reserve = settings
        .max_output_tokens
        .map_or((window / 4).min(8192), |v| v as usize);
    let input = settings
        .detected_context()
        .and_then(|v| v.input)
        .map_or(window, |v| v as usize);
    input.min(window.saturating_sub(reserve))
}

/// Approximate token count of model-facing text.
pub(in crate::agent) fn estimate_tokens(text: &str) -> usize {
    budget::text_tokens(text)
}

/// Reject a request body the model could not accept, and return its estimated
/// input tokens.
pub(super) fn validate_packet(settings: &Settings, body: &Value) -> Result<usize, String> {
    let size = request_size(body);
    if size.bytes > MAX_REQUEST_BYTES || size.tokens > input_limit(settings) {
        return Err("本次请求超出模型的上下文上限，请减少材料或选择更大上下文的模型。".into());
    }
    Ok(size.tokens)
}

/// Build the provider-neutral request body and check it fits.
fn frame(settings: &Settings, messages: &[Message]) -> Result<(Value, usize), String> {
    let body = inference::request_body(settings, messages);
    let estimate = validate_packet(settings, &body)?;
    crate::trace::event(|| serde_json::json!({"event":"request_frame","messages":messages.len()}));
    Ok((body, estimate))
}

pub(super) struct Context<'a> {
    messages: Vec<Message>,
    interaction: Option<&'a Interaction>,

    observed: Option<(usize, usize)>,
}

impl<'a> Context<'a> {
    pub(super) fn new(messages: Vec<Message>, interaction: Option<&'a Interaction>) -> Self {
        Self {
            messages,
            interaction,

            observed: None,
        }
    }
    fn estimate(&self, estimate: usize) -> usize {
        self.observed.map_or(estimate, |(previous, actual)| {
            estimate.max(actual.saturating_add(estimate.saturating_sub(previous)))
        })
    }

    pub(super) async fn turn(
        &mut self,
        settings: &Settings,
        emit: &mut dyn FnMut(ModelEvent<'_>),
    ) -> Result<Turn, String> {
        let (mut body, _) = frame(settings, &self.messages)?;
        if let Some(interaction) = self.interaction {
            body["_janus_cache_key"] =
                serde_json::json!(inference::cache_key(settings, interaction.chat));
        }
        let size = request_size(&body);
        emit(janus::core::ModelEvent::AttemptStarted);
        let estimate = size.tokens;
        let source = self.usage_source();
        let estimated_input = self.estimate(estimate);
        self.publish_usage(settings, estimated_input, source);
        let live = usage::StreamUsage::new(estimated_input);

        let events = std::cell::RefCell::new(&mut *emit);
        let id = crate::trace::next_invocation();
        crate::trace::event(|| {
            serde_json::json!({
                "event":"inference_start","invocation":id,
                "mode":"direct","reason":"direct_answer",
                "task":self.interaction.map(|i|i.request),
                "canonical_bytes":size.bytes,"capabilities":body["tools"].as_array().into_iter().flatten().filter_map(|t|t.pointer("/function/name").and_then(Value::as_str)).collect::<Vec<_>>()
            })
        });
        let result = crate::trace::INVOCATION
            .scope(
                id,
                inference::request_turn(
                    settings,
                    || body.clone(),
                    |text| {
                        if let Some(tokens) = live.delta(&text) {
                            self.publish_usage(settings, tokens, source);
                        }
                        (events.borrow_mut())(janus::core::ModelEvent::Text(text));
                    },
                    |progress| {
                        (events.borrow_mut())(janus::core::ModelEvent::Progress(progress));
                    },
                ),
            )
            .await;
        let reported = result.as_ref().ok().map(|turn| turn.usage);
        emit(janus::core::ModelEvent::AttemptFinished(
            result.as_ref().map_err(String::as_str),
        ));
        crate::trace::event(|| {
            serde_json::json!({
                "event":"inference_end","invocation":id,"success":result.is_ok(),
                "input_tokens":reported.and_then(|usage|usage.input_tokens()),
                "cached_tokens":reported.and_then(|usage|usage.cached_tokens()),
                "output_tokens":reported.and_then(|usage|usage.reported_output()),
                "reasoning_tokens":reported.and_then(|usage|usage.reported_reasoning())
            })
        });
        match result {
            Ok(turn) => {
                self.completed_usage(settings, &turn, estimated_input);
                if let Some(tokens) = turn.usage.input_tokens() {
                    self.observed = Some((estimate, tokens as usize));
                }
                Ok(turn)
            }
            Err(error) => {
                self.publish_usage(settings, live.tokens(), source);
                Err(error)
            }
        }
    }
}

pub(super) type ModelEvent<'a> = janus::core::ModelEvent<'a, Turn, inference::TurnProgress>;
