//! A plain tool loop over a context frame rebuilt for every model call.
//!
//! Each round the host renders what the model sees:
//!
//! - the system frame and the current request, always;
//! - the last `RECENT_REQUESTS` earlier requests with their replies, in full, and
//!   older ones as an index, one line each;
//! - this request's tool rounds as they happened: what the model said, its reasoning
//!   and provider blocks, every call of the round and its result, each result capped
//!   at a size that keeps an ordinary file read or test run whole.
//!
//! Folding is overflow handling, not the default. Only when the frame would exceed
//! its budget do the oldest rounds fold into one-line labels, and then several at
//! once, so the prefix stays unchanged (and cacheable) for the rounds that follow.
//! Nothing is lost: a folded result, a clipped middle or an earlier request is one
//! `recall` away. This is the only runtime for a request with a workspace.

use super::Reply;
use crate::{
    agent::{
        SessionTools,
        context::{IMAGE_TOKENS, body_tokens, estimate_tokens, input_limit},
        reporter::Reporter,
        tools::Interaction,
    },
    domain::{
        Message, Role, Settings,
        attachment::Attachment,
        execution::StepUpdate,
        transcript::{RecordedCall, RecordedTurn, Replay},
    },
    inference::{self, ToolCall},
};
use serde_json::{Value, json};

/// The largest tool result inlined whole; a larger one keeps its head and tail.
pub(super) const INLINE_BYTES: usize = 32 * 1024;
/// The per-result cap never drops below this, even for a small context window.
const MIN_INLINE_BYTES: usize = 4096;
/// Nor below this when many parallel calls share one round.
const MIN_SHARE_BYTES: usize = 1024;
/// The shortest a result of the latest round is clipped to when nothing else is left
/// to fold.
const MIN_CLIP_BYTES: usize = 256;
/// Bytes of a folded round's own text kept beside its labels.
const NOTE_BYTES: usize = 2048;
/// Model calls per request: a guard against a runaway loop, not a working budget. The
/// frame stays bounded however long a task runs, and a long read-and-recall task needs
/// well over a hundred rounds. The one before last is told to save its results, the
/// last to reply without tools.
pub(super) const MAX_ROUNDS: usize = 200;
/// Pages fetched or searches run at the same time, at most.
const MAX_AT_ONCE: usize = 4;
/// Earlier requests sent in full with their replies; older ones are only indexed.
pub(super) const RECENT_REQUESTS: usize = 2;
/// Bytes of earlier requests the index lists at most, newest first. A user's requests are
/// short and carry the rules they set, so they are listed nearly verbatim until this is
/// spent; older ones are summarized in one line and stay reachable through `recall`. None
/// is ever dropped (a 40-request session once lost its first 19, rules and all, to a hard
/// limit here, and a 71-request one lost a rule cut off after 120 characters).
const INDEX_BYTES: usize = 32 * 1024;
/// Characters of one earlier request shown in its index line.
const PRIOR_CHARS: usize = 1200;
/// Characters a request may have and still be taken for "continue", which says to go on
/// with the task an earlier request set.
const CONTINUE_CHARS: usize = 30;
/// However large the window, the frame stays under this many tokens. A 96K-token read
/// held inline was recalled without loss; past this, old tool output is likelier to
/// dilute attention than to help, and `recall` reaches what folds.
const FRAME_TOKENS_MAX: usize = 200_000;
/// Floor for the frame budget on a very small window.
const FRAME_TOKENS_MIN: usize = 2048;

/// Sent as the last message of the round before the final one, so results the user
/// asked for (a file to write, say) can still be saved with tools.
pub(super) const SAVE_NOW: &str = "Only one more round of tool calls is allowed for this request. Use it to \
save the results you were asked to produce, such as files to write, even if they are \
incomplete. After that you must reply without calling tools.";

/// Sent as the last message of the final round.
pub(super) const WRAP_UP: &str = "This is the last model call allowed for this request. Do not call any \
tools. Reply to the user now: what you completed, what is still unfinished, and the next \
step you recommend.";

/// Pictures from `view_image` that stay in the frame at once, the latest ones; older
/// ones are left to their labels.
const MAX_IMAGES: usize = 4;

/// One tool call and its result, as executed this request.
pub(super) struct Exchange {
    index: usize,
    pub call: ToolCall,
    pub output: String,
    /// The result as inlined into the frame.
    shown: String,
    /// The line it folds into.
    label: String,
    /// A picture the call brought in, sent after its round while the round is inline.
    image: Option<Attachment>,
}

impl Exchange {
    fn new(index: usize, call: ToolCall, output: String, cap: usize) -> Self {
        // A recall page is already sized by `recall` itself; capping it again would
        // make the rest of a long result unreachable.
        let over = output.len() > cap || weight(&output) > cap;
        let shown = if call.name == "recall" {
            output.clone()
        } else if let Some(page) = (over && call.name == "read_file")
            .then(|| fit_page(&output, &call, cap))
            .flatten()
        {
            page
        } else {
            inline(&output, &format!("tool:{index}"), cap)
        };
        let label = label(index, &call, &output);
        Self {
            index,
            call,
            output,
            shown,
            label,
            image: None,
        }
    }

    fn with_image(mut self, image: Option<Attachment>) -> Self {
        self.image = image;
        self
    }
}

/// One model turn that called tools: what it said, the provider blocks that must be
/// replayed with it, and the results of every call it made.
pub(super) struct Round {
    origin: Option<String>,
    text: String,
    reasoning: Option<String>,
    output: Vec<Value>,
    exchanges: Vec<Exchange>,
    inline_tokens: usize,
    folded_tokens: usize,
}

impl Round {
    fn new(
        index: usize,
        origin: Option<String>,
        text: String,
        reasoning: Option<String>,
        output: Vec<Value>,
        exchanges: Vec<Exchange>,
    ) -> Self {
        let mut folded_tokens = note(index, &text).map_or(0, |note| estimate_tokens(&note) + 2);
        for exchange in &exchanges {
            folded_tokens += estimate_tokens(&exchange.label) + 1;
        }
        let mut round = Self {
            origin,
            text,
            reasoning,
            output,
            exchanges,
            inline_tokens: 0,
            folded_tokens,
        };
        round.inline_tokens = round.measure_inline();
        round
    }

    fn measure_inline(&self) -> usize {
        let mut tokens = estimate_tokens(&self.text)
            + self.reasoning.as_deref().map_or(0, estimate_tokens)
            + self
                .output
                .iter()
                .map(|o| estimate_tokens(&o.to_string()))
                .sum::<usize>();
        for exchange in &self.exchanges {
            tokens += estimate_tokens(&exchange.call.arguments)
                + estimate_tokens(&exchange.shown)
                + 16
                + exchange.image.as_ref().map_or(0, |_| IMAGE_TOKENS);
        }
        tokens
    }

