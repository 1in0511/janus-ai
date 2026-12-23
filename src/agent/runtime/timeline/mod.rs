//! A conversation as the model works through it, and the frame that shows it.
//!
//! A conversation is one list of items in the order they happened: what the user asked,
//! the rounds of tool calls that followed, the reply. A frame shows it in three parts:
//!
//! - the system text;
//! - the folded part (`section`): earlier requests and replies as text, the oldest as an
//!   index, and every tool call as one line that says what came of it (`label`);
//! - what happened after the cut, word for word as it was first sent.
//!
//! The next frame only adds to this one, across requests as well, so that a service reads
//! the rest from its prompt cache. The cut moves when `janus_context::Cut` finds that
//! folding pays, or when the frame would outgrow its budget. When the cache is gone,
//! nothing has to stay where it was: then the frame shows the rounds most likely to be
//! needed again (`worth`), those of long ago right after the folded part.
//!
//! Nothing is lost by a fold: `recall` reads back or searches the whole list.
mod label;
mod recall;
mod section;
mod shown;
mod worth;

pub(super) use recall::definition as recall_definition;

use super::parts;
use crate::{
    agent::context::{Cache, IMAGE_TOKENS, body_tokens, estimate_tokens},
    domain::{
        Message, Role, Settings,
        attachment::Attachment,
        context::{Content, Frame, Part},
        transcript::{RecordedCall, RecordedTurn, Replay},
    },
    inference::{self, ToolCall},
};
use janus_context::{
    Candidate, Cut, FrameBudget, ItemCost, KEPT_IMAGES, MAX_IMAGES, Room, pick, weight,
};
use section::Section;
use serde_json::Value;
use std::{
    cell::OnceCell,
    collections::HashSet,
    hash::{Hash, Hasher},
    time::Instant,
};

/// The shortest a result of the newest round is clipped to when nothing else is left to
/// fold.
const MIN_CLIP_BYTES: usize = 256;
/// Earlier requests shown in full with their replies; older ones are only indexed, unless
/// a frame that is sent anew has room for them.
const RECENT_REQUESTS: usize = 2;
/// A request this short, such as "continue" or "yes, both", says little without what came
/// before it. In bytes: a Chinese character says as much as three letters.
const SHORT_REQUEST_BYTES: usize = 40;

/// One tool call and its result.
pub(super) struct Exchange {
    /// Its number in the conversation: `tool:N`.
    pub index: usize,
    pub call: ToolCall,
    pub output: String,
    /// The weight its result may have in its round.
    cap: usize,
    shown: OnceCell<String>,
    label: OnceCell<Option<String>>,
    /// A picture the call brought in, sent after its round for as long as its data is held.
    image: Option<Attachment>,
}

impl Exchange {
    pub(super) fn new(index: usize, call: ToolCall, output: String, cap: usize) -> Self {
        Self {
            index,
            call,
            output,
            cap,
            shown: OnceCell::new(),
            label: OnceCell::new(),
            image: None,
        }
    }

    pub(super) fn with_image(mut self, image: Option<Attachment>) -> Self {
        self.image = image;
        self
    }

    fn picture_sent(&self) -> bool {
        self.image
            .as_ref()
            .is_some_and(|image| image.data.is_some())
    }

    /// The result as its round shows it.
    pub(super) fn shown(&self) -> &str {
        self.shown
            .get_or_init(|| shown::shown(&self.call, &self.output, self.index, self.cap))
    }

    /// The line it folds into.
    fn label(&self) -> Option<&str> {
        self.label
            .get_or_init(|| label::label(self.index, &self.call, &self.output))
            .as_deref()
    }

    fn arguments(&self) -> Value {
        serde_json::from_str(&self.call.arguments).unwrap_or(Value::Null)
    }

    fn result(&self) -> Value {
        serde_json::from_str(&self.output).unwrap_or(Value::Null)
    }
}

