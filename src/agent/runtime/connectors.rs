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
        transcript::{RecordedCall, RecordedTurn, Replay},
    },
    inference,
};
use serde_json::{Value, json};

/// Rounds one request may take before it stops unfinished.
const MAX_ROUNDS: usize = 50;
/// The largest tool result sent whole; a larger one keeps its head and tail.
const RESULT_BYTES: usize = 32 * 1024;

pub(super) async fn run(
    settings: &Settings,
    mut messages: Vec<Message>,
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
    for round in 1..=MAX_ROUNDS {
        let mut body = inference::request_body(settings, &messages);
        body["tools"] = json!(specs);
        if let Some(interaction) = interaction {
            body["_janus_cache_key"] = json!(inference::cache_key(settings, interaction.chat));
        }
        let estimate = super::super::context::validate_packet(settings, &body)?;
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
            results.push(clipped(&result.output));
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
    }
    Err(tf!(
        "已达到单次请求的 {MAX_ROUNDS} 轮模型调用上限，任务未完成",
        "Reached the limit of {MAX_ROUNDS} model rounds for one request; the task is not finished"
    ))
}

/// `output` whole, or its head and tail when it is longer than `RESULT_BYTES`.
fn clipped(output: &str) -> String {
    if output.len() <= RESULT_BYTES {
        return output.to_owned();
    }
    let boundary = |mut at: usize| {
        while !output.is_char_boundary(at) {
            at -= 1;
        }
        at
    };
    let head = boundary(RESULT_BYTES * 3 / 4);
    let tail = boundary(output.len() - RESULT_BYTES / 4);
    format!(
        "{}\n[… {} bytes left out …]\n{}",
        &output[..head],
        tail - head,
        &output[tail..]
    )
}

#[cfg(test)]
mod tests;