    /// Clips the results to half the weight of the longest one shown, for a frame that
    /// does not fit even with every earlier round folded: the latest round never folds,
    /// and what is cut stays one `recall` away. Returns whether anything got shorter.
    fn shrink(&mut self) -> bool {
        let longest = self.exchanges.iter().map(|e| weight(&e.shown)).max();
        let cap = longest.unwrap_or(0) / 2;
        if cap < MIN_CLIP_BYTES {
            return false;
        }
        for exchange in &mut self.exchanges {
            if weight(&exchange.shown) > cap {
                let reference = format!("tool:{}", exchange.index);
                exchange.shown = clip(&exchange.output, cap, &reference);
            }
        }
        self.inline_tokens = self.measure_inline();
        true
    }
}

/// An earlier request and the reply it received.
pub(super) struct Prior {
    pub request: String,
    pub reply: String,
    /// The tool calls behind the reply, as (label, full result): never inline, reachable
    /// as `request:N/tool:M` and by search.
    pub tools: Vec<(String, String)>,
}

/// An earlier request, its reply and tool results, and the text of the files sent with
/// it after them: the files are not sent again, and the model works from them, so a
/// request that continues one still reaches them with `recall` and search.
fn earlier(
    index: usize,
    mut request: String,
    reply: String,
    mut tools: Vec<(String, String)>,
    sent: &[Attachment],
) -> Prior {
    for file in sent {
        if let Some(text) = earlier_text(file) {
            request.push_str(&format!(
                "\n[The text of {}: recall request:{index}/tool:{}]",
                file.name,
                tools.len()
            ));
            tools.push((format!("[file] {}", file.name), text));
        }
    }
    Prior {
        request,
        reply,
        tools,
    }
}

/// The text of a file sent with an earlier request. The chat keeps its files on disk and
/// reads them only to send them, so text and PDFs are read here; one gone since says so,
/// as it would if it were sent again.
fn earlier_text(file: &Attachment) -> Option<String> {
    if file.data.is_some() || !(file.is_text() || file.is_pdf()) {
        return inference::attachment_text(file);
    }
    let mut read = file.clone();
    match crate::storage::attachments::hydrate(&mut read) {
        Ok(()) => inference::attachment_text(&read),
        Err(error) => Some(format!("(This attachment is no longer available: {error})")),
    }
}

/// The tool results an earlier reply carried in from the chat, labelled for `recall`.
fn earlier_tools(message: &Message) -> Vec<(String, String)> {
    let Some(replay) = &message.replay else {
        return Vec::new();
    };
    replay
        .turn
        .calls
        .iter()
        .zip(&replay.results)
        .map(|(call, result)| {
            (
                format!("{} {}", call.name, shorten(&call.arguments, 80)),
                result.clone(),
            )
        })
        .collect()
}

pub(super) struct Frame {
    pub base: Vec<Message>,
    pub current: Message,
    pub prior: Vec<Prior>,
    /// Bytes the index of earlier requests may take.
    pub index_bytes: usize,
    /// Bytes each of the recent earlier requests, and each of their replies, may take.
    pub recent_bytes: usize,
}

/// Split the conversation into earlier requests and the current one. The system
/// frame comes from the prepared messages; history comes from the full transcript,
/// which preparation deliberately drops.
pub(super) fn split(prepared: &[Message], transcript: &[Message]) -> Result<Frame, String> {
    let base: Vec<Message> = prepared
        .iter()
        .filter(|m| m.role == Role::System)
        .cloned()
        .collect();
    let current = prepared
        .iter()
        .rfind(|m| m.role == Role::User)
        .cloned()
        .ok_or(t!("缺少用户目标", "Missing user goal"))?;
    let last = transcript
        .iter()
        .rposition(|m| m.role == Role::User)
        .unwrap_or(transcript.len());
    // The files of earlier requests as prepared, with their text read: the transcript's
    // own are not loaded. The two list the same messages, but for the system prompt.
    let files: Vec<&[Attachment]> = prepared
        .iter()
        .filter(|m| m.role != Role::System)
        .map(|m| m.attachments.as_slice())
        .collect();
    let aligned = files.len() == transcript.iter().filter(|m| m.role != Role::System).count();
    let mut prior = Vec::new();
    let mut pending: Option<(String, &[Attachment])> = None;
    let mut position = 0;
    for message in &transcript[..last] {
        if message.role == Role::System {
            continue;
        }
        let sent = match aligned {
            true => files[position],
            false => message.attachments.as_slice(),
        };
        position += 1;
        match message.role {
            Role::User => {
                if let Some((request, sent)) = pending.take() {
                    prior.push(earlier(
                        prior.len(),
                        request,
                        String::new(),
                        Vec::new(),
                        sent,
                    ));
                }
                pending = Some((message.content.clone(), sent));
            }
            Role::Assistant => {
                if let Some((request, sent)) = pending.take() {
                    prior.push(earlier(
                        prior.len(),
                        request,
                        message.content.clone(),
                        earlier_tools(message),
                        sent,
                    ));
                }
            }
            Role::System => {}
        }
    }
    if let Some((request, sent)) = pending {
        prior.push(earlier(
            prior.len(),
            request,
            String::new(),
            Vec::new(),
            sent,
        ));
    }
    Ok(Frame {
        base,
        current,
        prior,
        index_bytes: INDEX_BYTES,
        recent_bytes: INLINE_BYTES,
    })
}

fn shorten(text: &str, chars: usize) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= chars {
        return line;
    }
    let mut short: String = line.chars().take(chars).collect();
    short.push('…');
    short
}

/// What one character weighs against the caps below. They are in bytes at four bytes
/// a token, and the estimate counts every non-ASCII character as one more token, so a
/// non-ASCII character weighs its bytes plus four: a Chinese one, three bytes and about
/// 1.75 estimated tokens, weighs seven. ASCII weighs its length, so English text, code
/// and logs are cut exactly where a plain byte cap would cut them.
fn char_weight(c: char) -> usize {
    if c.is_ascii() { 1 } else { c.len_utf8() + 4 }
}

/// What `text` weighs against a cap: about four times its estimated tokens.
fn weight(text: &str) -> usize {
    text.len() + 4 * text.chars().filter(|c| !c.is_ascii()).count()
}

/// The longest start of `text` weighing at most `bytes`, cut on a character boundary.
fn head(text: &str, bytes: usize) -> &str {
    let mut used = 0;
    for (i, c) in text.char_indices() {
        used += char_weight(c);
        if used > bytes {
            return &text[..i];
        }
    }
    text
}

/// The longest end of `text` weighing at most `bytes`, starting on a character boundary.
fn tail(text: &str, bytes: usize) -> &str {
    let mut used = 0;
    for (i, c) in text.char_indices().rev() {
        used += char_weight(c);
        if used > bytes {
            return &text[i + c.len_utf8()..];
        }
    }
    text
}

/// Keep the head and the tail of `text` within a weight of about `bytes`; the middle is
/// one `recall` away. The tail gets the larger share, because a command's errors and a
/// test run's summary come last.
fn clip(text: &str, bytes: usize, reference: &str) -> String {
    if text.len() <= bytes && weight(text) <= bytes {
        return text.to_owned();
    }
    let head = head(text, bytes / 4);
    let tail = tail(text, bytes - weight(head));
    let omitted = text.len() - head.len() - tail.len();
    format!(
        "{head}\n[... {omitted} bytes omitted; recall {{\"ref\":\"{reference}\"}} returns the full result ...]\n{tail}"
    )
}