/// One model turn that called tools: what it said, the provider blocks that must be
/// replayed with it, and the results of every call it made.
pub(super) struct Round {
    /// Its number in the conversation: `note:N`.
    pub index: usize,
    pub turn: RecordedTurn,
    pub exchanges: Vec<Exchange>,
    inline: OnceCell<usize>,
    folded: OnceCell<usize>,
}

impl Round {
    pub(super) fn new(index: usize, turn: RecordedTurn, exchanges: Vec<Exchange>) -> Self {
        Self {
            index,
            turn,
            exchanges,
            inline: OnceCell::new(),
            folded: OnceCell::new(),
        }
    }

    /// What it leaves behind once folded: the model's own words, and a line for each call.
    fn lines(&self) -> impl Iterator<Item = String> + '_ {
        label::note(self.index, self.turn.said()).into_iter().chain(
            self.exchanges
                .iter()
                .filter_map(|e| e.label().map(str::to_owned)),
        )
    }

    fn files(&self) -> impl Iterator<Item = String> + '_ {
        self.exchanges
            .iter()
            .flat_map(|e| label::files(&e.call.name, &e.arguments(), &e.result()))
    }

    fn measure(&self) -> usize {
        // A provider's own blocks repeat the text, the thinking and the calls beside
        // them; the request carries one or the other.
        let plain = estimate_tokens(&self.turn.text)
            + self.turn.reasoning.as_deref().map_or(0, estimate_tokens)
            + self
                .exchanges
                .iter()
                .map(|e| estimate_tokens(&e.call.arguments))
                .sum::<usize>();
        let native = self
            .turn
            .output
            .iter()
            .map(|o| estimate_tokens(&o.to_string()))
            .sum::<usize>();
        let more = match self.exchanges.is_empty() {
            true => estimate_tokens(&parts::instruction(&self.turn.text)),
            false => 0,
        };
        plain.max(native)
            + more
            + self
                .exchanges
                .iter()
                .map(|e| {
                    let picture = if e.picture_sent() { IMAGE_TOKENS } else { 0 };
                    estimate_tokens(e.shown()) + 16 + picture
                })
                .sum::<usize>()
    }

    /// Clips the results to half the weight of the longest one shown, for a frame that
    /// does not fit even with everything before the newest round folded; what is cut
    /// stays one `recall` away. Returns whether anything got shorter.
    fn shrink(&mut self) -> bool {
        let longest = self.exchanges.iter().map(|e| weight(e.shown())).max();
        let cap = longest.unwrap_or(0) / 2;
        if cap < MIN_CLIP_BYTES {
            return false;
        }
        for exchange in &mut self.exchanges {
            if weight(exchange.shown()) > cap {
                let reference = format!("tool:{}", exchange.index);
                exchange.cap = cap;
                exchange.shown = shown::clip(&exchange.output, cap, &reference).into();
            }
        }
        self.inline.take();
        true
    }

    /// The message it goes out as: none for a reply that was cut off before it said
    /// anything.
    fn message(&self) -> Option<Message> {
        if self.exchanges.is_empty() && self.turn.text.trim().is_empty() {
            return None;
        }
        Some(Message {
            replay: Some(Replay {
                turn: RecordedTurn {
                    calls: self
                        .exchanges
                        .iter()
                        .map(|exchange| RecordedCall {
                            index: exchange.call.index,
                            id: exchange.call.id.clone(),
                            name: exchange.call.name.clone(),
                            arguments: exchange.call.arguments.clone(),
                        })
                        .collect(),
                    ..self.turn.clone()
                },
                results: self
                    .exchanges
                    .iter()
                    .map(|e| e.shown().to_owned())
                    .collect(),
            }),
            ..Message::text(Role::Assistant, "")
        })
    }

    /// The message after it: the pictures its calls brought in, of which those no longer
    /// sent are only named. A reply that was cut off is a round without calls, and what
    /// asks for the rest follows it.
    fn after(&self) -> Option<Message> {
        if self.exchanges.is_empty() {
            let more = parts::instruction(&self.turn.text);
            return Some(Message::text(Role::User, more));
        }
        let names = |sent: bool| {
            self.exchanges
                .iter()
                .filter(|exchange| exchange.image.is_some() && exchange.picture_sent() == sent)
                .map(|exchange| {
                    // A file viewed, or the MCP tool that returned the picture.
                    let path = exchange.result()["path"]
                        .as_str()
                        .map_or_else(|| exchange.call.name.clone(), str::to_owned);
                    format!("[tool:{}] {path}", exchange.index)
                })
                .collect::<Vec<_>>()
                .join(", ")
        };
        let mut lines = Vec::new();
        let (sent, left) = (names(true), names(false));
        if !sent.is_empty() {
            lines.push(format!("The images you asked to view, in order: {sent}"));
        }
        if !left.is_empty() {
            lines.push(format!(
                "No longer sent, as only the latest images are: {left}. View one again if you need it."
            ));
        }
        (!lines.is_empty()).then(|| Message {
            attachments: self
                .exchanges
                .iter()
                .filter(|exchange| exchange.picture_sent())
                .filter_map(|exchange| exchange.image.clone())
                .collect(),
            ..Message::text(Role::User, lines.join("\n"))
        })
    }
}

