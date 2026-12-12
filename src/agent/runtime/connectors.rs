//! A chat without a workspace whose MCP servers offer tools: the history goes out whole,
//! as for any such chat, with the servers' tools offered and each round's calls and
//! results added to it as they happen. Later requests send those rounds again from the
//! chat's record, as they do for every reply that called tools.
use super::{Reply, agent_loop::stream_round};
use crate::{
    agent::{SessionTools, reporter::Reporter, tools::Interaction},
    domain::{
        Message, Role, Settings,
        execution::StepUpdate,
        transcript::{RecordedCall, RecordedTurn, Replay, clipped},
    },
    inference,
};
use serde_json::{Value, json};

/// Rounds one request may take before it stops unfinished.
const MAX_ROUNDS: usize = 50;
/// Pictures the tools returned that are sent again with each round: the latest ones.
const MAX_IMAGES: usize = 4;

pub(super) async fn run(
    settings: &Settings,
    messages: Vec<Message>,
    tools: &SessionTools,
    interaction: Option<&Interaction>,
    reporter: &mut Reporter<impl FnMut(StepUpdate)>,
    reply: &mut impl FnMut(Reply),
) -> Result<(), String> {
    let specs: Vec<Value> = tools
        .definitions()
        .into_iter()
        .map(|definition| json!({"type": "function", "function": definition}))
        .collect();
    let specs = json!(specs);
    let mut messages = super::super::context::fit(settings, messages, Some(&specs));
    // This request's rounds start here.
    let first = messages.len();
    // Where the messages that carry the tools' pictures are, oldest first.
    let mut pictures: Vec<usize> = Vec::new();
    for round in 1..=MAX_ROUNDS {
        // Results that no longer fit the window give way, oldest first.
        let (body, estimate) = loop {
            let mut body = inference::request_body(settings, &messages);
            body["tools"] = specs.clone();
            if let Some(interaction) = interaction {
                body["_janus_cache_key"] = json!(inference::cache_key(settings, interaction.chat));
            }
            match super::super::context::validate_packet(settings, &body) {
                Ok(estimate) => break (body, estimate),
                Err(error) => {
                    if !leave_out_oldest(&mut messages[first..]) {
                        return Err(error);
                    }
                }
            }
        };
        reporter.model_started(round);
        let turn = stream_round(settings, &body, reporter, reply).await?;
        if let Some(interaction) = interaction {
            (interaction.emit)(crate::agent::Event::ContextUsage {
                chat: interaction.chat,
                request: interaction.request,
                usage: super::super::context::turn_usage(settings, &turn, estimate, false),
            });
        }
        if turn.calls.is_empty() {
            if let Err(error) = turn.validate_tool_text() {
                // Tool markup printed as prose is not a reply; it leaves nothing behind.
                if !turn.text.is_empty() {
                    reply(Reply::Retract(turn.text.len()));
                }
                return Err(error);
            }
            return Ok(());
        }
        let mut results = Vec::new();
        let mut images = Vec::new();
        for call in &turn.calls {
            reporter.tool_started(call);
            if tools.needs_approval(&call.name, interaction.map(|i| i.request)) {
                reporter.tool_waiting(call);
            }
            let result = tools
                .execute(&call.name, &call.arguments, interaction, |output| {
                    reporter.tool_output(call, output)
                })
                .await;
            let mut result = result;
            results.push(clipped(&result.output));
            if let Some(image) = result.image.take() {
                images.push((call.name.clone(), image));
            }
            reporter.tool_completed(call, result);
        }
        // What the next round says starts a paragraph of its own.
        if !turn.text.trim().is_empty() {
            reply(Reply::Text("\n\n".into()));
        }
        messages.push(Message {
            replay: Some(Replay {
                turn: RecordedTurn {
                    origin: turn.origin.clone(),
                    text: turn.text.clone(),
                    calls: turn
                        .calls
                        .iter()
                        .map(|call| RecordedCall {
                            index: call.index,
                            id: call.id.clone(),
                            name: call.name.clone(),
                            arguments: call.arguments.clone(),
                        })
                        .collect(),
                    output: turn.output.clone(),
                    reasoning: turn.reasoning_content.clone(),
                },
                results,
            }),
            attachments: Vec::new(),
            role: Role::Assistant,
            content: turn.text.clone(),
            reasoning_content: turn.reasoning_content.clone(),
        });
        if !images.is_empty() {
            let names: Vec<&str> = images.iter().map(|(name, _)| name.as_str()).collect();
            let text = format!(
                "The images these tools returned, in order: {}",
                names.join(", ")
            );
            pictures.push(messages.len());
            messages.push(Message {
                attachments: images.into_iter().map(|(_, image)| image).collect(),
                ..Message::text(Role::User, text)
            });
            keep_latest(&mut messages, &pictures);
        }
    }
    Err(tf!(
        "已达到单次请求的 {MAX_ROUNDS} 轮模型调用上限，任务未完成",
        "Reached the limit of {MAX_ROUNDS} model rounds for one request; the task is not finished"
    ))
}

/// What a result that no longer fits is sent as.
const RESULT_LEFT_OUT: &str = "[This result was left out to fit the model's context window. \
     Call the tool again if you need it.]";

/// Leaves out the oldest tool result or picture of this request's rounds still sent,
/// whether there was one.
fn leave_out_oldest(rounds: &mut [Message]) -> bool {
    for message in rounds {
        if let Some(replay) = &mut message.replay
            && let Some(result) = replay.results.iter_mut().find(|r| *r != RESULT_LEFT_OUT)
        {
            *result = RESULT_LEFT_OUT.into();
            return true;
        }
        if !message.attachments.is_empty() {
            message.attachments.clear();
            if !message.content.contains(LEFT_OUT) {
                message.content.push_str(LEFT_OUT);
            }
            return true;
        }
    }
    false
}

const LEFT_OUT: &str = "\n\nSome of these images are no longer sent: only the latest ones are.";

/// Leaves the pictures beyond the latest `MAX_IMAGES` out of the messages at `pictures`.
fn keep_latest(messages: &mut [Message], pictures: &[usize]) {
    let mut left = MAX_IMAGES;
    for &at in pictures.iter().rev() {
        let message = &mut messages[at];
        let kept = message.attachments.len().min(left);
        left -= kept;
        let dropped = message.attachments.len() - kept;
        if dropped > 0 {
            message.attachments.drain(..dropped);
            if !message.content.contains(LEFT_OUT) {
                message.content.push_str(LEFT_OUT);
            }
        }
    }
}

#[cfg(test)]
mod tests;
