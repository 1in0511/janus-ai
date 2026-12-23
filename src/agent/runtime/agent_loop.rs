//! A plain tool loop over a context frame rebuilt for every model call.
//!
//! `timeline` holds the conversation and decides what each frame shows of it; this file
//! asks the model, runs the calls it makes and hands their results back to the timeline.
//! This is the only runtime for a request with a workspace.

use super::{
    Reply,
    timeline::{Exchange, Round, Timeline, recall_definition},
};
use crate::{
    agent::{
        SessionTools,
        context::{
            cache, calibrate, calibration, estimate_tokens, expected_usage, input_limit,
            prepare_messages, publish, refused, turn_usage, validate_packet,
        },
        reporter::Reporter,
        tools::{Interaction, catalog},
    },
    domain::{
        Message, Role, Settings, attachment::Attachment, context::Frame, execution::StepUpdate,
        transcript::RecordedTurn,
    },
    inference::{self, ToolCall},
};
use janus_context::FrameBudget;
use serde_json::{Value, json};

/// Model calls per request: a guard against a runaway loop, not a working budget. The
/// frame stays bounded however long a task runs, and a long read-and-recall task needs
/// well over a hundred rounds. The one before last is told to save its results, the
/// last to reply without tools.
pub(super) const MAX_ROUNDS: usize = 200;
/// Calls run at the same time, at most.
const MAX_AT_ONCE: usize = 4;

/// Sent as the last message of the round before the final one, so results the user
/// asked for (a file to write, say) can still be saved with tools.
pub(super) const SAVE_NOW: &str = "Only one more round of tool calls is allowed for this request. Use it to \
save the results you were asked to produce, such as files to write, even if they are \
incomplete. After that you must reply without calling tools.";

/// Sent as the last message of the final round.
pub(super) const WRAP_UP: &str = "This is the last model call allowed for this request. Do not call any \
tools. Reply to the user now: what you completed, what is still unfinished, and the next \
step you recommend.";

/// Told to a model that makes the same call, and gets the same result, round after round.
const REPEATED: &str = "This exact call returned exactly this in each of the last rounds as \
    well; running it again will not change it. Use the result, or try something different.";

/// `output`, with a note when the last two rounds each made this exact call and got
/// exactly this back. A model stuck in such a loop would otherwise spend every round
/// of the request on it; the ordinary fix-and-retest cycle, whose result changes or
/// which edits between runs, is left alone.
fn repeat_note<'a>(
    rounds: impl DoubleEndedIterator<Item = &'a Round>,
    call: &ToolCall,
    output: String,
) -> String {
    // What something still running reports, such as a quiet build or server polled for
    // its output, may change on the next call however alike it looks now.
    if serde_json::from_str::<Value>(&output).is_ok_and(|value| still_running(&value, 3)) {
        return output;
    }
    let noted = |output: &str| match serde_json::from_str::<Value>(output) {
        Ok(Value::Object(mut fields)) => {
            fields.insert("repeated".into(), json!(REPEATED));
            Value::Object(fields).to_string()
        }
        _ => format!("{output}\n[{REPEATED}]"),
    };
    let with_note = noted(&output);
    let same = rounds
        .rev()
        .take_while(|round| {
            round.exchanges.iter().any(|exchange| {
                exchange.call.name == call.name
                    && exchange.call.arguments == call.arguments
                    && (exchange.output == output || exchange.output == with_note)
            })
        })
        .count();
    if same >= 2 { with_note } else { output }
}

/// Whether a call may change what a later one finds: anything but looking around.
fn changes_things(name: &str) -> bool {
    !(catalog::reads_only(name)
        || matches!(
            name,
            "recall" | "read_process_output" | "list_processes" | "ask_user"
        ))
}

/// Whether two calls name the same tool with the same arguments, however their JSON
/// is spaced or ordered.
pub(super) fn same_call(a: &ToolCall, b: &ToolCall) -> bool {
    a.name == b.name
        && (a.arguments == b.arguments
            || serde_json::from_str::<Value>(&a.arguments)
                .is_ok_and(|first| serde_json::from_str::<Value>(&b.arguments).ok() == Some(first)))
}