/// Something the user asked.
pub(super) struct Request {
    /// Its number in the conversation: `request:N`.
    pub index: usize,
    /// What the user wrote, and the files that went with it.
    pub words: String,
    pub files: Vec<Attachment>,
    /// As it was sent while it was the current one, or as an earlier one is.
    message: Message,
    inline: usize,
    /// It is the one being worked on: it stays in full.
    current: bool,
    earlier: Words,
}

/// What a request or a reply that is over takes: its text, and its share of a line in the
/// index of those before the last few.
#[derive(Clone, Copy)]
struct Words {
    text: usize,
    line: usize,
    listed: bool,
}

impl Words {
    fn new(text: &str, line: usize) -> Self {
        let text_tokens = estimate_tokens(text) + 8;
        let line_tokens = estimate_tokens(&label::shorten(text, line)) + 8;
        Self {
            text: text_tokens,
            line: line_tokens.min(text_tokens),
            listed: false,
        }
    }

    fn folded(self) -> usize {
        if self.listed { self.line } else { self.text }
    }
}

impl Request {
    fn earlier(index: usize, words: String, files: Vec<Attachment>) -> Self {
        let text = Self::with_files(index, &words, &files);
        let earlier = Words::new(&text, section::REQUEST_CHARS);
        Self {
            index,
            words,
            files,
            inline: earlier.text,
            message: Message::text(Role::User, text),
            current: false,
            earlier,
        }
    }

    /// The one to work on, as it was prepared to be sent.
    fn current(settings: &Settings, index: usize, asked: &Message, message: &Message) -> Self {
        let body = inference::request_body(settings, std::slice::from_ref(message));
        Self {
            inline: body_tokens(&body),
            message: message.clone(),
            current: true,
            ..Self::earlier(index, asked.content.clone(), asked.attachments.clone())
        }
    }

    /// Its text and the names of its files, for a frame it is no longer the subject of.
    fn text(&self) -> String {
        Self::with_files(self.index, &self.words, &self.files)
    }

    fn with_files(index: usize, words: &str, files: &[Attachment]) -> String {
        let mut parts: Vec<String> = Vec::new();
        if !words.trim().is_empty() {
            parts.push(words.trim_end().to_owned());
        }
        if !files.is_empty() {
            let names: Vec<String> = files
                .iter()
                .enumerate()
                .map(|(i, file)| match file.is_image() {
                    true => file.name.clone(),
                    false => format!("{} (request:{index}/file:{i})", file.name),
                })
                .collect();
            parts.push(format!("[Sent files: {}]", names.join(", ")));
        }
        parts.join("\n\n")
    }
}

/// What the model answered at the end of a request.
pub(super) struct Reply {
    /// The request it answers.
    pub request: usize,
    pub text: String,
    words: Words,
}

pub(super) enum Item {
    Request(Request),
    Round(Round),
    Reply(Reply),
}