/// A `read_file` page over its share keeps the whole lines from its start that fit, and
/// `next_page_arguments` goes on from the first one left out: reading on misses nothing,
/// where a page cut in the middle would skip what the next page starts after.
fn fit_page(output: &str, call: &ToolCall, cap: usize) -> Option<String> {
    let mut page: Value = serde_json::from_str(output).ok()?;
    let content = page.get("content")?.as_str()?.to_owned();
    let start = page.get("start_line")?.as_u64()?;
    let total = page.get("total_lines")?.as_u64()?;
    let arguments: Value = serde_json::from_str(&call.arguments).unwrap_or(Value::Null);
    let path = page["next_page_arguments"]["path"]
        .as_str()
        .or_else(|| arguments["path"].as_str())?
        .to_owned();
    let count = page["next_page_arguments"]["line_count"]
        .as_u64()
        .or_else(|| arguments["line_count"].as_u64());
    page["content"] = Value::from("");
    page["next_page_arguments"] = json!({"path": path, "start_line": total, "line_count": count});
    page["page_cut"] = Value::from(
        "Only the lines shown fit in this round; next_page_arguments goes on from the next one.",
    );
    let room = cap.saturating_sub(weight(&page.to_string()));
    let mut used = 0;
    let mut kept = 0;
    for line in content.split('\n') {
        let size = weight(&Value::from(line).to_string());
        if used + size > room {
            break;
        }
        used += size;
        kept += 1;
    }
    if kept == 0 {
        return None;
    }
    let lines: Vec<&str> = content.split('\n').take(kept).collect();
    page["content"] = Value::from(lines.join("\n"));
    page["next_page_arguments"]["start_line"] = Value::from(start + kept as u64);
    if count.is_none() {
        page["next_page_arguments"]
            .as_object_mut()?
            .remove("line_count");
    }
    Some(page.to_string())
}

/// A tool result as inlined into the frame, weighing at most about `cap`.
fn inline(output: &str, reference: &str, cap: usize) -> String {
    if output.len() <= cap && weight(output) <= cap {
        return output.to_owned();
    }
    // A structured result keeps its shape: each long string field is clipped on its
    // own, so small fields such as exit_code, total_lines or next_page_arguments stay
    // visible however long stdout or content is.
    if let Ok(Value::Object(mut fields)) = serde_json::from_str::<Value>(output) {
        // Each string weighs as it is written, escapes included: JSON or coloured
        // output in a field is largely `\"`, `\n` and `\u001b`, which counted as the
        // object's own would leave its fields no room at all.
        let written = |text: &str| weight(&Value::from(text).to_string()).saturating_sub(2);
        let mut strings: Vec<(String, usize)> = fields
            .iter()
            .filter_map(|(key, value)| value.as_str().map(|s| (key.clone(), written(s))))
            .collect();
        strings.sort_by_key(|(_, len)| *len);
        let skeleton = Value::Object(
            fields
                .iter()
                .map(|(key, value)| {
                    let value = if value.is_string() {
                        Value::from("")
                    } else {
                        value.clone()
                    };
                    (key.clone(), value)
                })
                .collect(),
        );
        // Shorter fields stay whole; what they leave over is shared by the longer.
        let mut room = cap.saturating_sub(weight(&skeleton.to_string()));
        let mut remaining = strings.len();
        for (key, len) in strings {
            let allowed = len.min(room / remaining);
            remaining -= 1;
            room -= allowed;
            if allowed < len {
                let text = fields.get(&key).and_then(Value::as_str).unwrap_or_default();
                // `clip` weighs the text as it is: its escapes take the rest.
                let plain = (allowed as u128 * weight(text) as u128 / len as u128) as usize;
                let clipped = clip(text, plain, reference);
                fields.insert(key, Value::String(clipped));
            }
        }
        let shaped = Value::Object(fields).to_string();
        if weight(&shaped) <= cap + cap / 4 {
            return shaped;
        }
    }
    clip(output, cap, reference)
}

/// One line naming what an older exchange did and how to get it back.
fn label(index: usize, call: &ToolCall, output: &str) -> String {
    let arguments: Value = serde_json::from_str(&call.arguments).unwrap_or(Value::Null);
    let subject = [
        "path",
        "command",
        "pattern",
        "session_id",
        "ref",
        "url",
        "query",
        "source",
    ]
    .iter()
    .find_map(|key| arguments[*key].as_str())
    .or_else(|| arguments["edits"][0]["path"].as_str())
    .map(|s| format!(" {}", shorten(s, 60)))
    .unwrap_or_default();
    let failed = serde_json::from_str::<Value>(output)
        .ok()
        .and_then(|v| v.get("error").filter(|e| !e.is_null()).cloned())
        .is_some();
    format!(
        "[tool:{index}] {}{subject} -> {} bytes{}",
        call.name,
        output.len(),
        if failed { ", failed" } else { "" }
    )
}

/// What a folded round keeps of the model's own text, labelled `note:N`: its notes on
/// what it found. A long note keeps its start; `recall note:N` returns all of it.
fn note(index: usize, text: &str) -> Option<String> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    let kept = head(text, NOTE_BYTES);
    Some(if kept.len() < text.len() {
        format!(
            "[note:{index}] {kept}… [{} more bytes: recall note:{index}]",
            text.len() - kept.len()
        )
    } else {
        format!("[note:{index}] {kept}")
    })
}

/// How far the rounds are folded: the first `folded` show as labels and notes, and of
/// those the first `terse` only as one line of reference ranges.
#[derive(Clone, Copy, Default)]
pub(super) struct Folding {
    pub folded: usize,
    pub terse: usize,
}

/// Tokens of the one line that stands for the terse rounds.
const TERSE_TOKENS: usize = 64;

/// How far to fold for the next call. Neither count shrinks within a request, and once
/// the frame is over budget it folds down to about three quarters of it, so the rounds that
/// follow append to an unchanged prefix instead of shifting it every round. Rounds fold
/// to labels first; only when labels and notes alone overflow do the oldest go terse,
/// which bounds the frame however many rounds a task takes. The latest round is always
/// inline: the model has not seen its results yet.
pub(super) fn fold(fixed: usize, rounds: &[Round], previous: Folding, budget: usize) -> Folding {
    let total = |k: usize, t: usize| {
        fixed
            + if t > 0 { TERSE_TOKENS } else { 0 }
            + rounds[t..k].iter().map(|r| r.folded_tokens).sum::<usize>()
            + rounds[k..].iter().map(|r| r.inline_tokens).sum::<usize>()
    };
    let mut k = previous.folded.min(rounds.len());
    let mut t = previous.terse.min(k);
    if total(k, t) <= budget {
        return Folding {
            folded: k,
            terse: t,
        };
    }
    // Three quarters of the budget, or, when the request, the recent exchanges and the
    // index already take more than half of it, half of the room left for the rounds;
    // a target the rounds cannot reach would fold every one of them at once.
    let target = (budget * 3 / 4).max(fixed + budget.saturating_sub(fixed) / 2);
    while k + 1 < rounds.len() && total(k, t) > target {
        k += 1;
    }
    while t < k && total(k, t) > target {
        t += 1;
    }
    Folding {
        folded: k,
        terse: t,
    }
}

