mod budget;
mod cache;
mod prepare;
mod refusal;
pub(super) use cache::{Cache, cache};
pub(super) use prepare::messages as prepare_messages;
#[cfg(test)]
mod tests;

mod usage;
pub(super) use usage::{expected_usage, plain_frame, publish, turn_usage};

use super::tools::Interaction;
use crate::{
    domain::{Message, Settings},
    inference::{self, Turn},
};
use budget::request_size;
use janus_context::{Gap, history_gap, settled_start};
use serde_json::Value;

/// Input tokens a single request may use: the model's input limit, less the room
/// reserved for its output.
pub(in crate::agent) fn input_limit(settings: &Settings) -> usize {
    let requested = if settings.max_output_tokens.is_none() {
        inference::requested_output(&settings.connection)
    } else {
        None
    };
    janus_context::input_limit(
        settings.context_window() as usize,
        settings
            .detected_context()
            .and_then(|v| v.input)
            .map(|n| n as usize),
        settings.max_output_tokens.map(|n| n as usize),
        requested.map(|n| n as usize),
    )
}

pub(in crate::agent) use janus_context::text_tokens as estimate_tokens;

/// Approximate input tokens of a request body, with pictures and documents counted as
/// the model counts them rather than as the text of their base64 data.
pub(in crate::agent) fn body_tokens(body: &Value) -> usize {
    request_size(body).tokens
}

pub(in crate::agent) use budget::{IMAGE_TOKENS, calibrate, calibration, refused};

/// Reject a request body the model could not accept, and return its estimated
/// input tokens.
pub(super) fn validate_packet(body: &Value, limit: usize, scale: f64) -> Result<usize, String> {
    let size = request_size(body);
    if !size.fits(limit, 0, scale) {
        return Err(t!("本次请求超出模型的上下文上限，请减少材料或选择更大上下文的模型。", "This request exceeds the model's context limit. Reduce the material or choose a model with a larger context.").into());
    }
    Ok(size.tokens)
}

/// Build the provider-neutral request body and check it fits.
fn frame(settings: &Settings, messages: &[Message], scale: f64) -> Result<(Value, usize), String> {
    let body = inference::request_body(settings, messages);
    let estimate = validate_packet(&body, input_limit(settings), scale)?;
    crate::trace::event(|| serde_json::json!({"event":"request_frame","messages":messages.len()}));
    Ok((body, estimate))
}

/// A chat without a workspace sends its whole history while it fits the model's window.
/// Once it outgrows it, the first exchange, where a conversation's setup is usually
/// given, and the newest exchanges that fit are sent, with a note between them that says
/// how many messages were left out. Several go at once, so that the messages after that
/// only add to the request before. Nothing is deleted from the chat. A history that
/// cannot fit even so is returned whole, for the size check to report.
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
    // All candidates in a binary search need the same scale, even if a
    // concurrent chat receives a usage report while we are encoding them.
    let scale = calibration(settings);
    let fits_in = |messages: &[Message]| {
        let mut body = inference::request_body(settings, messages);
        if let Some(tools) = tools {
            body["tools"] = tools.clone();
        }
        request_size(&body).fits(limit, reserve, scale)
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
    let build = |Gap { start, end }: Gap| {
        let mut out: Vec<Message> = messages[..start].to_vec();
        let mut next = messages[end].clone();
        // Beside the request after the gap: the system text stays as it was sent before.
        next.content = format!(
            "[Note from the app, not the user: {} earlier messages of this conversation are not \
             included here, because it has grown longer than the model's context window.]\n\n{}",
            end - start,
            next.content
        );
        out.push(next);
        out.extend_from_slice(&messages[end + 1..]);
        out
    };
    let settled = || {
        let size = |part: &[Message]| request_size(&inference::request_body(settings, part)).tokens;
        let empty = size(&[]);
        let fixed =
            size(&messages[..system]) + tools.map_or(0, |t| estimate_tokens(&t.to_string()));
        let ends = starts.iter().skip(1).copied().chain([messages.len()]);
        let exchanges: Vec<usize> = starts
            .iter()
            .zip(ends)
            .map(|(&start, end)| size(&messages[start..end]) - empty)
            .collect();
        // The note and the seams between the parts take a little.
        let room = (limit.saturating_sub(reserve) as f64 * scale) as usize;
        let room = room.saturating_sub(fixed + 64 + room / 64);
        // A first exchange that would take most of it goes as well.
        let kept = usize::from(*exchanges.first()? <= room / 2);
        let first = exchanges[..kept].iter().sum();
        let gap = Gap {
            start: *starts.get(kept)?,
            end: *starts.get(kept + settled_start(first, &exchanges[kept..], room))?,
        };
        (gap.start < gap.end && fits_in(&build(gap))).then_some(gap)
    };
    // A single exchange can take more than is left: then the longest history that fits is
    // looked for.
    let Some(gap) = settled().or_else(|| history_gap(system, &starts, |gap| fits_in(&build(gap))))
    else {
        return Err(messages);
    };
    crate::trace::event(
        || serde_json::json!({"event":"history_fitted","kept_head":gap.start > system,"from":gap.end}),
    );
    Ok(build(gap))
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
        let scale = calibration(settings);
        let (mut body, _) = frame(settings, &self.messages, scale)?;
        if let Some(interaction) = self.interaction {
            body["_janus_cache_key"] =
                serde_json::json!(inference::cache_key(settings, interaction.chat));
        }
        let size = request_size(&body);
        emit(janus::core::ModelEvent::AttemptStarted);
        let estimate = size.tokens;
        let source = self.usage_source();
        let estimated_input = self.estimate(estimate);
        let sent = self.frame(scale);
        self.publish_usage(settings, estimated_input, source, &sent);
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
                            self.publish_usage(settings, tokens, source, &sent);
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
                self.completed_usage(settings, &turn, estimated_input, sent);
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
                    refused(settings, estimate, scale, &error);
                }
                self.publish_usage(settings, live.tokens(), source, &sent);
                Err(error)
            }
        }
    }
}

pub(super) type ModelEvent<'a> = janus::core::ModelEvent<'a, Turn, inference::TurnProgress>;