impl ItemCost for Item {
    fn inline_tokens(&self) -> usize {
        match self {
            Item::Request(request) => request.inline,
            // A round recorded without the ids of its calls cannot be sent.
            Item::Round(round) if round.exchanges.iter().any(|e| e.call.id.is_empty()) => {
                usize::MAX / 2
            }
            Item::Round(round) => *round.inline.get_or_init(|| round.measure()),
            Item::Reply(reply) => reply.words.text,
        }
    }

    fn folded_tokens(&self) -> usize {
        match self {
            Item::Request(request) if request.current => request.inline,
            Item::Request(request) => request.earlier.folded().min(request.inline),
            Item::Round(round) => *round
                .folded
                .get_or_init(|| round.lines().map(|line| estimate_tokens(&line) + 1).sum()),
            Item::Reply(reply) => reply.words.folded(),
        }
    }

    fn appended_tokens(&self) -> usize {
        match self {
            Item::Request(request) if !request.current => request.earlier.text,
            Item::Reply(reply) => reply.words.text,
            _ => self.folded_tokens(),
        }
    }
}

impl Item {
    /// What tells whether this is still the item an earlier frame showed.
    fn identity(&self) -> u64 {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        match self {
            Item::Request(request) => {
                (0, &request.words).hash(&mut hasher);
                for file in &request.files {
                    (&file.id, &file.name).hash(&mut hasher);
                }
            }
            Item::Round(round) => {
                (1, &round.turn.text).hash(&mut hasher);
                for exchange in &round.exchanges {
                    let call = &exchange.call;
                    (&call.id, &call.name, &call.arguments).hash(&mut hasher);
                }
            }
            Item::Reply(reply) => (2, &reply.text).hash(&mut hasher),
        }
        hasher.finish()
    }
}

/// How a chat's last frame was built, kept between its requests so that the next one
/// goes on from the same bytes.
pub(in crate::agent) struct Memory {
    /// The identities of the items it knew, and those it showed in full as they were
    /// sent, with their places.
    known: Vec<u64>,
    live: Vec<(usize, Item)>,
    cut: Cut,
    aside: Vec<usize>,
    section: Section,
    /// The connection, the system text and the tools the frames began with.
    head: u64,
    /// When the last one was sent.
    sent: Option<Instant>,
}

pub(super) struct Timeline {
    system: Vec<Message>,
    items: Vec<Item>,
    /// Where the current request starts.
    own: usize,
    cut: Cut,
    /// Rounds before the cut that are shown in full all the same, after the folded part.
    aside: Vec<usize>,
    section: Section,
    /// Rounds and calls so far, which number the next ones.
    rounds: usize,
    calls: usize,
    /// The files that earlier rounds still in view worked on, and whether the current
    /// request goes on with that work.
    earlier_files: HashSet<String>,
    related: bool,
    limits: FrameBudget,
    head: u64,
    sent: Option<Instant>,
    /// Nothing was planned yet, or what the service holds no longer matches.
    fresh: bool,
}

impl Timeline {
    /// The conversation before the current request, from the chat, and that request as it
    /// was prepared to be sent. `memory` is how the chat's last frame was built.
    pub(super) fn new(
        settings: &Settings,
        prepared: &[Message],
        transcript: &[Message],
        tools: &Value,
        limits: FrameBudget,
        memory: Option<Memory>,
    ) -> Result<Self, String> {
        let mut system: Vec<Message> = prepared
            .iter()
            .filter(|m| m.role == Role::System)
            .cloned()
            .collect();
        if tools.as_array().is_some_and(|tools| !tools.is_empty())
            && let Some(first) = system.first_mut()
        {
            first.content.push_str(section::GUIDANCE);
        }
        let current = prepared
            .iter()
            .rfind(|m| m.role == Role::User)
            .ok_or(t!("缺少用户目标", "Missing user goal"))?;
        let head = head(settings, &system, tools);
        let mut timeline = Self {
            system,
            items: Vec::new(),
            own: 0,
            cut: Cut::default(),
            aside: Vec::new(),
            section: Section::default(),
            rounds: 0,
            calls: 0,
            earlier_files: HashSet::new(),
            related: false,
            limits,
            head,
            sent: None,
            fresh: true,
        };
        let last = transcript
            .iter()
            .rposition(|m| m.role == Role::User)
            .unwrap_or(transcript.len());
        let share = limits.round(0);
        for message in &transcript[..last] {
            timeline.record(message, share);
        }
        timeline.own = timeline.items.len();
        let index = timeline.requests();
        let asked = transcript.get(last).unwrap_or(current);
        timeline.items.push(Item::Request(Request::current(
            settings, index, asked, current,
        )));
        timeline.resume(memory);
        for item in &mut timeline.items {
            let listed = |request: usize| request + RECENT_REQUESTS < index;
            match item {
                Item::Request(request) => request.earlier.listed = listed(request.index),
                Item::Reply(reply) => reply.words.listed = listed(reply.request),
                Item::Round(_) => {}
            }
        }
        Ok(timeline)
    }

