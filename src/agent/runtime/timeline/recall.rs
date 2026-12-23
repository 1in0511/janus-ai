//! `recall`: reads back and searches everything a frame no longer shows in full.
use super::{Exchange, Item, Round, Timeline, label, shown::head_as_written};
use crate::{domain::attachment::Attachment, inference};
use janus_context::{byte_floor, head, tail, weight};
use regex::{Regex, RegexBuilder};
use serde_json::{Value, json};

/// The weight of one matching line in a search result.
const LINE_BYTES: usize = 600;
/// Lines shown around a match when there are only a few.
const AROUND: usize = 2;
const FEW_MATCHES: usize = 5;
/// The most words of a query that are looked for one by one.
const MAX_WORDS: usize = 12;

pub(in crate::agent::runtime) fn definition() -> Value {
    json!({
        "name": "recall",
        "description": "Read back earlier parts of this conversation that are no longer shown in full. With ref, return the full text behind a reference: tool:12 (a tool result), tool:12/call (the arguments of that call), tool:3-40 (one line for each of these calls), note:3 (what you wrote beside your calls), request:1 (an earlier request with its reply and calls) or request:1/file:0 (a file sent with it). With query, search every earlier request, reply, note, call and result for lines with this text, ignoring case, the newest first; without such a line, for lines with all of the words, then with some of them. A regular expression such as fn (load|save) works too. With both, search only that reference. Prefer query when you need specific facts: it is one call instead of rereading. offset goes on from next_offset, and with a ref from the @offset of a match.",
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

/// A text of the conversation that can be read and searched, under its reference.
struct Source {
    reference: String,
    /// What it is, for one that is not a note or a request.
    call: Option<String>,
    text: String,
}

/// How the lines of a search were found.
enum Matcher {
    Pattern(Regex),
    /// Lines with at least this many of the words.
    Words(Vec<Regex>, usize),
}

impl Matcher {
    /// Where in `line` the first match is, or none.
    fn find(&self, line: &str) -> Option<usize> {
        match self {
            Self::Pattern(pattern) => pattern.find(line).map(|found| found.start()),
            Self::Words(words, least) => {
                let found: Vec<usize> = words
                    .iter()
                    .filter_map(|word| word.find(line).map(|found| found.start()))
                    .collect();
                (found.len() >= *least)
                    .then(|| found.into_iter().min())
                    .flatten()
            }
        }
    }
}

impl Timeline {
    /// Resolves a `recall` call against the conversation and the calls already run in the
    /// current round. A page is at most `room` weighted bytes, the room this call has in
    /// its round, so recalling can never overflow the frame.
    pub(in crate::agent::runtime) fn recall(
        &self,
        arguments: &str,
        pending: &[Exchange],
        room: usize,
    ) -> String {
        let args: Value = serde_json::from_str(arguments).unwrap_or(Value::Null);
        let reference = args["ref"].as_str().unwrap_or("").trim();
        let offset = crate::workspace::tools::number(&args, "offset").unwrap_or(0) as usize;
        if let Some(query) = args["query"].as_str().filter(|q| !q.trim().is_empty()) {
            let within = match reference {
                "" => None,
                _ => match self.source(reference, pending) {
                    Some(source) => Some(source),
                    None => return self.unknown(reference),
                },
            };
            return self.search(query.trim(), within, offset, pending, room);
        }
        let Some(source) = self.source(reference, pending) else {
            return self.unknown(reference);
        };
        let mut result = json!({
            "ref": reference,
            "offset": offset,
            "total_bytes": source.text.len(),
            "content": "",
            "next_offset": Value::Null,
        });
        if let Some(call) = &source.call {
            result["call"] = json!(call);
        }
        if let Some(changed) = self.changed_since(reference, pending) {
            result["note"] = json!(changed);
        }
        let before = self.read_before(reference, offset, pending);
        if before > 0 {
            result["hint"] = json!(format!(
                "You have read {reference} {before} times before. To find specific facts, recall \
                 with a query instead: it searches every earlier result in one call. Note what \
                 you need beside your tool calls, since that text stays visible."
            ));
        }
        // A page always holds something, or reading on would never get anywhere.
        let room = room.saturating_sub(weight(&result.to_string())).max(64);
        let start = byte_floor(&source.text, offset.min(source.text.len()));
        let content = head_as_written(&source.text[start..], room);
        let end = start + content.len();
        result["offset"] = json!(start);
        result["content"] = json!(content);
        result["next_offset"] = json!((end < source.text.len()).then_some(end));
        result.to_string()
    }

    fn unknown(&self, reference: &str) -> String {
        let mut known = Vec::new();
        for (name, count) in [
            ("tool", self.calls),
            ("note", self.rounds),
            ("request", self.requests()),
        ] {
            if count > 0 {
                known.push(format!("{name}:0 to {name}:{}", count - 1));
            }
        }
        json!({"error": format!(
            "unknown reference: {}. This conversation has {}; recall with a query searches all of it.",
            label::shorten(reference, 80),
            known.join(", ")
        )})
        .to_string()
    }

    fn round_items(&self) -> impl DoubleEndedIterator<Item = &Round> {
        self.items.iter().filter_map(|item| match item {
            Item::Round(round) => Some(round),
            _ => None,
        })
    }

    fn exchange<'a>(&'a self, index: usize, pending: &'a [Exchange]) -> Option<&'a Exchange> {
        self.round_items()
            .flat_map(|round| &round.exchanges)
            .chain(pending)
            .find(|exchange| exchange.index == index)
    }

    /// The calls of one request, in order.
    fn calls_of(&self, request: usize) -> Vec<&Exchange> {
        let mut current = None;
        let mut calls = Vec::new();
        for item in &self.items {
            match item {
                Item::Request(asked) => current = Some(asked.index),
                Item::Round(round) if current == Some(request) => calls.extend(&round.exchanges),
                _ => {}
            }
        }
        calls
    }

    /// The text behind a reference.
    fn source(&self, reference: &str, pending: &[Exchange]) -> Option<Source> {
        let whole = |call: Option<String>, text: String| {
            Some(Source {
                reference: reference.to_owned(),
                call,
                text,
            })
        };
        let result =
            |exchange: &Exchange| whole(Some(called(exchange)), readable(&exchange.output));
        let (kind, rest) = reference.split_once(':')?;
        match kind {
            "note" => {
                let index: usize = rest.parse().ok()?;
                let round = self.round_items().find(|round| round.index == index)?;
                whole(None, said(round))
            }
            "tool" => {
                if let Some((first, last)) = rest.split_once('-') {
                    let last = last.trim_start_matches("tool:").trim_start_matches('-');
                    let (first, last): (usize, usize) =
                        (first.trim().parse().ok()?, last.trim().parse().ok()?);
                    let lines: Vec<String> = self
                        .round_items()
                        .flat_map(|round| &round.exchanges)
                        .chain(pending)
                        .filter(|exchange| (first..=last).contains(&exchange.index))
                        .filter_map(|exchange| exchange.label().map(str::to_owned))
                        .collect();
                    return (!lines.is_empty())
                        .then(|| lines.join("\n"))
                        .and_then(|t| whole(None, t));
                }
                let (index, arguments) = match rest.split_once('/') {
                    Some((index, "call" | "arguments")) => (index, true),
                    Some(_) => return None,
                    None => (rest, false),
                };
                let exchange = self.exchange(index.trim().parse().ok()?, pending)?;
                if arguments {
                    whole(Some(called(exchange)), readable(&exchange.call.arguments))
                } else {
                    result(exchange)
                }
            }
            "request" => {
                let (index, part) = match rest.split_once('/') {
                    Some((index, part)) => (index, Some(part)),
                    None => (rest, None),
                };
                let index: usize = index.trim().parse().ok()?;
                let at = self.items.iter().position(
                    |item| matches!(item, Item::Request(request) if request.index == index),
                )?;
                let Item::Request(request) = &self.items[at] else {
                    return None;
                };
                let Some(part) = part else {
                    return whole(None, self.exchange_of_words(at));
                };
                let (kind, number) = part.split_once(':')?;
                let number: usize = number.trim().parse().ok()?;
                let calls = self.calls_of(index);
                match kind {
                    // As earlier versions counted: the calls of the request, then its files.
                    "tool" if number < calls.len() => result(calls[number]),
                    "tool" => whole(None, text_of(request.files.get(number - calls.len())?)?),
                    "file" => whole(None, text_of(request.files.get(number)?)?),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// The request at `at`, the reply it got and the lines of the calls behind it.
    fn exchange_of_words(&self, at: usize) -> String {
        let mut text = String::new();
        let mut calls = Vec::new();
        for item in &self.items[at..] {
            match item {
                Item::Request(request) if text.is_empty() => {
                    text = format!("The user asked:\n{}", request.text());
                }
                Item::Request(_) => break,
                Item::Round(round) => calls.extend(round.lines()),
                Item::Reply(reply) => {
                    text.push_str(&format!("\n\nThe reply:\n{}", reply.text));
                }
            }
        }
        if !calls.is_empty() {
            text.push_str(&format!("\n\nIts tool calls:\n{}", calls.join("\n")));
        }
        text
    }

    /// Says so when a file read back here was changed after it was read.
    fn changed_since(&self, reference: &str, pending: &[Exchange]) -> Option<String> {
        let index: usize = reference.strip_prefix("tool:")?.parse().ok()?;
        let read = self.exchange(index, pending)?;
        if read.call.name != "read_file" {
            return None;
        }
        let arguments = read.arguments();
        let path = arguments["path"].as_str()?;
        let changes: Vec<String> = self
            .round_items()
            .flat_map(|round| &round.exchanges)
            .chain(pending)
            .filter(|later| later.index > index)
            .filter(|later| {
                label::changed(&later.call.name, &later.arguments(), &later.result())
                    .iter()
                    .any(|changed| changed == path)
            })
            .map(|later| format!("tool:{}", later.index))
            .collect();
        (!changes.is_empty()).then(|| {
            format!(
                "{path} was changed after this was read, by {}. Read it again for what it says now.",
                changes.join(", ")
            )
        })
    }

    /// Rereading the same part of a result again and again is how a long task runs out
    /// of rounds (a measured run recalled each part up to a dozen times); a search gets
    /// the facts in one call. Reading on, page by page, is not rereading.
    fn read_before(&self, reference: &str, offset: usize, pending: &[Exchange]) -> usize {
        self.own_rounds()
            .flat_map(|round| &round.exchanges)
            .chain(pending)
            .filter(|exchange| exchange.call.name == "recall")
            .filter(|exchange| {
                let args = exchange.arguments();
                args["ref"].as_str().map(str::trim) == Some(reference)
                    && args.get("query").is_none_or(Value::is_null)
                    && crate::workspace::tools::number(&args, "offset").unwrap_or(0) as usize
                        == offset
            })
            .count()
    }

    /// Everything that can be searched, the newest first. Recall pages are left out: they
    /// repeat what is searched already.
    fn sources(&self, pending: &[Exchange], mut each: impl FnMut(Source)) {
        let exchange = |exchange: &Exchange, each: &mut dyn FnMut(Source)| {
            if exchange.call.name == "recall" {
                return;
            }
            let call = called(exchange);
            each(Source {
                reference: format!("tool:{}", exchange.index),
                call: Some(call.clone()),
                text: readable(&exchange.output),
            });
            each(Source {
                reference: format!("tool:{}/call", exchange.index),
                call: Some(call),
                text: readable(&exchange.call.arguments),
            });
        };
        for done in pending.iter().rev() {
            exchange(done, &mut each);
        }
        for item in self.items.iter().rev() {
            match item {
                Item::Round(round) => {
                    for done in round.exchanges.iter().rev() {
                        exchange(done, &mut each);
                    }
                    each(Source {
                        reference: format!("note:{}", round.index),
                        call: None,
                        text: said(round),
                    });
                }
                Item::Reply(reply) => each(Source {
                    reference: format!("request:{}", reply.request),
                    call: Some("the reply".into()),
                    text: reply.text.clone(),
                }),
                Item::Request(request) => {
                    each(Source {
                        reference: format!("request:{}", request.index),
                        call: Some("the request".into()),
                        text: request.words.clone(),
                    });
                    for (i, file) in request.files.iter().enumerate() {
                        if let Some(text) = text_of(file) {
                            each(Source {
                                reference: format!("request:{}/file:{i}", request.index),
                                call: Some(file.name.clone()),
                                text,
                            });
                        }
                    }
                }
            }
        }
    }

    /// The lines that hold `query`, from match `offset` on, grouped by where they are.
    fn search(
        &self,
        query: &str,
        within: Option<Source>,
        offset: usize,
        pending: &[Exchange],
        room: usize,
    ) -> String {
        let mut sources = Vec::new();
        match within {
            Some(source) => sources.push(source),
            None => self.sources(pending, |source| {
                if !source.text.trim().is_empty() {
                    sources.push(source);
                }
            }),
        }
        let (how, matcher, total) = matcher(query, &sources);
        let mut result = json!({"query": query, "total_matches": total});
        if total == 0 {
            result["matches"] = json!([]);
            result["next_offset"] = Value::Null;
            result["note"] = json!(
                "Nothing earlier in this conversation has any of these words. It may never have \
                 been read here: look in the workspace instead."
            );
            return result.to_string();
        }
        if let Some(how) = how {
            result["note"] = json!(how);
        }
        let mut groups: Vec<Value> = Vec::new();
        let mut used = weight(&result.to_string()) + 40;
        let mut number = 0;
        let mut next = None;
        let context = if total <= FEW_MATCHES { AROUND } else { 0 };
        'sources: for source in &sources {
            let mut group: Vec<String> = Vec::new();
            let head = json!({"ref": source.reference, "call": source.call, "lines": []});
            let mut opened = false;
            // Lines before this one were already shown with an earlier match.
            let mut shown_until = 0;
            let lines: Vec<(usize, &str)> = lines(&source.text).collect();
            for (k, &(at, line)) in lines.iter().enumerate() {
                let Some(found) = matcher.find(line) else {
                    continue;
                };
                number += 1;
                if number <= offset {
                    continue;
                }
                let mut entry = Vec::new();
                for &(near, text) in &lines[k.saturating_sub(context).max(shown_until)..k] {
                    entry.push(format!("@{near}   {}", nearby(text)));
                }
                entry.push(format!(
                    "@{at} > {}",
                    around(line, found, &source.reference, at)
                ));
                let mut end = k + 1;
                while end < lines.len()
                    && end <= k + context
                    && matcher.find(lines[end].1).is_none()
                {
                    let (near, text) = lines[end];
                    entry.push(format!("@{near}   {}", nearby(text)));
                    end += 1;
                }
                let size: usize = entry
                    .iter()
                    .map(|e| weight(&Value::from(e.as_str()).to_string()) + 1)
                    .sum();
                let opening = if opened {
                    0
                } else {
                    weight(&head.to_string()) + 1
                };
                if used + size + opening > room && (!groups.is_empty() || !group.is_empty()) {
                    next = Some(number - 1);
                    if opened {
                        groups.push(with_lines(head, group));
                    }
                    break 'sources;
                }
                shown_until = end;
                used += size + opening;
                opened = true;
                group.extend(entry);
            }
            if opened {
                groups.push(with_lines(head, group));
            }
        }
        result["matches"] = json!(groups);
        result["next_offset"] = json!(next);
        result.to_string()
    }
}

fn with_lines(mut head: Value, lines: Vec<String>) -> Value {
    head["lines"] = json!(lines);
    if head["call"].is_null()
        && let Some(fields) = head.as_object_mut()
    {
        fields.remove("call");
    }
    head
}

/// The widest way to look for `query` that finds something, said in words when it is not
/// the plain one, and how many lines it finds.
fn matcher(query: &str, sources: &[Source]) -> (Option<String>, Matcher, usize) {
    let folded = |pattern: &str| {
        RegexBuilder::new(pattern)
            .case_insensitive(true)
            .size_limit(1 << 20)
            .build()
            .ok()
    };
    let count = |matcher: &Matcher| -> usize {
        sources
            .iter()
            .map(|source| {
                lines(&source.text)
                    .filter(|(_, line)| matcher.find(line).is_some())
                    .count()
            })
            .sum()
    };
    let nothing = || Matcher::Words(Vec::new(), 1);
    let Some(phrase) = folded(&regex::escape(query)) else {
        return (None, nothing(), 0);
    };
    let phrase = Matcher::Pattern(phrase);
    let found = count(&phrase);
    if found > 0 {
        return (None, phrase, found);
    }
    if query.contains(|c| "|*+?()[]{}\\^$.".contains(c))
        && let Some(pattern) = folded(query)
    {
        let pattern = Matcher::Pattern(pattern);
        let found = count(&pattern);
        if found > 0 {
            let how = "No line has this text as it is; these match it as a regular expression.";
            return (Some(how.into()), pattern, found);
        }
    }
    let mut words: Vec<&str> = query
        .split(|c: char| !(c.is_alphanumeric() || "_./-:".contains(c)))
        .map(|word| word.trim_matches(|c: char| !c.is_alphanumeric() && c != '_'))
        .filter(|word| word.chars().count() > 1)
        .take(MAX_WORDS)
        .collect();
    words.sort_unstable();
    words.dedup();
    let patterns: Vec<Regex> = words
        .iter()
        .filter_map(|word| folded(&regex::escape(word)))
        .collect();
    for least in (1..=patterns.len()).rev() {
        let some = Matcher::Words(patterns.clone(), least);
        let found = count(&some);
        if found > 0 {
            let how = if least == patterns.len() && least > 1 {
                "No line has this text as it is; these have all of its words.".to_owned()
            } else {
                format!(
                    "No line has all of these words; these have {least} of {}.",
                    patterns.len()
                )
            };
            return ((patterns.len() > 1).then_some(how), some, found);
        }
    }
    (None, nothing(), 0)
}

/// The lines of a text with the offset each starts at.
fn lines(text: &str) -> impl Iterator<Item = (usize, &str)> {
    let mut at = 0;
    text.split('\n').map(move |line| {
        let start = at;
        at += line.len() + 1;
        (start, line.strip_suffix('\r').unwrap_or(line))
    })
}

/// What a call was, on one line.
fn called(exchange: &Exchange) -> String {
    match exchange.label() {
        Some(line) => {
            let line = line.lines().next().unwrap_or_default();
            line.split_once("] ")
                .map_or(line, |(_, rest)| rest)
                .to_owned()
        }
        None => format!(
            "{} {}",
            exchange.call.name,
            label::shorten(&exchange.call.arguments, 120)
        ),
    }
}

/// What the model said in a round, and what it thought where that is known.
fn said(round: &Round) -> String {
    let text = round.turn.said().trim();
    match round
        .turn
        .reasoning
        .as_deref()
        .map(str::trim)
        .filter(|r| !r.is_empty() && *r != text)
    {
        Some(thought) if text.is_empty() => thought.to_owned(),
        Some(thought) => format!("{text}\n\n[thinking]\n{thought}"),
        None => text.to_owned(),
    }
}

/// The text of a file sent with an earlier request. The chat keeps its files on disk and
/// reads them only to send them, so text and PDFs are read here; one gone since says so,
/// as it would if it were sent again.
fn text_of(file: &Attachment) -> Option<String> {
    if file.data.is_some() || !(file.is_text() || file.is_pdf()) {
        return inference::attachment_text(file);
    }
    let mut read = file.clone();
    match crate::storage::attachments::hydrate(&mut read) {
        Ok(()) => inference::attachment_text(&read),
        Err(error) => Some(format!("(This attachment is no longer available: {error})")),
    }
}

/// A line beside a match, cut short: only the match itself is what was asked for.
fn nearby(line: &str) -> String {
    let kept = head(line, LINE_BYTES / 4);
    let more = if kept.len() < line.len() { "…" } else { "" };
    format!("{kept}{more}")
}

/// A long matching line cut around its match at byte `found`, so that the match itself
/// shows; clipping it at both ends would often cut out the very text searched for.
fn around(line: &str, found: usize, reference: &str, offset: usize) -> String {
    if line.len() <= LINE_BYTES && weight(line) <= LINE_BYTES {
        return line.to_owned();
    }
    let before = tail(&line[..found], LINE_BYTES / 4);
    let rest = head(&line[found..], LINE_BYTES.saturating_sub(weight(before)));
    let (start, end) = (found - before.len(), found + rest.len());
    let mut shown = String::new();
    if start > 0 {
        shown.push_str(&format!("[... {start} bytes before ...] "));
    }
    shown.push_str(before);
    shown.push_str(rest);
    if end < line.len() {
        let after = line.len() - end;
        shown.push_str(&format!(
            " [... {after} bytes after; recall {{\"ref\":\"{reference}\",\"offset\":{}}} reads on ...]",
            offset + end
        ));
    }
    shown
}

/// A tool result as `recall` pages through it: a JSON object's fields one by one, each
/// text as it is, so a line copied from it, as `edit_file` takes one, needs no
/// unescaping, and the entries of a list each on a line of its own.
pub(super) fn readable(output: &str) -> String {
    let Ok(Value::Object(fields)) = serde_json::from_str::<Value>(output) else {
        return output.to_owned();
    };
    fields
        .iter()
        .map(|(key, value)| match value {
            Value::String(text) if text.contains('\n') => format!("{key}:\n{text}"),
            Value::String(text) => format!("{key}: {text}"),
            Value::Array(items) if items.len() > 1 || items.iter().any(Value::is_object) => {
                let lines: Vec<String> = items.iter().map(entry).collect();
                format!("{key}:\n{}", lines.join("\n"))
            }
            other => format!("{key}: {other}"),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// One entry of a list: a search match as `path:line: text`, with the lines around it.
fn entry(value: &Value) -> String {
    let Value::Object(fields) = value else {
        return value
            .as_str()
            .map_or_else(|| value.to_string(), str::to_owned);
    };
    let (Some(path), Some(line), Some(text)) = (
        fields.get("path").and_then(Value::as_str),
        fields.get("line").and_then(Value::as_u64),
        fields.get("text").and_then(Value::as_str),
    ) else {
        // The texts of an edit are read as they are, too.
        return if fields
            .values()
            .any(|v| v.as_str().is_some_and(|text| text.contains('\n')))
        {
            readable(&value.to_string())
        } else {
            value.to_string()
        };
    };
    let near = |key: &str, first: u64| {
        fields
            .get(key)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .enumerate()
            .map(|(i, text)| format!("{path}-{}- {text}", first + i as u64))
            .collect::<Vec<_>>()
    };
    let before = fields
        .get("before")
        .and_then(Value::as_array)
        .map_or(0, Vec::len) as u64;
    let mut lines = near("before", line.saturating_sub(before));
    lines.push(format!("{path}:{line}: {text}"));
    let end = fields.get("end_line").and_then(Value::as_u64);
    lines.extend(near("after", end.unwrap_or(line) + 1));
    lines.join("\n")
}
