//! A chat without a workspace whose MCP servers offer tools: the history goes out whole,
//! as for any such chat, with the servers' tools offered and each round's calls and
//! results added to it as they happen. Later requests send those rounds again from the
//! chat's record, as they do for every reply that called tools.
use super::{
    Reply,
    agent_loop::{SAVE_NOW, WRAP_UP, same_call, stream_round},
    parts,
};
use crate::{
    agent::{SessionTools, context, reporter::Reporter, tools::Interaction},
    domain::{
        Message, Role, Settings,
        execution::StepUpdate,
        transcript::{RecordedCall, RecordedTurn, Replay, clipped, clipped_to},
    },
    inference,
};
use janus::core::Lock;
use janus_context::MAX_IMAGES;
use serde_json::{Value, json};

/// Rounds one request may take before it stops unfinished.
const MAX_ROUNDS: usize = 50;

/// How a request went: done, or refused by a model that takes no tools before anything
/// happened, to be sent again without them.
pub(super) enum Outcome {
    Done,
    NoTools,
}

pub(super) async fn run(
    settings: &Settings,
    messages: Vec<Message>,
    tools: &SessionTools,
    interaction: Option<&Interaction>,
    reporter: &mut Reporter<impl FnMut(StepUpdate)>,
    reply: &mut impl FnMut(Reply),
) -> Result<Outcome, String> {
    // Each request that goes without the tools says why, as the first did.
    if let Some(why) = refuses_tools(settings) {
        crate::agent::mcp::went_without_tools(&tools.mcp_root(), why);
        return Ok(Outcome::NoTools);
    }
    // A quarter of what the model takes in, however many tools there are.
    tools.set_room(context::input_limit(settings) / 4);
    let specs: Vec<Value> = tools
        .definitions()
        .into_iter()
        .map(|definition| json!({"type": "function", "function": definition}))
        .collect();
    let specs = json!(specs);
    let mut messages = context::fit(settings, messages, Some(&specs));
    if let Some(system) = messages.first_mut().filter(|m| m.role == Role::System) {
        system.content =
            system
                .content
                .replacen(crate::domain::NO_TOOLS, crate::domain::WITH_TOOLS, 1);
    }
    // This request's rounds start here.
    let mut first = messages.len();
    let offered = (
        specs.as_array().map_or(0, Vec::len),
        context::estimate_tokens(&specs.to_string()),
    );
    // What a call sends, for the meter: the request it is about comes before its rounds.
    let frame = |messages: &[Message], first: usize, round, scale| {
        context::plain_frame(messages, first.saturating_sub(1), offered, round, scale)
    };
    // Where the messages that carry the tools' pictures are, from `first`, oldest first.
    let mut pictures: Vec<usize> = Vec::new();
    // How many times in a row the reply reached the model's output limit, and what its
    // text ended with then.
    let mut cut_off = 0;
    let mut end: Option<String> = None;
    for round in 1..=MAX_ROUNDS {
        let last = round == MAX_ROUNDS;
        // The round before the last is told to save what it must, and the last to
        // reply without tools, as in a chat with a workspace.
        let closing = if last {
            Some(WRAP_UP)
        } else if round == MAX_ROUNDS - 1 {
            Some(SAVE_NOW)
        } else {
            None
        };
        let mut refitted = false;
        let part = end.take();
        let part = part.as_deref();
        let (turn, estimate) = loop {
            let scale = context::calibration(settings);
            let (body, estimate) = loop {
                let mut body = match closing {
                    Some(note) => {
                        let mut sent = messages.clone();
                        sent.push(Message::text(Role::User, note));
                        inference::request_body(settings, &sent)
                    }
                    None => inference::request_body(settings, &messages),
                };
                body["tools"] = specs.clone();
                if let Some(interaction) = interaction {
                    body["_janus_cache_key"] =
                        json!(inference::cache_key(settings, interaction.chat));
                }
                // Asked for each time: a refusal may have told of a shorter window.
                let input = context::input_limit(settings);
                match context::validate_packet(&body, input, scale) {
                    Ok(estimate) => break (body, estimate),
                    Err(error) => {
                        if !make_room(&mut messages, &mut first) {
                            return Err(error);
                        }
                    }
                }
            };
            let frame = frame(&messages, first, round, scale);
            let usage = context::expected_usage(settings, estimate, scale);
            context::publish(interaction, usage.with_frame(frame));
            reporter.model_started(round);
            let resolve = |calls: &mut [inference::ToolCall]| tools.resolve_names(calls);
            match stream_round(settings, &body, reporter, reply, !refitted, part, &resolve).await {
                Ok(turn) => break (turn, estimate),
                // A model that takes no tools says so at once; the request goes again without.
                Err(error) if round == 1 && tools_refused(&error) => {
                    crate::trace::event(|| json!({"event":"tools_refused","error":error}));
                    // Later requests to the model go without the tools at once, for a
                    // while: a server started again with the flag it lacked takes them.
                    let model = &settings.model;
                    let why = match server_flag_hint(&error) {
                        Some(hint) => tf!(
                            "服务没有让 {model} 调用工具。{hint}",
                            "the service did not let {model} call tools. {hint}"
                        ),
                        None => tf!(
                            "模型 {model} 不支持调用工具",
                            "the model {model} does not take tools"
                        ),
                    };
                    remember_refusal(settings, why.clone());
                    crate::agent::mcp::went_without_tools(&tools.mcp_root(), why);
                    return Ok(Outcome::NoTools);
                }
                // Longer than the service takes, as it counts (tool results of JSON or
                // code count more than estimated): from now on a quarter more is
                // counted, and earlier rounds make room before it goes once more.
                Err(error) if !refitted && error.contains(inference::CONTEXT_LIMIT_TAG) => {
                    refitted = true;
                    context::refused(settings, estimate, scale, &error);
                    // The same request would only be refused again.
                    if !make_room(&mut messages, &mut first) {
                        return Err(error);
                    }
                }
                Err(error) => return Err(error),
            }
        };
        if let Some(actual) = turn.usage.input_tokens().filter(|&n| n > 0) {
            context::calibrate(settings, estimate, actual as usize);
        }
        let usage = context::turn_usage(settings, &turn, estimate, false);
        let frame = frame(&messages, first, round, context::calibration(settings));
        context::publish(interaction, usage.with_frame(frame));
        // Text the output limit cut off goes on in the next round, right where it stopped.
        if turn.cut_off() {
            cut_off += 1;
            if last || !parts::goes_on(&turn, cut_off) {
                return Err(parts::too_long());
            }
            end = parts::last_words(&turn.text).or(part).map(str::to_owned);
            messages.extend(parts::ask_for_more(&turn));
            continue;
        }
        cut_off = 0;
        if turn.calls.is_empty() {
            if let Err(error) = turn.validate_tool_text() {
                // Tool markup printed as prose is not a reply; it leaves nothing behind.
                if !turn.text.is_empty() {
                    reply(Reply::Retract(turn.text.len()));
                }
                return Err(error);
            }
            return Ok(Outcome::Done);
        }
        if last {
            // The last round still asked for tools. Its calls are not run; whatever it
            // said, already shown, is the reply.
            reporter.calls_past_the_limit();
            if turn.text.trim().is_empty() {
                break;
            }
            return Ok(Outcome::Done);
        }
        let mut results = Vec::new();
        let mut images = Vec::new();
        for (position, call) in turn.calls.iter().enumerate() {
            // The same call twice in a row runs once, as with a workspace, where any
            // MCP call between may change what the next finds: a key pressed, a page
            // shot, and the key pressed again runs it twice.
            if position > 0 && same_call(&turn.calls[position - 1], call) {
                reporter.tool_started(call);
                let output = json!({
                    "not_run": "The same call ran earlier in this round; its result is that one's."
                })
                .to_string();
                reporter.tool_finished(call, &output, None);
                results.push(output);
                continue;
            }
            reporter.tool_started(call);
            if tools.asks(&call.name, &call.arguments, interaction.map(|i| i.request)) {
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
                    note: None,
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
            pictures.push(messages.len() - first);
            messages.push(Message {
                attachments: images.into_iter().map(|(_, image)| image).collect(),
                ..Message::text(Role::User, text)
            });
            keep_latest(&mut messages[first..], &pictures);
        }
    }
    Err(tf!(
        "已达到单次请求的 {MAX_ROUNDS} 轮模型调用上限（max_rounds={MAX_ROUNDS}），任务未完成；点“继续”可以接着做",
        "Reached the limit of {MAX_ROUNDS} model rounds for one request (max_rounds={MAX_ROUNDS}); the task is not finished. Click Continue to pick up where it left off"
    ))
}

/// How long a model that refused tools is asked without them before it is offered them
/// again.
const REFUSAL_KEPT: std::time::Duration = std::time::Duration::from_secs(5 * 60);

/// Models that refused tools lately, by service address and model: when, and why.
type Refusals = std::collections::HashMap<String, (std::time::Instant, String)>;
static REFUSED: std::sync::LazyLock<std::sync::Mutex<Refusals>> =
    std::sync::LazyLock::new(Default::default);

fn refusal_key(settings: &Settings) -> String {
    format!("{} {}", settings.connection.base_url, settings.model)
}

/// Why the model refused tools, while that is recent.
fn refuses_tools(settings: &Settings) -> Option<String> {
    let mut refused = REFUSED.locked();
    refused.retain(|_, (at, _)| at.elapsed() < REFUSAL_KEPT);
    refused
        .get(&refusal_key(settings))
        .map(|(_, why)| why.clone())
}

fn remember_refusal(settings: &Settings, why: String) {
    REFUSED
        .locked()
        .insert(refusal_key(settings), (std::time::Instant::now(), why));
}

/// Whether a service refused the request because the model takes no tools, as Ollama
/// says ("does not support tools"), DeepSeek ("does not support Function Calling") or
/// OpenRouter ("No endpoints found that support tool use"). Other complaints about the
/// tools, such as too many of them or a malformed tool message, are not a refusal.
/// What to start a self-hosted server with, where it refused tools for a flag it was
/// started without: llama.cpp without its chat templates (with HTTP 500), vLLM without
/// a tool-call parser.
pub(super) fn server_flag_hint(error: &str) -> Option<&'static str> {
    let error = error.to_lowercase();
    if error.contains("requires --jinja") {
        Some(t!(
            "llama.cpp 的服务要开启聊天模板（--jinja）才能调用工具：较新的版本默认开启，请去掉 --no-jinja，或检查 ~/.config/llama.cpp/config.ini 里是否写了 jinja = 0；旧版本请加上 --jinja 重新启动。",
            "llama.cpp's server calls tools only with its chat templates on (--jinja): newer builds have them on, so drop --no-jinja or a `jinja = 0` in ~/.config/llama.cpp/config.ini; start older builds with --jinja."
        ))
    } else if error.contains("--enable-auto-tool-choice")
        || error.contains("requires --tool-call-parser")
    {
        Some(t!(
            "vLLM 要加 --enable-auto-tool-choice 和与模型匹配的 --tool-call-parser 重新启动才能调用工具，例如 Qwen 用 hermes，gpt-oss 用 openai，Llama 3.1 用 llama3_json。",
            "vLLM calls tools only when started with --enable-auto-tool-choice and the --tool-call-parser that matches the model, such as hermes for Qwen, openai for gpt-oss or llama3_json for Llama 3.1."
        ))
    } else {
        None
    }
}