    /// One message of the chat as the item it is.
    fn record(&mut self, message: &Message, share: janus_context::RoundBudget) {
        match (&message.role, &message.replay) {
            (Role::System, _) => {}
            (Role::User, _) => self.items.push(Item::Request(Request::earlier(
                self.requests(),
                message.content.clone(),
                message.attachments.clone(),
            ))),
            (Role::Assistant, Some(replay)) => {
                let share = share.share(replay.turn.calls.len());
                let exchanges = replay
                    .turn
                    .calls
                    .iter()
                    .zip(&replay.results)
                    .enumerate()
                    .map(|(i, (call, result))| {
                        let call = ToolCall {
                            index: call.index,
                            id: call.id.clone(),
                            name: call.name.clone(),
                            arguments: call.arguments.clone(),
                        };
                        Exchange::new(self.calls + i, call, result.clone(), share)
                    })
                    .collect();
                let turn = RecordedTurn {
                    calls: Vec::new(),
                    ..replay.turn.clone()
                };
                self.push(Round::new(self.rounds, turn, exchanges));
            }
            (Role::Assistant, None) => {
                self.items.push(Item::Reply(Reply {
                    request: self.requests().saturating_sub(1),
                    text: message.content.clone(),
                    words: Words::new(&message.content, section::REPLY_CHARS[0]),
                }));
            }
        }
    }

    /// Takes over what the last frame showed in full, as far as the chat still says the
    /// same.
    fn resume(&mut self, memory: Option<Memory>) {
        if let Some(memory) = memory {
            let same = self
                .items
                .iter()
                .zip(&memory.known)
                .take_while(|(item, known)| item.identity() == **known)
                .count();
            for (i, mut item) in memory.live {
                if let Item::Request(request) = &mut item {
                    request.current = false;
                }
                if i < same.min(self.own) {
                    self.items[i] = item;
                }
            }
            if memory.head == self.head && same >= memory.cut.at.max(1) {
                self.cut = memory.cut;
                self.aside = memory.aside;
                self.section = memory.section;
                self.sent = memory.sent;
                self.fresh = false;
            }
        }
        let Item::Request(request) = &self.items[self.own] else {
            return;
        };
        let text = &request.words;
        let earlier = if self.fresh { 0 } else { self.cut.at };
        self.earlier_files = self.items[earlier..self.own]
            .iter()
            .rev()
            .filter_map(|item| match item {
                Item::Round(round) => Some(round),
                _ => None,
            })
            .take(40)
            .flat_map(Round::files)
            .collect();
        self.related = goes_on(text) || self.earlier_files.iter().any(|file| mentions(text, file));
    }

    /// The tools offered from now on, where a round has changed them: they come before
    /// everything else, so nothing the service holds matches any more.
    pub(super) fn offers(&mut self, settings: &Settings, tools: &Value) {
        self.head = head(settings, &self.system, tools);
        self.fresh = true;
    }

    /// The model takes less than the frame was laid out for.
    pub(super) fn limit(&mut self, limits: FrameBudget) {
        self.limits = limits;
    }

    fn requests(&self) -> usize {
        self.items
            .iter()
            .filter(|item| matches!(item, Item::Request(_)))
            .count()
    }

