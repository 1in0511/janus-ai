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
    // As much as the request asks for: Claude thinking adaptively is given 32K.
    let reserve = settings.max_output_tokens.map_or_else(
        || {
            let usual = (window / 4).min(8192);
            inference::requested_output(&settings.connection)
                .map_or(usual, |n| usual.max(n as usize))
        },
        |v| v as usize,
    );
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

/// Approximate input tokens of a request body, with pictures and documents counted as
/// the model counts them rather than as the text of their base64 data.
pub(in crate::agent) fn body_tokens(body: &Value) -> usize {
    request_size(body).tokens
}

pub(in crate::agent) use budget::{IMAGE_TOKENS, calibrate, calibration};

/// Reject a request body the model could not accept, and return its estimated
/// input tokens.
pub(super) fn validate_packet(settings: &Settings, body: &Value) -> Result<usize, String> {
    let size = request_size(body);
    if size.bytes > MAX_REQUEST_BYTES
        || budget::counted(settings, size.tokens) > input_limit(settings)
    {
        return Err(t!("本次请求超出模型的上下文上限，请减少材料或选择更大上下文的模型。", "This request exceeds the model's context limit. Reduce the material or choose a model with a larger context.").into());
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

/// A chat without a workspace sends its whole history while it fits the model's window.
/// Once it outgrows it, the first exchange, where a conversation's setup is usually
/// given, and the newest exchanges that fit are sent, and the system message says how
/// many messages between them were left out. Nothing is deleted from the chat. A history
/// that cannot fit even so is returned whole, for the size check to report.
///
/// With `tools`, the tool list goes in every request too, and room is left for what the
/// calls return.
pub(super) fn fit(
    settings: &Settings,
    messages: Vec<Message>,
    tools: Option<&Value>,
) -> Vec<Message> {
    let reserve = tools.map_or(0, |_| (input_limit(settings) / 8).min(4096));
    match fit_within(settings, messages, tools, reserve) {
        Ok(messages) => messages,
        // The room kept for results is the first to give way.
        Err(messages) if reserve > 0 => {
            fit_within(settings, messages, tools, 0).unwrap_or_else(|messages| messages)
        }
        Err(messages) => messages,
    }
}

/// `fit` with `reserve` tokens kept free; the messages back as they were when no cut fits.
fn fit_within(
    settings: &Settings,
    messages: Vec<Message>,
    tools: Option<&Value>,
    reserve: usize,
) -> Result<Vec<Message>, Vec<Message>> {
    use crate::domain::Role;
    let limit = input_limit(settings);
    let fits_in = |messages: &[Message]| {
        let mut body = inference::request_body(settings, messages);
        if let Some(tools) = tools {
            body["tools"] = tools.clone();
        }
        let size = request_size(&body);
        size.bytes <= MAX_REQUEST_BYTES && budget::counted(settings, size.tokens) + reserve <= limit
    };
    if fits_in(&messages) {
        return Ok(messages);
    }
    let system = messages
        .iter()
        .take_while(|m| m.role == Role::System)
        .count();
    let starts: Vec<usize> = (system..messages.len())
        .filter(|&i| messages[i].role == Role::User)
        .collect();
    let Some(&current) = starts.last() else {
        return Err(messages);
    };
    let second = starts.get(1).copied().unwrap_or(current);
    let build = |head: bool, tail: usize| {
        let kept = if head { second } else { system };
        let mut out: Vec<Message> = messages[..system].to_vec();
        let note = format!(
            "[{} earlier messages of this conversation are not included: it has grown longer \
             than the model's context window.]",
            tail - kept
        );
        match out.first_mut() {
            Some(first) => {
                first.content.push_str("\n\n");
                first.content.push_str(&note);
            }
            None => out.push(Message::text(Role::System, note)),
        }
        if head {
            out.extend_from_slice(&messages[system..second]);
        }
        out.extend_from_slice(&messages[tail..]);
        out
    };
    for head in [true, false] {
        // Later starts send fewer messages, so the earliest start that fits is found by
        // bisection.
        let options: Vec<usize> = starts
            .iter()
            .copied()
            .filter(|&start| {
                if head {
                    start >= second
                } else {
                    start > system
                }
            })
            .collect();
        let fits = |index: usize| fits_in(&build(head, options[index]));
        let Some(last) = options.len().checked_sub(1) else {
            continue;
        };
        if !fits(last) {
            continue;
        }
        let (mut low, mut high) = (0, last);
        while low < high {
            let middle = (low + high) / 2;
            if fits(middle) {
                high = middle;
            } else {
                low = middle + 1;
            }
        }
        crate::trace::event(
            || serde_json::json!({"event":"history_fitted","kept_head":head,"from":options[low]}),
        );
        return Ok(build(head, options[low]));
    }
    Err(messages)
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
                    budget::calibrate(settings, estimate, tokens as usize);
                }
                Ok(turn)
            }
            Err(error) => {
                // Longer than the service takes, as it counts: from now on at least a
                // quarter more than estimated is counted, so the next fit leaves room.
                if error.contains(inference::CONTEXT_LIMIT_TAG) {
                    let counted = budget::counted(settings, estimate).max(estimate);
                    budget::calibrate(settings, estimate, counted + counted / 4);
                }
                self.publish_usage(settings, live.tokens(), source);
                Err(error)
            }
        }
    }
}

pub(super) type ModelEvent<'a> = janus::core::ModelEvent<'a, Turn, inference::TurnProgress>;