pub(super) fn tools_refused(error: &str) -> bool {
    let error = error.to_lowercase();
    let any = |words: &[&str]| words.iter().any(|word| error.contains(word));
    server_flag_hint(&error).is_some()
        || any(&["http 400", "http 404", "http 422"])
            && any(&["tool", "function"])
            && any(&[
                "not support",
                "not supported",
                "unsupported",
                "not enabled",
                "not available",
                "no endpoints found",
            ])
}

/// Makes the request smaller when it no longer fits the window, in this order: the
/// chat's earlier exchanges, this request's older results and pictures, then the newest
/// round's results, cut shorter. Whether anything gave way.
fn make_room(messages: &mut Vec<Message>, first: &mut usize) -> bool {
    if drop_earlier_exchange(messages, first) {
        return true;
    }
    let newest = messages
        .iter()
        .rposition(|message| message.replay.is_some())
        .filter(|&at| at >= *first)
        .unwrap_or(messages.len());
    leave_out_oldest(&mut messages[*first..newest]) || shorten(&mut messages[newest..])
}

/// Leaves out the oldest exchange before the current request, keeping the first one,
/// where a conversation is usually set up, until it is the last left.
fn drop_earlier_exchange(messages: &mut Vec<Message>, first: &mut usize) -> bool {
    let current = first.saturating_sub(1);
    let system = messages
        .iter()
        .take_while(|message| message.role == Role::System)
        .count();
    let starts: Vec<usize> = (system..current)
        .filter(|&at| messages[at].role == Role::User)
        .collect();
    let (from, to) = match starts.as_slice() {
        [] => return false,
        [only] => (*only, current),
        [_, second, rest @ ..] => (*second, rest.first().copied().unwrap_or(current)),
    };
    messages.drain(from..to);
    *first -= to - from;
    if let Some(system) = messages.first_mut().filter(|m| m.role == Role::System)
        && !system.content.contains(LEFT_OUT_HISTORY)
    {
        system.content.push_str("\n\n[Some");
        system.content.push_str(LEFT_OUT_HISTORY);
        system
            .content
            .push_str(": it has grown longer than the model's context window.]");
    }
    true
}

/// How the system message says earlier messages were left out, as `fit` also does.
const LEFT_OUT_HISTORY: &str = " earlier messages of this conversation are not included";

/// Cuts the longest result of the newest round to half, or drops its pictures once every
/// result is short; its results are never left out. Whether anything gave way.
fn shorten(newest: &mut [Message]) -> bool {
    const SHORTEST: usize = 512;
    if let Some(result) = newest
        .iter_mut()
        .filter_map(|message| message.replay.as_mut())
        .flat_map(|replay| replay.results.iter_mut())
        .filter(|result| result.len() > SHORTEST)
        .max_by_key(|result| result.len())
    {
        *result = clipped_to(result, result.len() / 2);
        return true;
    }
    let Some(message) = newest.iter_mut().find(|m| !m.attachments.is_empty()) else {
        return false;
    };
    message.attachments.clear();
    if !message.content.contains(LEFT_OUT) {
        message.content.push_str(LEFT_OUT);
    }
    true
}

/// What a result that no longer fits is sent as.
const RESULT_LEFT_OUT: &str = "[Left out to fit the model's context window.]";

/// Leaves out the oldest tool result or picture of these rounds still sent, whether
/// there was one.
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