    /// The number the next round gets, and the next call.
    pub(super) fn next(&self) -> (usize, usize) {
        (self.rounds, self.calls)
    }

    /// Adds a finished round.
    pub(super) fn push(&mut self, round: Round) {
        if !self.related && !self.earlier_files.is_empty() {
            self.related = round.files().any(|file| self.earlier_files.contains(&file));
        }
        self.rounds += 1;
        self.calls += round.exchanges.len();
        self.items.push(Item::Round(round));
    }

    /// The rounds of the current request.
    pub(super) fn own_rounds(&self) -> impl DoubleEndedIterator<Item = &Round> {
        self.items[self.own..].iter().filter_map(|item| match item {
            Item::Round(round) => Some(round),
            _ => None,
        })
    }

    /// What a frame takes beside the rounds it shows.
    fn fixed(&self) -> usize {
        self.system
            .iter()
            .map(|m| estimate_tokens(&m.content))
            .sum::<usize>()
            + self.section.tokens()
    }

    /// What the requests and replies in view take beside that, however much is folded.
    fn words(&self) -> usize {
        self.items[self.cut.at..]
            .iter()
            .filter(|item| !matches!(item, Item::Round(_)))
            .map(ItemCost::folded_tokens)
            .sum()
    }

    /// The weight each of `calls` made at once may give its result.
    pub(super) fn share(&self, calls: usize) -> usize {
        self.limits.round(self.fixed() + self.words()).share(calls)
    }

    /// Decides how much of the conversation the next frame shows in full. Estimates are
    /// `scale` times what the model counts.
    pub(super) fn plan(&mut self, scale: f64, cache: Cache) {
        let cold = self.fresh || self.sent.is_none_or(|sent| sent.elapsed() > cache.lifetime);
        // Sizes here are estimates, limits what the model counts.
        let counted = |estimate: usize| (estimate as f64 / scale) as usize;
        let estimated = |tokens: usize| (tokens as f64 * scale) as usize;
        let fixed = self.fixed();
        let newest = self.items.last().map_or(0, ItemCost::inline_tokens);
        let words = fixed + self.words();
        if cold {
            let keep = estimated(self.limits.pick(counted(words), counted(newest)));
            self.lay_out_anew(keep, if self.related { keep } else { keep / 4 });
        } else {
            let keep = estimated(self.limits.keep(counted(words), counted(newest)));
            let room = Room {
                fixed,
                budget: estimated(self.limits.total(counted(words))),
                keep,
                carry: if self.related { keep } else { keep / 8 },
                own: self.own,
                spare: self.section.spare(self.limits),
                relaid: self.section.relaid(self.limits),
            };
            let next = self.cut.plan(&self.items, room, cache.price);
            self.move_to(next);
        }
        self.drop_pictures();
    }

    /// Builds a frame of which the service holds nothing: the rounds most likely to be
    /// needed again in full, `keep` tokens of them and of those of earlier requests
    /// `carry`, and the last exchanges as they were. Everything else is folded.
    fn lay_out_anew(&mut self, keep: usize, carry: usize) {
        let last = self.items.len().saturating_sub(1);
        let mut places = Vec::new();
        let mut rounds = Vec::new();
        for (i, item) in self.items[..last].iter().enumerate() {
            if let Item::Round(round) = item {
                places.push(i);
                rounds.push(round);
            }
        }
        // What came after each item.
        let mut ages = vec![0usize; self.items.len()];
        for i in (0..last).rev() {
            ages[i] = ages[i + 1].saturating_add(self.items[i + 1].inline_tokens());
        }
        let candidates: Vec<Candidate> = places
            .iter()
            .zip(worth::handicaps(&rounds))
            .map(|(&i, handicap)| Candidate {
                tokens: self.items[i].inline_tokens(),
                age: ages[i],
                handicap,
                earlier: i < self.own,
            })
            .collect();
        let picked: Vec<usize> = pick(&candidates, keep, carry)
            .into_iter()
            .map(|n| places[n])
            .collect();
        // What follows the last item that is folded stays where it was.
        let texts = Section::texts_from(&self.items, self.own, self.limits);
        let stays = |i: usize| match &self.items[i] {
            Item::Request(request) => request.index >= texts,
            Item::Reply(reply) => reply.request >= texts,
            Item::Round(_) => picked.binary_search(&i).is_ok(),
        };
        let at = (0..last).rev().find(|&i| !stays(i)).map_or(0, |i| i + 1);
        self.section = Section::lay_out(&self.items, at, self.own, self.limits, texts);
        self.aside = picked.into_iter().take_while(|&i| i < at).collect();
        let aside = self.aside.iter().map(|&i| self.items[i].inline_tokens());
        self.cut = Cut::with_aside(at, aside.sum());
        self.fresh = false;
    }