/// One step further than `folding`, for a frame that still does not fit: every earlier
/// round to its labels and notes first, then the oldest notes, a quarter of those left
/// at a time, to the one terse line; `None` once all that may fold has. Folding all at
/// once would hide every note the model wrote for the rest of the request.
fn fold_further(rounds: &[Round], folding: Folding) -> Option<Folding> {
    let last = rounds.len().saturating_sub(1);
    if folding.folded < last {
        return Some(Folding {
            folded: last,
            terse: folding.terse.min(last),
        });
    }
    let left = folding.folded.saturating_sub(folding.terse);
    (left > 0).then(|| Folding {
        folded: folding.folded,
        terse: folding.terse + left.div_ceil(4),
    })
}

/// Told to a model that makes the same call, and gets the same result, round after round.
const REPEATED: &str = "This exact call returned exactly this in each of the last rounds as \
    well; running it again will not change it. Use the result, or try something different.";

/// `output`, with a note when the last two rounds each made this exact call and got
/// exactly this back. A model stuck in such a loop would otherwise spend every round
/// of the request on it; the ordinary fix-and-retest cycle, whose result changes or
/// which edits between runs, is left alone.
fn repeat_note(rounds: &[Round], call: &ToolCall, output: String) -> String {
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
        .iter()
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

/// Whether two calls name the same tool with the same arguments, however their JSON
/// is spaced or ordered.
/// Whether a call may change what a later one finds: anything but looking around.
fn changes_things(name: &str) -> bool {
    !(matches!(name, "recall" | "read_process_output" | "list_processes")
        || matches!(
            crate::agent::tools::catalog::group(name),
            Some("workspace-browser" | "web" | "ask-user")
        ))
}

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

/// The messages for the next model call, rebuilt from scratch.
/// The index of earlier requests, oldest first, within `budget`. When not all fit, the
/// first requests keep up to a quarter of it, since a conversation's rules and setup
/// are usually stated at its start, and the newest fill the rest; the ones between are
/// one line saying how to reach them. A request repeated word for word points at its
/// first occurrence instead of being listed again.
fn index_lines(prior: &[Prior], budget: usize) -> Vec<String> {
    let mut first: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    for (i, prior) in prior.iter().enumerate() {
        first.entry(prior.request.trim()).or_insert(i);
    }
    let line = |i: usize| {
        let prior = &prior[i];
        let mut outcome = if prior.reply.trim().is_empty() {
            "no reply".to_owned()
        } else {
            format!("replied {} chars", prior.reply.chars().count())
        };
        if !prior.tools.is_empty() {
            outcome.push_str(&format!(", {} tool results", prior.tools.len()));
        }
        let text = match first.get(prior.request.trim()) {
            Some(&earlier) if earlier < i => format!("same request as request:{earlier}"),
            _ => shorten(&prior.request, PRIOR_CHARS),
        };
        format!("[request:{i}] {text} ({outcome})")
    };
    let lines: Vec<String> = (0..prior.len()).map(line).collect();
    let cost = |line: &String| weight(line) + 1;
    if lines.iter().map(cost).sum::<usize>() <= budget {
        return lines;
    }
    // The oldest, then the newest; at least one of each.
    let mut used = 0;
    let mut head = 0;
    while head < lines.len() && (head == 0 || used + cost(&lines[head]) <= budget / 4) {
        used += cost(&lines[head]);
        head += 1;
    }
    let mut tail = lines.len();
    while tail > head && (tail == lines.len() || used + cost(&lines[tail - 1]) <= budget) {
        used += cost(&lines[tail - 1]);
        tail -= 1;
    }
    let mut index: Vec<String> = lines[..head].to_vec();
    if tail > head {
        index.push(format!(
            "[request:{head}] to [request:{}]: {} requests, not listed. Recall with a query to \
             search them, or recall one of these references.",
            tail - 1,
            tail - head
        ));
    }
    index.extend_from_slice(&lines[tail..]);
    index
}

pub(super) fn render(frame: &Frame, rounds: &[Round], folding: Folding) -> Vec<Message> {
    let Folding { folded, terse } = folding;
    let mut messages = frame.base.clone();
    if let Some(system) = messages.first_mut() {
        system.content.push_str(
            "\n\nYou work by calling tools. Each round you see the current request, the \
             recent conversation, and this request's tool calls with their results. When \
             the context grows long, older tool results fold into one-line labels; older \
             requests are listed as an index. Call `recall` with a reference such as \
             `tool:3`, `note:2` or `request:1` to read the full text behind a label or an \
             omission note, or with a `query` to search everything earlier for a name or \
             phrase. A result you have seen may fold away later, but what you write beside \
             your tool calls stays as your note: write down the facts you will need from a \
             result as soon as you have read it, instead of reading it again. When the \
             request is done, \
             answer without calling a tool.",
        );
    }
    let recent = frame.prior.len().saturating_sub(RECENT_REQUESTS);
    if recent > 0 {
        let lines = index_lines(&frame.prior[..recent], frame.index_bytes);
        let mut index = format!(
            "Earlier requests in this conversation, oldest first. Rules, preferences and facts \
             the user stated in them still hold unless a later request replaced them. Recall a \
             reference for the full text, the reply and its tool results:\n{}",
            lines.join("\n")
        );
        // After a few requests that only say to go on, the task they go on with would be
        // one flattened index line: it stays in full.
        let short = |text: &str| text.trim().chars().count() <= CONTINUE_CHARS;
        if short(&frame.current.content)
            && frame.prior[recent..]
                .iter()
                .all(|prior| short(&prior.request))
            && let Some(task) = frame.prior[..recent]
                .iter()
                .rposition(|prior| !short(&prior.request))
        {
            let reference = format!("request:{task}");
            index.push_str(&format!(
                "\n\nThe task the latest requests go on with, {reference}, in full:\n{}",
                clip(&frame.prior[task].request, frame.recent_bytes, &reference)
            ));
        }
        messages.push(Message::text(Role::User, index));
    }
    for (i, prior) in frame.prior.iter().enumerate().skip(recent) {
        let reference = format!("request:{i}");
        messages.push(Message::text(
            Role::User,
            clip(&prior.request, frame.recent_bytes, &reference),
        ));
        let mut reply = if prior.reply.trim().is_empty() {
            "[no reply]".to_owned()
        } else {
            clip(&prior.reply, frame.recent_bytes, &reference)
        };
        if !prior.tools.is_empty() {
            reply.push_str(&format!(
                "\n\n[{} tool results behind this reply: recall {reference}/tool:0 to {reference}/tool:{}, or search them with a query.]",
                prior.tools.len(),
                prior.tools.len() - 1
            ));
        }
        messages.push(Message::text(Role::Assistant, reply));
    }
    messages.push(frame.current.clone());
    if folded > 0 {
        let mut lines: Vec<String> = Vec::new();
        if terse > 0 {
            let calls: usize = rounds[..terse].iter().map(|r| r.exchanges.len()).sum();
            lines.push(format!(
                "[note:0] to [note:{}] and [tool:0] to [tool:{}]: the {terse} oldest rounds and \
                 their {calls} tool calls, folded further to fit. Recall a reference, or search \
                 them with a query.",
                terse - 1,
                calls.saturating_sub(1),
            ));
        }
        for (i, round) in rounds.iter().enumerate().take(folded).skip(terse) {
            lines.extend(note(i, &round.text));
            lines.extend(round.exchanges.iter().map(|e| e.label.clone()));
        }
        messages.push(Message::text(
            Role::User,
            format!(
                "Earlier tool calls in this request, folded into labels. Recall a reference for \
                 its full text, or recall with a query to search all of them at once:\n{}",
                lines.join("\n")
            ),
        ));
    }
    // Only the latest pictures are sent again with each round.
    let mut images_left = MAX_IMAGES;
    let mut left_out = 0;
    let mut images: Vec<Vec<&Exchange>> = rounds[folded..]
        .iter()
        .rev()
        .map(|round| {
            let viewed: Vec<&Exchange> = round
                .exchanges
                .iter()
                .filter(|exchange| exchange.image.is_some())
                .collect();
            let kept = viewed.len().min(images_left);
            images_left -= kept;
            left_out += viewed.len() - kept;
            viewed[viewed.len() - kept..].to_vec()
        })
        .collect();
    images.reverse();
    let newest = images.iter().rposition(|images| !images.is_empty());
    for (index, (round, images)) in rounds[folded..].iter().zip(images).enumerate() {
        messages.push(Message {
            replay: Some(Replay {
                turn: RecordedTurn {
                    origin: round.origin.clone(),
                    text: round.text.clone(),
                    calls: round
                        .exchanges
                        .iter()
                        .map(|exchange| RecordedCall {
                            index: exchange.call.index,
                            id: exchange.call.id.clone(),
                            name: exchange.call.name.clone(),
                            arguments: exchange.call.arguments.clone(),
                        })
                        .collect(),
                    output: round.output.clone(),
                    reasoning: round.reasoning.clone(),
                },
                results: round.exchanges.iter().map(|e| e.shown.clone()).collect(),
            }),
            ..Message::text(Role::Assistant, "")
        });
        if !images.is_empty() {
            let names: Vec<String> = images
                .iter()
                .map(|exchange| {
                    // A file viewed, or the MCP tool that returned the picture.
                    let path = serde_json::from_str::<Value>(&exchange.output)
                        .ok()
                        .and_then(|output| output["path"].as_str().map(str::to_owned))
                        .unwrap_or_else(|| exchange.call.name.clone());
                    format!("[tool:{}] {path}", exchange_index(rounds, exchange))
                })
                .collect();
            let mut text = format!(
                "The images you asked to view, in order: {}",
                names.join(", ")
            );
            if left_out > 0 && newest == Some(index) {
                text.push_str(&format!(
                    "\n\nOnly the latest {MAX_IMAGES} images are sent; {left_out} viewed earlier \
                     in this request are not. View one again if you need it."
                ));
            }
            messages.push(Message {
                attachments: images.iter().filter_map(|e| e.image.clone()).collect(),
                ..Message::text(Role::User, text)
            });
        }
    }
    messages
}

/// Where `exchange` stands among all the calls of `rounds`, as `tool:N` counts.
fn exchange_index(rounds: &[Round], exchange: &Exchange) -> usize {
    rounds
        .iter()
        .flat_map(|round| &round.exchanges)
        .position(|e| std::ptr::eq(e, exchange))
        .unwrap_or_default()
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

pub(super) fn recall_definition() -> Value {
    json!({
        "name": "recall",
        "description": "Read back earlier context that is no longer shown in full. With ref, return the full text behind a reference such as tool:3 (an earlier tool result in this request), note:2 (what you wrote beside your tool calls in round 2 of this request), request:1 (an earlier request, its reply and the list of its tool results) or request:1/tool:0 (one tool result of an earlier request). With query, search every earlier tool result, note and request in this conversation for lines containing the text (case-insensitive) and return each matching line with its reference and offset, oldest first, so the last match is the most recent; recall a match's ref from its offset to read on from that line. Prefer query when you need specific facts; it is one call instead of rereading. offset pages through long results or many matches.",
        "parameters": {
            "type": "object",
            "properties": {
                "ref": {"type": "string"},
                "query": {"type": "string", "minLength": 1},
                "offset": {"type": "integer", "minimum": 0}
            },
            "additionalProperties": false
        }
    })
}

/// Resolve a `recall` reference against this request's exchanges (the finished
/// rounds, then the calls already run in the current one) and earlier requests. A
/// page is at most `page` bytes, the room this call has in its round, so recalling
/// can never overflow the frame; `next_offset` reaches the rest.
fn recall(
    arguments: &str,
    frame: &Frame,
    rounds: &[Round],
    pending: &[Exchange],
    page: usize,
) -> String {
    let args: Value = serde_json::from_str(arguments).unwrap_or(Value::Null);
    let reference = args["ref"].as_str().unwrap_or("");
    let offset = crate::workspace::tools::number(&args, "offset").unwrap_or(0) as usize;
    if let Some(query) = args["query"].as_str().filter(|q| !q.trim().is_empty()) {
        return search(query, offset, frame, rounds, pending, page);
    }
    let Some(text) = text_of(reference, frame, rounds, pending) else {
        return json!({"error":format!("unknown reference: {reference}")}).to_string();
    };
    let mut start = offset.min(text.len());
    while !text.is_char_boundary(start) {
        start -= 1;
    }
    let page = head(&text[start..], page);
    let mut result = json!({
        "ref": reference,
        "offset": start,
        "total_bytes": text.len(),
        "content": page,
        "next_offset": (start + page.len() < text.len()).then_some(start + page.len()),
    });
    // Rereading the same part of a result again and again is how a long task runs out
    // of rounds (a measured run recalled each part up to a dozen times); a search gets
    // the facts in one call. Reading on, page by page, is not rereading.
    let before = rounds
        .iter()
        .flat_map(|r| &r.exchanges)
        .chain(pending)
        .filter(|e| e.call.name == "recall")
        .filter(|e| {
            let args: Value = serde_json::from_str(&e.call.arguments).unwrap_or(Value::Null);
            args["ref"] == reference
                && args.get("query").is_none_or(Value::is_null)
                && crate::workspace::tools::number(&args, "offset").unwrap_or(0) as usize == offset
        })
        .count();
    if before > 0 {
        result["hint"] = json!(format!(
            "You have read {reference} {} times before. To find specific facts, recall with a \
             query instead: it searches every earlier result in one call. Note what you need \
             beside your tool calls, since that text stays visible.",
            before
        ));
    }
    result.to_string()
}

/// The full text behind a `recall` reference, as recalling it pages through it.
fn text_of(
    reference: &str,
    frame: &Frame,
    rounds: &[Round],
    pending: &[Exchange],
) -> Option<String> {
    match reference.split_once(':') {
        Some(("note", n)) => n
            .parse::<usize>()
            .ok()
            .and_then(|i| rounds.get(i))
            .map(|r| r.text.clone()),
        Some(("tool", n)) => n.parse::<usize>().ok().and_then(|i| {
            rounds
                .iter()
                .flat_map(|r| &r.exchanges)
                .chain(pending)
                .nth(i)
                .map(|e| readable(&e.output))
        }),
        Some(("request", rest)) => match rest.split_once("/tool:") {
            Some((n, m)) => n
                .parse::<usize>()
                .ok()
                .and_then(|i| frame.prior.get(i))
                .zip(m.parse::<usize>().ok())
                .and_then(|(p, m)| p.tools.get(m))
                .map(|(_, output)| readable(output)),
            None => rest
                .parse::<usize>()
                .ok()
                .and_then(|i| frame.prior.get(i))
                .map(|p| {
                    let tools: Vec<String> = p
                        .tools
                        .iter()
                        .enumerate()
                        .map(|(m, (label, output))| {
                            format!("{reference}/tool:{m} {label} -> {} bytes", output.len())
                        })
                        .collect();
                    json!({"request": p.request, "reply": p.reply, "tool_results": tools})
                        .to_string()
                }),
        },
        _ => None,
    }
}

/// A long matching line cut to a weight of about `bytes` around its first match of
/// `needle` (lowercase), so that the match itself shows; clipping it at both ends would
/// often cut out the very text searched for.
fn around(
    line: &str,
    needle: &str,
    bytes: usize,
    reference: &str,
    offset: Option<usize>,
) -> String {
    if line.len() <= bytes && weight(line) <= bytes {
        return line.to_owned();
    }
    let Some(at) = find_lowercase(line, needle) else {
        return clip(line, bytes, reference);
    };
    let before = tail(&line[..at], bytes / 4);
    let rest = head(&line[at..], bytes.saturating_sub(weight(before)));
    let (start, end) = (at - before.len(), at + rest.len());
    let mut shown = String::new();
    if start > 0 {
        shown.push_str(&format!("[... {start} bytes before ...] "));
    }
    shown.push_str(before);
    shown.push_str(rest);
    if end < line.len() {
        let after = line.len() - end;
        shown.push_str(&match offset {
            Some(offset) => format!(
                " [... {after} bytes after; recall {{\"ref\":\"{reference}\",\"offset\":{offset}}} reads on from this line ...]"
            ),
            None => format!(
                " [... {after} bytes after; recall {{\"ref\":\"{reference}\"}} returns the full result ...]"
            ),
        });
    }
    shown
}

/// Where `needle`, in lowercase, first occurs in `line` ignoring case, as a byte offset
/// into `line`. Lowercasing can change a character's length, so the offset is mapped
/// back character by character.
fn find_lowercase(line: &str, needle: &str) -> Option<usize> {
    let mut lowered = String::with_capacity(line.len());
    let mut starts = Vec::new();
    for (i, c) in line.char_indices() {
        starts.push((lowered.len(), i));
        lowered.extend(c.to_lowercase());
    }
    let at = lowered.find(needle)?;
    let k = starts.partition_point(|(lower, _)| *lower <= at);
    Some(starts.get(k.checked_sub(1)?)?.1)
}

/// Where `line` lies in `text`, from `from` on if it occurs there, as it is or as a
/// JSON string escapes it: a JSON result's lines are searched in its string fields.
fn locate(text: &str, line: &str, from: usize) -> Option<(usize, usize)> {
    let escaped = serde_json::to_string(line).ok()?;
    let escaped = &escaped[1..escaped.len() - 1];
    [line, escaped].into_iter().find_map(|needle| {
        text.get(from..)
            .and_then(|rest| rest.find(needle))
            .map(|i| from + i)
            .or_else(|| text.find(needle))
            .map(|at| (at, at + needle.len()))
    })
}

/// A tool result as `recall` pages through it: a JSON object's fields one by one, each
/// text as it is, so a line copied from it, as `edit_file` takes one, needs no unescaping.
fn readable(output: &str) -> String {
    let Ok(Value::Object(fields)) = serde_json::from_str::<Value>(output) else {
        return output.to_owned();
    };
    fields
        .iter()
        .map(|(key, value)| match value {
            Value::String(text) if text.contains('\n') => format!("{key}:\n{text}"),
            Value::String(text) => format!("{key}: {text}"),
            other => format!("{key}: {other}"),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The lines of a tool result as a reader sees them: a JSON result's string fields
/// split on their own newlines, not one escaped line.
fn lines(output: &str) -> Vec<String> {
    fn collect(value: &Value, out: &mut Vec<String>) {
        match value {
            Value::String(s) => out.extend(s.lines().map(str::to_owned)),
            Value::Array(items) => items.iter().for_each(|v| collect(v, out)),
            Value::Object(fields) => fields.values().for_each(|v| collect(v, out)),
            _ => {}
        }
    }
    match serde_json::from_str::<Value>(output) {
        Ok(value) => {
            let mut out = Vec::new();
            collect(&value, &mut out);
            out
        }
        Err(_) => output.lines().map(str::to_owned).collect(),
    }
}

/// Lines of earlier requests and tool results containing `query`, oldest first, each
/// with the reference it came from. Recall pages are skipped: they repeat a result
/// that is searched already.
fn search(
    query: &str,
    offset: usize,
    frame: &Frame,
    rounds: &[Round],
    pending: &[Exchange],
    page: usize,
) -> String {
    let needle = query.to_lowercase();
    let mut matches: Vec<(String, String)> = Vec::new();
    for (i, prior) in frame.prior.iter().enumerate() {
        for line in prior.request.lines().chain(prior.reply.lines()) {
            if line.to_lowercase().contains(&needle) {
                matches.push((format!("request:{i}"), line.to_owned()));
            }
        }
        for (m, (_, output)) in prior.tools.iter().enumerate() {
            for line in lines(output) {
                if line.to_lowercase().contains(&needle) {
                    matches.push((format!("request:{i}/tool:{m}"), line));
                }
            }
        }
    }
    let mut index = 0;
    let mut tool = |exchange: &Exchange, matches: &mut Vec<(String, String)>| {
        // Recall pages repeat what is searched already.
        if exchange.call.name != "recall" {
            for line in lines(&exchange.output) {
                if line.to_lowercase().contains(&needle) {
                    matches.push((format!("tool:{index}"), line));
                }
            }
        }
        index += 1;
    };
    for (r, round) in rounds.iter().enumerate() {
        for line in round.text.lines() {
            if line.to_lowercase().contains(&needle) {
                matches.push((format!("note:{r}"), line.to_owned()));
            }
        }
        for exchange in &round.exchanges {
            tool(exchange, &mut matches);
        }
    }
    for exchange in pending {
        tool(exchange, &mut matches);
    }
    let total = matches.len();
    let mut shown = Vec::new();
    let mut used = 0;
    let mut next = None;
    // Where each shown line starts in the text its reference pages through, so that
    // recalling the reference from there reads on from the match.
    let mut texts: std::collections::HashMap<String, (Option<String>, usize)> =
        std::collections::HashMap::new();
    for (index, (reference, line)) in matches.into_iter().enumerate().skip(offset) {
        let (text, cursor) = texts
            .entry(reference.clone())
            .or_insert_with(|| (text_of(&reference, frame, rounds, pending), 0));
        let at = text
            .as_deref()
            .and_then(|text| locate(text, &line, *cursor));
        if let Some((_, end)) = at {
            *cursor = end;
        }
        let at = at.map(|(start, _)| start);
        let line = around(&line, &needle, 600, &reference, at);
        let mut entry = json!({"ref": reference, "line": line});
        if let Some(at) = at {
            entry["offset"] = json!(at);
        }
        let size = weight(&entry.to_string()) + 1;
        if used + size > page && !shown.is_empty() {
            next = Some(index);
            break;
        }
        used += size;
        shown.push(entry);
    }
    json!({"query": query, "total_matches": total, "matches": shown, "next_offset": next})
        .to_string()
}

/// The first sentence of a tool's description, which says what it does.
fn first_sentence(text: &str) -> &str {
    let mut from = 0;
    while let Some(at) = text[from..].find(['.', '。', '\n']) {
        let end = from + at;
        let sentence = text[..end].trim();
        let after = text[end..].chars().nth(1);
        let ends = match text[end..].chars().next() {
            Some('\n') => !sentence.is_empty(),
            Some('。') => return &text[..end + '。'.len_utf8()],
            _ => {
                after.is_none_or(char::is_whitespace)
                    && !["e.g", "i.e", "etc"]
                        .iter()
                        .any(|word| sentence.ends_with(word))
            }
        };
        if ends {
            return if text[end..].starts_with('.') {
                &text[..end + 1]
            } else {
                text[..end].trim_end()
            };
        }
        from = end + 1;
    }
    text
}

/// Tokens the rendered messages may take, after the tool definitions and the
/// model's output reserve.
fn frame_budget(settings: &Settings, tool_specs: &[Value]) -> usize {
    let tools = estimate_tokens(&json!(tool_specs).to_string());
    // Most of the window: folding is for overflow, and a measured 96K-token read kept
    // inline lost nothing. The tenth left over absorbs estimation error.
    (input_limit(settings).saturating_sub(tools) * 9 / 10).clamp(FRAME_TOKENS_MIN, FRAME_TOKENS_MAX)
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
    let mut frame = split(prepared, transcript)?;
    let mut definitions = tools.definitions();
    // Pictures go only to models known to take them.
    if !settings.model_takes_images(&settings.model) {
        definitions.retain(|definition| definition["name"] != "view_image");
    }
    // On a small window, as local models are often run with, the tools say only what
    // they do: their full descriptions would take much of it.
    if estimate_tokens(&json!(definitions).to_string()) > input_limit(settings) / 4 {
        for definition in &mut definitions {
            if let Some(description) = definition["description"].as_str() {
                definition["description"] = json!(first_sentence(description));
            }
        }
    }
    // `recall` reads back earlier tool results; with every tool group disabled there
    // are none, and the request must advertise no tools at all.
    if !definitions.is_empty() {
        definitions.push(recall_definition());
    }
    let tool_specs: Vec<Value> = definitions
        .iter()
        .map(|d| json!({"type":"function","function":d}))
        .collect();
    let tools_tokens = estimate_tokens(&json!(tool_specs).to_string());
    if !tool_specs.is_empty() && tools_tokens + FRAME_TOKENS_MIN > input_limit(settings) {
        let (model, window) = (&settings.model, settings.context_window());
        return Err(tf!(
            "{model} 的上下文窗口（{window} tokens）放不下工作区对话：仅工具说明就约占 {tools_tokens} tokens。请用更长的上下文长度加载模型（至少 16K），或在“设置 → 模型服务 → 高级连接 → 上下文窗口”里改正，或在“设置 → 工作区与工具”里关掉用不到的工具；不选工作区可以直接对话。",
            "{model}'s context window ({window} tokens) is too small for a workspace chat: the tools alone take about {tools_tokens}. Load the model with a longer context (16K or more), correct it under Settings → Model services → Advanced connection → Context window, or switch off tools you do not need under Settings → Workspace and tools; without a workspace it can chat as it is."
        ));
    }
    let budget = frame_budget(settings, &tool_specs);
    // The index of earlier requests takes at most about a quarter of the frame.
    frame.index_bytes = budget.min(INDEX_BYTES);
    // The recent requests and their replies, four messages, take at most about half the
    // frame together; on a small window a long earlier reply would otherwise crowd out
    // the new request. What is cut stays one `recall request:N` away.
    frame.recent_bytes = (budget / 2).clamp(MIN_SHARE_BYTES, INLINE_BYTES);
    // Pictures and documents on the request count as the model counts them, not as
    // the text of their data.
    let fixed = body_tokens(&inference::request_body(
        settings,
        &render(&frame, &[], Folding::default()),
    ));
    // One round may take about half the budget (four bytes a token, as `weight` counts
    // them), and no more than three quarters of what the request, the recent exchanges
    // and the index leave. The latest round is never folded, so this is what keeps a
    // single huge result, many parallel ones, or a page of dense Chinese text, from
    // overflowing a small window after a long request.
    let round_bytes = (budget * 2)
        .min(budget.saturating_sub(fixed) * 3)
        .max(MIN_INLINE_BYTES);
    let cap = round_bytes.clamp(MIN_INLINE_BYTES, INLINE_BYTES);
    let mut rounds: Vec<Round> = Vec::new();
    let mut folding = Folding::default();
    let mut calls = 0;
    // Estimated over actual input tokens, from the last reported usage of this model. The
    // estimate is a byte heuristic; where the provider counts more (code, JSON, some
    // tokenizers) the budget shrinks to match, so the frame still fits, and where it
    // counts fewer (Chinese for DeepSeek or Qwen) it grows.
    let mut scale = super::super::context::calibration(settings);
    for round in 1..=MAX_ROUNDS {
        let last = round == MAX_ROUNDS;
        let body_for = |frame: &Frame, rounds: &[Round], folding: Folding| {
            let mut messages = render(frame, rounds, folding);
            if last {
                messages.push(Message::text(Role::User, WRAP_UP));
            } else if round == MAX_ROUNDS - 1 {
                messages.push(Message::text(Role::User, SAVE_NOW));
            }
            let mut body = inference::request_body(settings, &messages);
            if !tool_specs.is_empty() {
                body["tools"] = json!(tool_specs);
            }
            if let Some(interaction) = interaction {
                body["_janus_cache_key"] = json!(inference::cache_key(settings, interaction.chat));
            }
            (body, messages.len())
        };
        // The check uses the same calibration as `scale`.
        let fits = |body: &Value| super::super::context::validate_packet(settings, body);
        folding = fold(fixed, &rounds, folding, (budget as f64 * scale) as usize);
        let (mut body, mut count) = body_for(&frame, &rounds, folding);
        let mut estimate = match fits(&body) {
            Ok(estimate) => estimate,
            // Fold further, step by step, then clip the latest round's results harder,
            // before giving up.
            Err(mut error) if !rounds.is_empty() => loop {
                match fold_further(&rounds, folding) {
                    Some(next) => folding = next,
                    None if rounds.last_mut().is_some_and(Round::shrink) => {}
                    None => return Err(error),
                }
                (body, count) = body_for(&frame, &rounds, folding);
                match fits(&body) {
                    Ok(estimate) => break estimate,
                    Err(next) => error = next,
                }
            },
            Err(error) => return Err(error),
        };
        crate::trace::event(|| {
            json!({"event":"loop_frame","round":round,"messages":count,
                   "rounds":rounds.len(),"folded":folding.folded,"terse":folding.terse,
                   "budget":budget,"scale":scale,"frame_bytes":body.to_string().len()})
        });
        reporter.model_started(round);
        let mut result = stream_round(settings, &body, reporter, reply, true, &|calls| {
            resolve_names(tools, calls)
        })
        .await;
        // The service counted more than estimated, as a lockfile or minified code after
        // a frame of prose can make it: from now on a quarter more is counted, and the
        // round goes once more folded further, and the latest clipped, to fit.
        if result
            .as_ref()
            .is_err_and(|error| error.contains(inference::CONTEXT_LIMIT_TAG))
        {
            // Never fewer than estimated: a count learned from other text, such as
            // Chinese, says too little about this one.
            let counted = ((estimate as f64 / scale) as usize).max(estimate);
            super::super::context::calibrate(settings, estimate, counted + counted / 4);
            scale = super::super::context::calibration(settings);
            // At least one step: the same frame would only be refused again.
            let refit = if rounds.is_empty() {
                // The first round has nothing of its own to fold: the earlier requests
                // and replies it shows take a quarter of what they took, if that is less.
                let before = body.to_string().len();
                frame.recent_bytes = (frame.recent_bytes / 4).max(MIN_SHARE_BYTES);
                frame.index_bytes = (frame.index_bytes / 4).max(MIN_SHARE_BYTES);
                (body, count) = body_for(&frame, &rounds, folding);
                if body.to_string().len() < before {
                    fits(&body).ok()
                } else {
                    None
                }
            } else {
                loop {
                    match fold_further(&rounds, folding) {
                        Some(next) => folding = next,
                        None if rounds.last_mut().is_some_and(Round::shrink) => {}
                        None => break None,
                    }
                    (body, count) = body_for(&frame, &rounds, folding);
                    if let Ok(estimate) = fits(&body) {
                        break Some(estimate);
                    }
                }
            };
            if let Some(refit) = refit {
                estimate = refit;
                crate::trace::event(
                    || json!({"event":"loop_refit","round":round,"messages":count,"scale":scale}),
                );
                reporter.model_started(round);
                result = stream_round(settings, &body, reporter, reply, false, &|calls| {
                    resolve_names(tools, calls)
                })
                .await;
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
            super::super::context::calibrate(settings, estimate, actual as usize);
            scale = super::super::context::calibration(settings);
        }
        crate::trace::event(|| {
            json!({"event":"loop_usage","round":round,
                   "input_tokens":turn.usage.input_tokens(),
                   "cached_tokens":turn.usage.cached_tokens(),
                   "output_tokens":turn.usage.reported_output()})
        });
        // Report what this turn cost and which service answered: the composer shows
        // the context meter for that service, and later requests round-robin from it.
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
        let text = std::mem::take(&mut turn.text);
        if last {
            // The wrap-up round still asked for tools. Its calls are not run; whatever
            // it said, already shown, is the reply.
            reporter.calls_past_the_limit();
            if text.trim().is_empty() {
                break;
            }
            return Ok(());
        }
        // Parallel calls of one round share its room.
        let share = (round_bytes / turn.calls.len()).clamp(MIN_SHARE_BYTES, cap);
        let mut exchanges: Vec<Exchange> = Vec::new();
        let mut calls_left = std::mem::take(&mut turn.calls).into_iter().peekable();
        while let Some(call) = calls_left.next() {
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
                exchanges.push(Exchange::new(calls + exchanges.len(), call, output, share));
                continue;
            }
            // Calls that wait on the network and need no approval, side by side in the
            // round, run at the same time: five pages take as long as the slowest.
            let alongside = |call: &ToolCall| {
                matches!(call.name.as_str(), "fetch_url" | "web_search")
                    && !tools.asks(&call.name, &call.arguments, interaction.map(|i| i.request))
            };
            if alongside(&call) && calls_left.peek().is_some_and(&alongside) {
                // A few at a time: each holds a connection and up to a page in memory,
                // and search engines turn away bursts.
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
                for (call, result) in group.into_iter().zip(results) {
                    let output = repeat_note(&rounds, &call, result.output.clone());
                    reporter.tool_completed(&call, result);
                    exchanges.push(Exchange::new(calls + exchanges.len(), call, output, share));
                }
                continue;
            }
            reporter.tool_started(&call);
            let mut image = None;
            let output = if call.name == "recall" {
                let text = recall(&call.arguments, &frame, &rounds, &exchanges, share);
                reporter.tool_finished(&call, &text, None);
                text
            } else {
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
                image = result.image.take();
                let text = result.output.clone();
                reporter.tool_completed(&call, result);
                text
            };
            let output = match call.name.as_str() {
                "recall" => output,
                _ => repeat_note(&rounds, &call, output),
            };
            exchanges.push(
                Exchange::new(calls + exchanges.len(), call, output, share).with_image(image),
            );
        }
        calls += exchanges.len();
        // What the next round says starts a paragraph of its own; the break comes before
        // its model step, so its text still starts exactly where that step is placed.
        if !text.trim().is_empty() {
            reply(Reply::Text("\n\n".into()));
        }
        rounds.push(Round::new(
            rounds.len(),
            turn.origin.take(),
            text,
            turn.reasoning_content.take(),
            std::mem::take(&mut turn.output),
            exchanges,
        ));
    }
    Err(tf!(
        "已达到单次请求的 {MAX_ROUNDS} 轮模型调用上限（max_rounds={MAX_ROUNDS}），任务未完成；点“继续”可以接着做",
        "Reached the limit of {MAX_ROUNDS} model rounds for one request (max_rounds={MAX_ROUNDS}); the task is not finished. Click Continue to pick up where it left off"
    ))
}

/// Asks the model for one round of a tool loop, its text shown as it arrives. A round
/// asked again after its stream broke takes back what the abandoned attempt said first,
/// so nothing is shown twice, and what is shown ends up exactly the round's text.
/// With `refit`, the caller sends the round again, folded, when the service finds it too
/// long; what it began to say is then taken back, to be said again.
/// One round's turn, with its calls under the names of the tools they meant, as
/// `resolve` gives them, before it is recorded: later requests replay it as recorded.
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
    .await;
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
        use crate::agent::tools::catalog::{bare, key};
        if call.name != "recall" && key(bare(&call.name)) == "recall" {
            call.name = "recall".into();
        }
    }
}

#[cfg(test)]
#[path = "agent_loop_tests.rs"]
mod tests;