/// Whether `value`, down to `depth` levels, reports a process still starting or running.
fn still_running(value: &Value, depth: usize) -> bool {
    match value {
        Value::Object(fields) => {
            matches!(
                fields.get("status").and_then(Value::as_str),
                Some("running" | "starting")
            ) || depth > 0 && fields.values().any(|value| still_running(value, depth - 1))
        }
        Value::Array(items) => {
            depth > 0 && items.iter().any(|value| still_running(value, depth - 1))
        }
        _ => false,
    }
}

/// Runs `futures` at the same time on this task and gives their outputs in order.
async fn all<F: std::future::Future>(futures: impl IntoIterator<Item = F>) -> Vec<F::Output> {
    let mut futures: Vec<_> = futures.into_iter().map(Box::pin).collect();
    let mut outputs: Vec<Option<F::Output>> = futures.iter().map(|_| None).collect();
    std::future::poll_fn(|context| {
        let mut pending = false;
        for (future, output) in futures.iter_mut().zip(&mut outputs) {
            if output.is_none() {
                match future.as_mut().poll(context) {
                    std::task::Poll::Ready(value) => *output = Some(value),
                    std::task::Poll::Pending => pending = true,
                }
            }
        }
        if pending {
            std::task::Poll::Pending
        } else {
            std::task::Poll::Ready(())
        }
    })
    .await;
    outputs.into_iter().flatten().collect()
}

/// The tools a request offers, and what their description takes of every frame.
struct Offer {
    specs: Value,
    tokens: usize,
}

fn offer(settings: &Settings, tools: &SessionTools, input: usize) -> Result<Offer, String> {
    let mut definitions = tools.definitions();
    // Pictures go only to models known to take them.
    if !settings.model_takes_images(&settings.model) {
        definitions.retain(|definition| definition["name"] != "view_image");
    }
    // `recall` reads back earlier tool results; with every tool group disabled there
    // are none, and the request must advertise no tools at all.
    if !definitions.is_empty() {
        definitions.push(recall_definition());
    }
    let any = !definitions.is_empty();
    let specs: Value = definitions
        .iter()
        .map(|d| json!({"type":"function","function":d}))
        .collect();
    let tokens = estimate_tokens(&specs.to_string());
    if any && !FrameBudget::tools_fit(input, tokens) {
        let (model, window) = (&settings.model, settings.context_window());
        return Err(tf!(
            "{model} 的上下文窗口（{window} tokens）放不下工作区对话：仅工具说明就约占 {tokens} tokens。请用更长的上下文长度加载模型（至少 16K），或在“设置 → 模型服务 → 高级连接 → 上下文窗口”里改正，或在“设置 → 工作区与工具”里关掉用不到的工具；不选工作区可以直接对话。",
            "{model}'s context window ({window} tokens) is too small for a workspace chat: the tools alone take about {tokens}. Load the model with a longer context (16K or more), correct it under Settings → Model services → Advanced connection → Context window, or switch off tools you do not need under Settings → Workspace and tools; without a workspace it can chat as it is."
        ));
    }
    Ok(Offer { specs, tokens })
}

/// The timeline of a request, which leaves behind how it was last shown for the chat's
/// next one, however this one ends.
struct Kept<'a> {
    timeline: Option<Timeline>,
    tools: &'a SessionTools,
}

impl std::ops::Deref for Kept<'_> {
    type Target = Timeline;
    fn deref(&self) -> &Timeline {
        self.timeline.as_ref().expect("held until it is dropped")
    }
}

impl std::ops::DerefMut for Kept<'_> {
    fn deref_mut(&mut self) -> &mut Timeline {
        self.timeline.as_mut().expect("held until it is dropped")
    }
}

impl Drop for Kept<'_> {
    fn drop(&mut self) {
        if let Some(timeline) = self.timeline.take() {
            self.tools.remember_frame(timeline.remember());
        }
    }
}

/// What a model call sends.
struct Packet {
    body: Value,
    messages: Vec<Message>,
    estimate: usize,
}

struct Request<'a> {
    settings: &'a Settings,
    tools: &'a SessionTools,
    interaction: Option<&'a Interaction>,
    offer: Offer,
    input: usize,
}

impl<'a> Request<'a> {
    /// What every call of the request sends, for the window the model has as far as known.
    fn new(
        settings: &'a Settings,
        tools: &'a SessionTools,
        interaction: Option<&'a Interaction>,
    ) -> Result<Self, String> {
        let input = input_limit(settings);
        // A quarter of what the model takes in, however many tools there are.
        tools.set_room(input / 4);
        Ok(Self {
            settings,
            tools,
            interaction,
            offer: offer(settings, tools, input)?,
            input,
        })
    }