    /// Goes on from a frame the service holds.
    fn move_to(&mut self, next: Cut) {
        let (from, at) = (self.cut.at, next.at);
        if next.aside == 0 {
            self.aside.clear();
        }
        self.cut = next;
        if at == from {
            return;
        }
        let added: usize = self.items[from..at]
            .iter()
            .map(ItemCost::appended_tokens)
            .sum();
        if added > self.section.spare(self.limits) {
            let texts = self.requests().saturating_sub(1 + RECENT_REQUESTS);
            self.section = Section::lay_out(&self.items, at, self.own, self.limits, texts);
        } else {
            self.section
                .extend(&self.items, from, at, self.own, self.limits);
        }
    }

    /// The items a frame shows in full, by place.
    fn in_full(&self) -> impl DoubleEndedIterator<Item = usize> + use<> {
        let aside = self.aside.clone();
        aside.into_iter().chain(self.cut.at..self.items.len())
    }

    /// Only the latest pictures are sent again with each round, those of the newest first
    /// of all.
    fn drop_pictures(&mut self) {
        let sent = |item: &Item| match item {
            Item::Round(round) => round.exchanges.iter().filter(|e| e.picture_sent()).count(),
            _ => 0,
        };
        let all: usize = self.in_full().map(|i| sent(&self.items[i])).sum();
        if all <= MAX_IMAGES {
            return;
        }
        let newest = self.items.last().map_or(0, sent);
        let mut out = all - newest.clamp(KEPT_IMAGES, MAX_IMAGES);
        for i in self.in_full() {
            let Item::Round(round) = &mut self.items[i] else {
                continue;
            };
            for exchange in round
                .exchanges
                .iter_mut()
                .filter(|e| e.picture_sent())
                .take(out)
            {
                exchange
                    .image
                    .iter_mut()
                    .for_each(|image| image.data = None);
                round.inline.take();
                out -= 1;
            }
        }
    }

    /// Makes the frame shorter, one step at a time, after a failed size check or a
    /// refusal. False once there is nothing left to shorten.
    pub(super) fn tighten(&mut self) -> bool {
        if let Some(next) = self.cut.further(self.items.len()) {
            self.move_to(next);
            return true;
        }
        if self
            .section
            .shrink(&self.items, self.cut.at, self.own, self.limits)
        {
            return true;
        }
        match self.items.last_mut() {
            Some(Item::Round(round)) => round.shrink(),
            _ => false,
        }
    }

    /// The messages of the next model call, and the positions after which a service that
    /// caches up to a mark should store them: the end of the folded part, and the end of
    /// what the last call already sent.
    pub(super) fn messages(&self) -> (Vec<Message>, Vec<usize>) {
        let mut messages = self.system.clone();
        let mut marks = Vec::new();
        messages.extend_from_slice(self.section.messages());
        if messages.len() > self.system.len() {
            marks.push(messages.len() - 1);
        }
        messages.extend(self.section.ledger().cloned());
        if !self.aside.is_empty() {
            messages.push(Message::text(Role::User, section::ASIDE));
        }
        for i in self.in_full() {
            let newest = i + 1 == self.items.len();
            let item = &self.items[i];
            if newest && matches!(item, Item::Round(_)) && messages.len() > self.system.len() {
                marks.push(messages.len() - 1);
            }
            match item {
                Item::Request(request) => messages.push(request.message.clone()),
                Item::Round(round) => {
                    messages.extend(round.message());
                    messages.extend(round.after());
                }
                Item::Reply(reply) => {
                    messages.push(Message::text(Role::Assistant, reply.text.clone()));
                }
            }
        }
        marks.dedup();
        (messages, marks)
    }

    /// Notes that a frame goes out now, which starts the time the service keeps it.
    pub(super) fn sending(&mut self) {
        self.sent = Some(Instant::now());
    }

    /// How this conversation was last framed, for the chat's next request.
    pub(super) fn remember(self) -> Memory {
        Memory {
            known: self.items.iter().map(Item::identity).collect(),
            live: (self.items.into_iter().enumerate())
                .filter(|(i, _)| *i >= self.cut.at || self.aside.contains(i))
                .collect(),
            cut: self.cut,
            aside: self.aside,
            section: self.section,
            head: self.head,
            sent: self.sent,
        }
    }

    /// What the frame holds, in tokens as the model counts them: estimates are `scale`
    /// times that. The tools are how many there are, and what they take.
    pub(super) fn report(&self, round: usize, tools: (usize, usize), scale: f64) -> Frame {
        let mut parts = [
            Content::Tools,
            Content::Instructions,
            Content::Earlier,
            Content::Lines,
            Content::Picked,
            Content::Request,
            Content::Steps,
        ]
        .map(|content| (content, 0, 0));
        let mut add = |content: Content, count: usize, tokens: usize| {
            parts[content as usize].1 += count;
            parts[content as usize].2 += tokens;
        };
        add(Content::Tools, tools.0, tools.1);
        for message in &self.system {
            add(Content::Instructions, 1, estimate_tokens(&message.content));
        }
        let [said, lines, request] = self.section.shares();
        add(Content::Earlier, 0, said);
        add(Content::Lines, 0, lines);
        add(Content::Request, 0, request);
        for (i, item) in self.items.iter().enumerate() {
            let folded = i < self.cut.at;
            let tokens = item.inline_tokens();
            match item {
                Item::Request(_) if i == self.own => {
                    add(Content::Request, 1, if folded { 0 } else { tokens });
                }
                Item::Request(_) => add(Content::Earlier, 1, if folded { 0 } else { tokens }),
                Item::Reply(_) => add(Content::Earlier, 0, if folded { 0 } else { tokens }),
                Item::Round(round) => {
                    let calls = round.exchanges.len();
                    if !folded {
                        add(Content::Steps, calls, tokens);
                    } else if self.aside.contains(&i) {
                        add(Content::Picked, calls, tokens);
                    } else {
                        add(Content::Lines, calls, 0);
                    }
                }
            }
        }
        let counted = |tokens: usize| (tokens as f64 / scale) as u64;
        let parts = parts.map(|(content, count, tokens)| Part {
            content,
            tokens: counted(tokens),
            count,
        });
        Frame::new(round, parts)
    }

    /// For the trace: items, how many of them are folded, and the estimated size.
    pub(super) fn shape(&self) -> (usize, usize) {
        (self.items.len(), self.cut.at)
    }
}

/// What every frame begins with, to tell whether a service can go on from an earlier one.
fn head(settings: &Settings, system: &[Message], tools: &Value) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    inference::origin(settings).hash(&mut hasher);
    system.iter().for_each(|m| m.content.hash(&mut hasher));
    tools.to_string().hash(&mut hasher);
    hasher.finish()
}

/// Whether a request goes on with the one before it.
fn goes_on(request: &str) -> bool {
    request.trim().len() <= SHORT_REQUEST_BYTES
}

/// Whether `text` names `file`, as a word of its own.
fn mentions(text: &str, file: &str) -> bool {
    text.match_indices(file).any(|(at, _)| {
        let word = |c: char| c.is_alphanumeric() || c == '_';
        !text[..at]
            .chars()
            .next_back()
            .is_some_and(|c| word(c) || c == '-' || c == '.')
            && !text[at + file.len()..].chars().next().is_some_and(word)
    })
}

#[cfg(test)]
mod tests;