    fn limits(&self) -> FrameBudget {
        FrameBudget::new(self.input, self.offer.tokens)
    }

    /// The conversation as it stands when the request begins.
    fn timeline(&self, prepared: &[Message], transcript: &[Message]) -> Result<Kept<'a>, String> {
        let timeline = Timeline::new(
            self.settings,
            prepared,
            transcript,
            &self.offer.specs,
            self.limits(),
            self.tools.last_frame(),
        )?;
        Ok(Kept {
            timeline: Some(timeline),
            tools: self.tools,
        })
    }

    /// The frame as it stands, with `instruction` after it. An error when the model
    /// could not take it.
    fn packet(
        &self,
        timeline: &Timeline,
        instruction: Option<&str>,
        scale: f64,
    ) -> Result<Packet, String> {
        let (mut messages, marks) = timeline.messages();
        messages.extend(instruction.map(|text| Message::text(Role::User, text)));
        let mut body = inference::request_body(self.settings, &messages);
        for mark in marks {
            body["messages"][end_in_body(&messages, mark)][inference::CACHE_POINT] = json!(true);
        }
        if self
            .offer
            .specs
            .as_array()
            .is_some_and(|specs| !specs.is_empty())
        {
            body["tools"] = self.offer.specs.clone();
        }
        if let Some(interaction) = self.interaction {
            body["_janus_cache_key"] = json!(inference::cache_key(self.settings, interaction.chat));
        }
        let estimate = validate_packet(&body, self.input, scale)?;
        Ok(Packet {
            body,
            messages,
            estimate,
        })
    }

    /// Notes that `packet` goes out now: how much of what it holds, for the meter, and its
    /// messages, for who wants to read them.
    fn sending(
        &self,
        timeline: &mut Timeline,
        round: usize,
        packet: &mut Packet,
        scale: f64,
    ) -> Frame {
        timeline.sending();
        self.tools
            .remember_sent(std::mem::take(&mut packet.messages));
        let tools = self.offer.specs.as_array().map_or(0, Vec::len);
        let frame = timeline.report(round, (tools, self.offer.tokens), scale);
        let usage = expected_usage(self.settings, packet.estimate, scale);
        publish(self.interaction, usage.with_frame(frame.clone()));
        frame
    }

    /// The frame, made shorter until the model can take it.
    fn fit(
        &self,
        timeline: &mut Timeline,
        instruction: Option<&str>,
        scale: f64,
    ) -> Result<Packet, String> {
        loop {
            match self.packet(timeline, instruction, scale) {
                Err(_) if timeline.tighten() => {}
                result => return result,
            }
        }
    }

    /// The frame after a refusal: at least one step shorter, as the same one would only
    /// be refused again. None when nothing is left to shorten.
    fn refit(
        &self,
        timeline: &mut Timeline,
        instruction: Option<&str>,
        scale: f64,
        refused: &Packet,
    ) -> Option<Packet> {
        let before = refused.body.to_string().len();
        loop {
            let packet = self.fit(timeline, instruction, scale).ok()?;
            if packet.body.to_string().len() < before {
                return Some(packet);
            }
            if !timeline.tighten() {
                return None;
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn run(
    settings: &Settings,
    prepared: &[Message],
    transcript: &[Message],
    tools: &SessionTools,
    interaction: Option<&Interaction>,
    reporter: &mut Reporter<impl FnMut(StepUpdate)>,
    reply: &mut impl FnMut(Reply),
) -> Result<(), String> {
    let mut request = Request::new(settings, tools, interaction)?;
    let mut timeline = request.timeline(prepared, transcript)?;
    let cache = cache(settings);
    // Estimated over actual input tokens, from the last reported usage of this model. The
    // estimate is a byte heuristic; where the provider counts more (code, JSON, some
    // tokenizers) the budget shrinks to match, so the frame still fits, and where it
    // counts fewer (Chinese for DeepSeek or Qwen) it grows.
    let mut scale = calibration(settings);
    for round in 1..=MAX_ROUNDS {
        let last = round == MAX_ROUNDS;
        let instruction = match MAX_ROUNDS - round {
            0 => Some(WRAP_UP),
            1 => Some(SAVE_NOW),
            _ => None,
        };
        // A skill made in the last round is offered from this one on, if it fits.
        if tools.next_round()
            && let Ok(offer) = offer(settings, tools, request.input)
        {
            timeline.offers(settings, &offer.specs);
            request.offer = offer;
        }
        timeline.plan(scale, cache);
        let mut packet = request.fit(&mut timeline, instruction, scale)?;
        crate::trace::event(|| {
            let (items, folded) = timeline.shape();
            json!({"event":"loop_frame","round":round,"messages":packet.messages.len(),
                   "items":items,"folded":folded,"budget":request.limits().tokens,"scale":scale,
                   "frame_bytes":packet.body.to_string().len()})
        });
        let mut frame = request.sending(&mut timeline, round, &mut packet, scale);
        reporter.model_started(round);
        let resolve = |calls: &mut [ToolCall]| resolve_names(tools, calls);
        let mut result =
            stream_round(settings, &packet.body, reporter, reply, true, &resolve).await;
        // The service counted more than estimated, as a lockfile or minified code after
        // a frame of prose can make it: from now on a quarter more is counted, and the
        // round goes once more folded further, and the latest clipped, to fit.
        if let Err(error) = &result
            && error.contains(inference::CONTEXT_LIMIT_TAG)
        {
            // Never fewer than estimated: a count learned from other text, such as
            // Chinese, says too little about this one.
            refused(settings, packet.estimate, scale, error);
            scale = calibration(settings);
            // The window may turn out to be shorter than everything was laid out for.
            if input_limit(settings) < request.input {
                request = Request::new(settings, tools, interaction)?;
                if round == 1 {
                    // Attached files are quoted as far as the window allows.
                    let workspace = Some(tools.workspace());
                    let prepared = prepare_messages(settings, transcript, workspace, Some(tools))?;
                    drop(timeline);
                    timeline = request.timeline(&prepared, transcript)?;
                } else {
                    timeline.offers(settings, &request.offer.specs);
                    timeline.limit(request.limits());
                }
            }
            timeline.plan(scale, cache);
            if let Some(shorter) = request.refit(&mut timeline, instruction, scale, &packet) {
                packet = shorter;
                crate::trace::event(
                    || json!({"event":"loop_refit","round":round,"messages":packet.messages.len(),"scale":scale}),
                );
                frame = request.sending(&mut timeline, round, &mut packet, scale);
                reporter.model_started(round);
                result =
                    stream_round(settings, &packet.body, reporter, reply, false, &resolve).await;
            }
        }
        let mut turn = result.map_err(|error| {
            if let Some(hint) = super::connectors::server_flag_hint(&error) {
                format!("{error}\n\n{hint}")
            } else if super::connectors::tools_refused(&error) {
                // A chat without a workspace goes on without tools; this one cannot.
                format!(
                    "{error}\n\n{}",
                    t!(
                        "这个模型不能调用工具，而工作区对话要靠工具读文件、改文件和运行命令。请换一个支持工具调用的模型，或移除工作区，改为普通对话。",
                        "This model cannot call tools, and a workspace chat works through them to read and change files and run commands. Pick a model that supports tool calls, or remove the workspace to chat without one."
                    )
                )
            } else {
                error
            }
        })?;
        if let Some(actual) = turn.usage.input_tokens().filter(|&n| n > 0) {
            calibrate(settings, packet.estimate, actual as usize);
            scale = calibration(settings);
        }
        crate::trace::event(|| {
            json!({"event":"loop_usage","round":round,
                   "input_tokens":turn.usage.input_tokens(),
                   "cached_tokens":turn.usage.cached_tokens(),
                   "output_tokens":turn.usage.reported_output()})
        });
        // What this turn took and which service answered: the composer shows the meter for
        // that service, and the chat stays with it.
        let usage = turn_usage(settings, &turn, packet.estimate, false);
        publish(interaction, usage.with_frame(frame));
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
        if last {
            // The wrap-up round still asked for tools. Its calls are not run; whatever
            // it said, already shown, is the reply.
            reporter.calls_past_the_limit();
            if turn.text.trim().is_empty() {
                break;
            }
            return Ok(());
        }
        let calls = std::mem::take(&mut turn.calls);
        let exchanges = execute(&timeline, calls, tools, interaction, reporter).await;
        // What the next round says starts a paragraph of its own; the break comes before
        // its model step, so its text still starts exactly where that step is placed.
        if !turn.text.trim().is_empty() {
            reply(Reply::Text("\n\n".into()));
        }
        let said = RecordedTurn {
            origin: turn.origin.take(),
            // Read before the text is taken, which it stands in for.
            note: turn.note().map(str::to_owned),
            text: std::mem::take(&mut turn.text),
            calls: Vec::new(),
            output: std::mem::take(&mut turn.output),
            reasoning: turn.reasoning_content.take(),
        };
        let (index, _) = timeline.next();
        timeline.push(Round::new(index, said, exchanges));
    }
    Err(tf!(
        "已达到单次请求的 {MAX_ROUNDS} 轮模型调用上限（max_rounds={MAX_ROUNDS}），任务未完成；点“继续”可以接着做",
        "Reached the limit of {MAX_ROUNDS} model rounds for one request (max_rounds={MAX_ROUNDS}); the task is not finished. Click Continue to pick up where it left off"
    ))
}

/// Where in a request body the message at `position` ends: a round is sent as its calls
/// and a message for each result.
fn end_in_body(messages: &[Message], position: usize) -> usize {
    let sent = |message: &Message| 1 + message.replay.as_ref().map_or(0, |r| r.results.len());
    messages[..=position].iter().map(sent).sum::<usize>() - 1
}

/// Runs the calls of one round, in their order.
async fn execute(
    timeline: &Timeline,
    calls: Vec<ToolCall>,
    tools: &SessionTools,
    interaction: Option<&Interaction>,
    reporter: &mut Reporter<impl FnMut(StepUpdate)>,
) -> Vec<Exchange> {
    // Parallel calls of one round share its room.
    let share = timeline.share(calls.len());
    let (_, first) = timeline.next();
    let mut exchanges: Vec<Exchange> = Vec::new();
    let mut calls_left = calls.into_iter().peekable();
    while let Some(call) = calls_left.next() {
        let index = first + exchanges.len();
        // The same call twice in one round, as a model repeating itself makes it,
        // runs once: an issue filed or a message sent twice cannot be taken back. Not
        // when a call in between may have changed what it finds, as an edit between
        // two reads of a file does, nor input meant for a process each time.
        let repeated = exchanges
            .iter()
            .rposition(|done| same_call(&done.call, &call))
            .filter(|&first| {
                !matches!(
                    call.name.as_str(),
                    "send_process_input" | "read_process_output"
                ) && !exchanges[first + 1..]
                    .iter()
                    .any(|between| changes_things(&between.call.name))
            })
            .map(|first| &exchanges[first]);
        if let Some(first) = repeated {
            reporter.tool_started(&call);
            let output = json!({ "not_run": format!(
                "The same call as tool:{} earlier in this round, which ran; its result is that one's.",
                first.index
            ) })
            .to_string();
            reporter.tool_finished(&call, &output, None);
            exchanges.push(Exchange::new(index, call, output, share));
            continue;
        }
        // Calls that only read and need no approval, side by side in the round, run at
        // the same time: five pages take as long as the slowest.
        let alongside = |call: &ToolCall| {
            catalog::reads_only(&call.name)
                && !tools.asks(&call.name, &call.arguments, interaction.map(|i| i.request))
        };
        if alongside(&call) && calls_left.peek().is_some_and(&alongside) {
            // A few at a time: each holds a file or a page in memory, and search engines
            // turn away bursts.
            let mut group = vec![call];
            while group.len() < MAX_AT_ONCE
                && let Some(next) = calls_left.next_if(|next| {
                    alongside(next) && !group.iter().any(|call| same_call(call, next))
                })
            {
                group.push(next);
            }
            for call in &group {
                reporter.tool_started(call);
            }
            let shared = std::cell::RefCell::new(&mut *reporter);
            let results = all(group.iter().map(|call| {
                let shared = &shared;
                async move {
                    tools
                        .execute(&call.name, &call.arguments, interaction, |out| {
                            shared.borrow_mut().tool_output(call, out)
                        })
                        .await
                }
            }))
            .await;
            for (call, mut result) in group.into_iter().zip(results) {
                let image: Option<Attachment> = result.image.take();
                let output = repeat_note(timeline.own_rounds(), &call, result.output.clone());
                reporter.tool_completed(&call, result);
                let index = first + exchanges.len();
                exchanges.push(Exchange::new(index, call, output, share).with_image(image));
            }
            continue;
        }
        reporter.tool_started(&call);
        if call.name == "recall" {
            let page = timeline.recall(&call.arguments, &exchanges, share);
            reporter.tool_finished(&call, &page, None);
            exchanges.push(Exchange::new(index, call, page, share));
            continue;
        }
        if tools.waits_for_input(&call.name)
            || tools.asks(&call.name, &call.arguments, interaction.map(|i| i.request))
        {
            reporter.tool_waiting(&call);
        }
        let mut result = tools
            .execute(&call.name, &call.arguments, interaction, |out| {
                reporter.tool_output(&call, out)
            })
            .await;
        let image: Option<Attachment> = result.image.take();
        let output = repeat_note(timeline.own_rounds(), &call, result.output.clone());
        reporter.tool_completed(&call, result);
        exchanges.push(Exchange::new(index, call, output, share).with_image(image));
    }
    exchanges
}

/// Asks the model for one round of a tool loop, its text shown as it arrives. A round
/// asked again after its stream broke takes back what the abandoned attempt said first,
/// so nothing is shown twice, and what is shown ends up exactly the round's text.
///
/// With `refit`, the caller sends the round again, folded, when the service finds it too
/// long; what it began to say is then taken back, to be said again. The turn's calls get
/// the names of the tools they meant, as `resolve` gives them, before it is recorded:
/// later requests replay it as recorded.
pub(super) async fn stream_round(
    settings: &Settings,
    body: &Value,
    reporter: &mut Reporter<impl FnMut(StepUpdate)>,
    reply: &mut impl FnMut(Reply),
    refit: bool,
    resolve: &dyn Fn(&mut [ToolCall]),
) -> Result<inference::Turn, String> {
    let streamed = std::cell::RefCell::new(String::new());
    let shown = std::cell::RefCell::new(&mut *reply);
    let mut result = inference::request_round(
        settings,
        || body.clone(),
        |text| {
            streamed.borrow_mut().push_str(&text);
            (shown.borrow_mut())(Reply::Text(text));
        },
        |progress| {
            if matches!(progress, inference::TurnProgress::Restarting { .. }) {
                let abandoned = std::mem::take(&mut *streamed.borrow_mut());
                if !abandoned.is_empty() {
                    (shown.borrow_mut())(Reply::Retract(abandoned.len()));
                }
            }
            reporter.progress(progress)
        },
    )
    .await
    .and_then(inference::Turn::whole);
    let streamed = streamed.into_inner();
    if refit
        && !streamed.is_empty()
        && result
            .as_ref()
            .is_err_and(|error| error.contains(inference::CONTEXT_LIMIT_TAG))
    {
        reply(Reply::Retract(streamed.len()));
    }
    if let Ok(turn) = &mut result {
        // Some providers report the text only at the end, or differently from what
        // they streamed; what is shown becomes exactly the round's text.
        if turn.text.is_empty() && !turn.thinking_taken_from_text() {
            turn.text.clone_from(&streamed);
        } else if let Some(rest) = turn.text.strip_prefix(streamed.as_str()) {
            if !rest.is_empty() {
                reply(Reply::Text(rest.to_owned()));
            }
        } else {
            if !streamed.is_empty() {
                reply(Reply::Retract(streamed.len()));
            }
            if !turn.text.is_empty() {
                reply(Reply::Text(turn.text.clone()));
            }
        }
    }
    if let Ok(turn) = &mut result {
        resolve(&mut turn.calls);
    }
    reporter.model_finished(result.as_ref().map_err(String::as_str));
    result
}

/// The names a workspace round's calls meant: a tool's, or `recall`, this loop's own
/// tool, which the session's tools do not know of.
fn resolve_names(tools: &SessionTools, calls: &mut [ToolCall]) {
    tools.resolve_names(calls);
    for call in calls {
        if call.name != "recall" && catalog::key(catalog::bare(&call.name)) == "recall" {
            call.name = "recall".into();
        }
    }
}

#[cfg(test)]
#[path = "agent_loop_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "replay_tests.rs"]
mod replay;
