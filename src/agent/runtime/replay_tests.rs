//! Replays recorded runs of coding agents through the frames the loop builds, and measures
//! two things: what the prompt cache of a service charges for them, and how often a call
//! finds everything it quotes from earlier rounds still in view.
//!
//! The recordings are not part of the repository. `script/context-bench/README.md` says
//! where they come from; `JANUS_TRAJECTORIES` names the file made from them.
use super::*;
use crate::{
    agent::context::{Cache, body_tokens},
    domain::transcript::{RecordedCall, Replay},
};
use janus_context::CachePrice;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::time::Duration;

#[derive(Clone, serde::Deserialize)]
struct Run {
    id: String,
    source: String,
    request: String,
    rounds: Vec<Recorded>,
}

#[derive(Clone, serde::Deserialize)]
struct Recorded {
    text: String,
    reasoning: String,
    calls: Vec<Called>,
    /// What the calls quote from earlier rounds, as (kind, text).
    evidence: Vec<(String, String)>,
}

#[derive(Clone, serde::Deserialize)]
struct Called {
    name: String,
    arguments: String,
    output: String,
}

/// One request of a chat, with the rounds it took and the reply it got.
struct Asked {
    text: String,
    rounds: Vec<Recorded>,
    reply: String,
}

/// A cache price: what a cached and what a newly written token cost next to a plain
/// one, and whether the service caches only up to the marks a request carries.
struct Rate {
    name: &'static str,
    read: f64,
    write: f64,
    marked: bool,
}

const RATES: [Rate; 5] = [
    Rate {
        name: "marks .05/1.25",
        read: 0.05,
        write: 1.25,
        marked: true,
    },
    Rate {
        name: "marks .10/1.25",
        read: 0.10,
        write: 1.25,
        marked: true,
    },
    Rate {
        name: "auto .05/1.25",
        read: 0.05,
        write: 1.25,
        marked: false,
    },
    Rate {
        name: "auto .10/1.00",
        read: 0.10,
        write: 1.00,
        marked: false,
    },
    Rate {
        name: "auto .02/1.00",
        read: 0.02,
        write: 1.00,
        marked: false,
    },
];

#[derive(Default, Clone)]
struct Totals {
    cost: [f64; RATES.len()],
    calls: usize,
    sent: usize,
    peak: usize,
    /// Rounds that quote something, those with all of it in view, and the same for the
    /// lines an edit replaces.
    acted: usize,
    whole: usize,
    edits: usize,
    edits_whole: usize,
    /// Calls whose request did not go on where the last one ended.
    breaks: usize,
}

impl Totals {
    fn add(&mut self, other: &Totals) {
        for (mine, theirs) in self.cost.iter_mut().zip(other.cost) {
            *mine += theirs;
        }
        self.calls += other.calls;
        self.sent += other.sent;
        self.peak = self.peak.max(other.peak);
        self.acted += other.acted;
        self.whole += other.whole;
        self.edits += other.edits;
        self.edits_whole += other.edits_whole;
        self.breaks += other.breaks;
    }

    fn line(&self) -> String {
        let share = |part: usize, of: usize| part as f64 * 100. / of.max(1) as f64;
        format!(
            "calls {:6}  avg {:5.1}K  peak {:5.1}K  breaks {:5}  whole {:5.2}%  edits {:5.2}%",
            self.calls,
            self.sent as f64 / self.calls.max(1) as f64 / 1000.,
            self.peak as f64 / 1000.,
            self.breaks,
            share(self.whole, self.acted),
            share(self.edits_whole, self.edits),
        )
    }
}

/// The cache of a service and the reader of the frames, for one chat.
#[derive(Default)]
struct Meter {
    totals: Totals,
    /// The last request's messages, as (hash, tokens, text).
    last: Vec<(u64, usize, String)>,
    /// Hashes of the prefixes a marked request wrote.
    written: HashSet<u64>,
    texts: HashMap<u64, String>,
}

fn hash_of(value: &impl Hash) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

/// Every string of a message as the model reads it: JSON results and arguments unescaped.
fn plain(message: &Value) -> String {
    fn collect(value: &Value, out: &mut String) {
        match value {
            Value::String(text) => {
                match serde_json::from_str::<Value>(text) {
                    Ok(inner @ (Value::Object(_) | Value::Array(_))) => collect(&inner, out),
                    _ => out.push_str(text),
                }
                out.push('\n');
            }
            Value::Array(items) => items.iter().for_each(|item| collect(item, out)),
            Value::Object(fields) => fields.values().for_each(|field| collect(field, out)),
            _ => {}
        }
    }
    let mut out = String::new();
    collect(message, &mut out);
    out
}

impl Meter {
    /// The service no longer holds anything.
    fn forget(&mut self) {
        self.last.clear();
        self.written.clear();
    }

    /// One model call with `messages` after `tools` tokens of tool descriptions. `marks`
    /// are the messages after which the cache is written, the last one always.
    fn call(
        &mut self,
        tools: usize,
        messages: &[Value],
        marks: &[usize],
        wanted: &[(String, String)],
    ) {
        let now: Vec<(u64, usize, String)> = messages
            .iter()
            .map(|message| {
                let text = message.to_string();
                (hash_of(&text), estimate_tokens(&text), text)
            })
            .collect();
        let total: usize = tools + now.iter().map(|m| m.1).sum::<usize>();
        let same = now
            .iter()
            .zip(&self.last)
            .take_while(|(a, b)| a.0 == b.0)
            .count();
        let mut automatic = 0;
        if !self.last.is_empty() {
            automatic = tools + now[..same].iter().map(|m| m.1).sum::<usize>();
            if let (Some(a), Some(b)) = (now.get(same), self.last.get(same)) {
                let common =
                    a.2.bytes()
                        .zip(b.2.bytes())
                        .take_while(|(a, b)| a == b)
                        .count();
                automatic += common / 4;
            }
            self.totals.breaks += usize::from(same < self.last.len());
        }
        let mut prefix = 0u64;
        let mut tokens = tools;
        let mut marked = 0;
        let mut written = Vec::new();
        for (i, (hash, size, _)) in now.iter().enumerate() {
            prefix = hash_of(&(prefix, hash));
            tokens += size;
            if self.written.contains(&prefix) {
                marked = tokens;
            }
            if i == 0 || i + 1 == now.len() || marks.contains(&i) {
                written.push(prefix);
            }
        }
        self.written.extend(written);
        for (rate, cost) in RATES.iter().zip(&mut self.totals.cost) {
            let cached = if rate.marked { marked } else { automatic };
            *cost += rate.read * cached as f64 + rate.write * (total - cached) as f64;
        }
        self.totals.calls += 1;
        self.totals.sent += total;
        self.totals.peak = self.totals.peak.max(total);
        if !wanted.is_empty() {
            for (message, (hash, ..)) in messages.iter().zip(&now) {
                self.texts.entry(*hash).or_insert_with(|| plain(message));
            }
            let found = |text: &str| {
                let pattern = regex::Regex::new(&regex::escape(text)).unwrap();
                now.iter()
                    .any(|(hash, ..)| pattern.is_match(&self.texts[hash]))
            };
            let mut whole = true;
            let mut edit = None;
            for (kind, text) in wanted {
                let seen = found(text);
                whole &= seen;
                if kind == "edit" {
                    edit = Some(edit.unwrap_or(true) && seen);
                }
            }
            self.totals.acted += 1;
            self.totals.whole += usize::from(whole);
            if let Some(edit) = edit {
                self.totals.edits += 1;
                self.totals.edits_whole += usize::from(edit);
            }
        }
        self.last = now;
    }
}

/// A recorded round as the chat keeps it.
fn round(step: &Recorded) -> Message {
    Message {
        replay: Some(Replay {
            turn: RecordedTurn {
                origin: None,
                text: step.text.clone(),
                calls: step
                    .calls
                    .iter()
                    .enumerate()
                    .map(|(i, call)| RecordedCall {
                        index: i as u64,
                        id: format!("c{i}"),
                        name: call.name.clone(),
                        arguments: call.arguments.clone(),
                    })
                    .collect(),
                output: Vec::new(),
                reasoning: Some(step.reasoning.clone()).filter(|r| !r.is_empty()),
                note: None,
            },
            results: step.calls.iter().map(|call| call.output.clone()).collect(),
        }),
        ..Message::text(Role::Assistant, "")
    }
}

/// What a summary takes, and what a token of it costs next to one of the input.
const SUMMARY_TOKENS: usize = 2_500;
const OUTPUT_PRICE: f64 = 5.;

/// The whole conversation, never shortened: what the frames are compared with. With
/// `pauses`, the service has forgotten a request by the time the next one comes.
///
/// With a `limit` it is the other usual way: a request that would take more is preceded by
/// a call that sums up everything so far, and the conversation goes on from the user's
/// messages and that summary. What a summary would say is not known, so it counts as
/// holding nothing word for word.
fn append_only(
    chat: &[Asked],
    base: &Message,
    settings: &Settings,
    tools: usize,
    pauses: bool,
    limit: Option<usize>,
) -> Totals {
    let mut meter = Meter::default();
    let mut messages = vec![base.clone()];
    for asked in chat {
        if pauses {
            meter.forget();
        }
        messages.push(Message::text(Role::User, asked.text.clone()));
        for step in asked.rounds.iter().map(Some).chain([None]) {
            let mut body = inference::request_body(settings, &messages);
            if limit.is_some_and(|limit| tools + body_tokens(&body) > limit) {
                messages.push(Message::text(Role::User, "Sum up the work so far."));
                body = inference::request_body(settings, &messages);
                meter.call(tools, body["messages"].as_array().unwrap(), &[], &[]);
                for cost in &mut meter.totals.cost {
                    *cost += SUMMARY_TOKENS as f64 * OUTPUT_PRICE;
                }
                messages.pop();
                let summary = "summary ".repeat(SUMMARY_TOKENS / 2);
                messages.retain(|m| m.role != Role::Assistant && m.content != summary);
                messages.push(Message::text(Role::User, summary));
                body = inference::request_body(settings, &messages);
            }
            let body = body["messages"].as_array().unwrap();
            meter.call(
                tools,
                body,
                &[],
                step.map_or(&[], |s| s.evidence.as_slice()),
            );
            messages.extend(step.map(round));
        }
        messages.push(Message::text(Role::Assistant, asked.reply.clone()));
    }
    meter.totals
}

/// The frames the loop sends for `chat` at the price of `rate`, step by step as `run`
/// builds them.
fn frames(
    chat: &[Asked],
    base: &Message,
    settings: &Settings,
    tools: usize,
    rate: &Rate,
    pauses: bool,
) -> Totals {
    let mut meter = Meter::default();
    let limits = FrameBudget::new(input_limit(settings), tools);
    let thousandths = |rate: f64| (rate * 1000.).round() as u32;
    let cache = Cache {
        price: CachePrice {
            read: thousandths(rate.read),
            write: thousandths(rate.write),
        },
        lifetime: if pauses {
            Duration::ZERO
        } else {
            Duration::MAX
        },
    };
    let offered = json!(["a tool"]);
    let mut transcript = Vec::new();
    let mut memory = None;
    for asked in chat {
        if pauses {
            meter.forget();
        }
        let request = Message::text(Role::User, asked.text.clone());
        let prepared = [base.clone(), request.clone()];
        transcript.push(request);
        let mut timeline = Timeline::new(
            settings,
            &prepared,
            &transcript,
            &offered,
            limits,
            memory.take(),
        )
        .unwrap();
        for (i, step) in asked.rounds.iter().map(Some).chain([None]).enumerate() {
            let lifetime = if i == 0 {
                cache.lifetime
            } else {
                Duration::MAX
            };
            timeline.plan(1., Cache { lifetime, ..cache });
            let (messages, marks) = timeline.messages();
            let marks: Vec<usize> = marks.iter().map(|&at| end_in_body(&messages, at)).collect();
            let body = inference::request_body(settings, &messages);
            let body = body["messages"].as_array().unwrap();
            meter.call(
                tools,
                body,
                &marks,
                step.map_or(&[], |s| s.evidence.as_slice()),
            );
            timeline.sending();
            let Some(step) = step else { continue };
            let share = timeline.share(step.calls.len());
            let (index, first) = timeline.next();
            let recorded = round(step);
            let Replay { turn, results } = recorded.replay.clone().unwrap();
            let exchanges = turn
                .calls
                .iter()
                .zip(results)
                .enumerate()
                .map(|(i, (call, result))| {
                    let call = ToolCall {
                        index: call.index,
                        id: call.id.clone(),
                        name: call.name.clone(),
                        arguments: call.arguments.clone(),
                    };
                    Exchange::new(first + i, call, result, share)
                })
                .collect();
            timeline.push(Round::new(
                index,
                RecordedTurn {
                    calls: Vec::new(),
                    ..turn
                },
                exchanges,
            ));
            transcript.push(recorded);
        }
        memory = Some(timeline.remember());
        transcript.push(Message::text(Role::Assistant, asked.reply.clone()));
    }
    meter.totals
}

/// What the replies of a chat say; the recordings end without one.
fn reply(rounds: &[Recorded]) -> String {
    let said: Vec<&str> = rounds
        .iter()
        .rev()
        .map(|round| round.text.trim())
        .filter(|text| !text.is_empty())
        .take(1)
        .collect();
    format!(
        "{}\n\nThe step is finished; the result is as described above.",
        said.join("\n")
    )
}

fn asked(text: String, rounds: Vec<Recorded>) -> Asked {
    let reply = reply(&rounds);
    Asked {
        text,
        rounds,
        reply,
    }
}

/// A question and its answer, about 60 and 700 tokens, that took no tools.
fn talked(i: usize) -> Asked {
    const WORDS: [&str; 10] = [
        "context", "window", "request", "service", "reply", "folder", "number", "answer", "memory",
        "letter",
    ];
    let text = |tokens: usize, seed: usize| {
        let mut out = String::new();
        for k in seed.. {
            let word = WORDS[(k * 7 + k / 3) % WORDS.len()];
            out.push_str(&format!("{word}{} ", k % 97));
            if out.len() >= 4 * tokens {
                break;
            }
        }
        out
    };
    Asked {
        text: format!("question {i}: {}", text(60, i * 31)),
        rounds: Vec::new(),
        reply: format!("answer {i}: {}", text(700, i * 57)),
    }
}

/// One recorded run asked for in `parts` requests: each later one says what the run said
/// at that point, or only to go on.
fn in_parts(run: &Run, parts: usize) -> Option<Vec<Asked>> {
    let n = run.rounds.len();
    if n < 4 * parts {
        return None;
    }
    Some(
        (0..parts)
            .map(|part| {
                let rounds = run.rounds[n * part / parts..n * (part + 1) / parts].to_vec();
                let text = if part == 0 {
                    run.request.clone()
                } else {
                    Some(rounds[0].text.trim())
                        .filter(|text| !text.is_empty())
                        .map_or("继续".to_owned(), |text| text.chars().take(400).collect())
                };
                asked(text, rounds)
            })
            .collect(),
    )
}

/// A run made up to the measure of the recorded ones. In turn a round searches, reads a
/// file it found, edits lines read one to five files ago, some of them twelve, and runs
/// the tests.
fn made_up(rounds: usize) -> Vec<Recorded> {
    let path = |file: usize| format!("src/part_{}/module_{file}.rs", file % 7);
    let name = |file: usize, line: usize| format!("value_{file}_{}", line * 7919 % 9973);
    let code = |file: usize, line: usize| {
        let (made, used) = (name(file, line), name(file, line / 2));
        format!("    let {made} = checked({used}, {line})?; // {made} follows {used}")
    };
    let cited = |kind: &str, text: String| (kind.to_owned(), text);
    (0..rounds)
        .map(|i| {
            let file = i / 4;
            let (tool, arguments, output, evidence) = match i % 4 {
                0 => {
                    let found: Vec<String> = (0..30)
                        .map(|n| format!("{}:{}:{}", path(file + n % 3), n * 9, code(file, n * 9)))
                        .collect();
                    let arguments = json!({"pattern": name(file, 3), "path": "src"});
                    (
                        "search_files",
                        arguments,
                        json!({"matches": found}),
                        Vec::new(),
                    )
                }
                1 => {
                    let lines: Vec<String> = (1..=260)
                        .map(|n| format!("{n}: {}", code(file, n)))
                        .collect();
                    let output = json!({
                        "content": lines.join("\n"), "start_line": 1, "total_lines": 260,
                    });
                    let evidence = vec![cited("path", path(file))];
                    ("read_file", json!({"path": path(file)}), output, evidence)
                }
                2 => {
                    let ago = if file % 9 == 8 { 12 } else { file % 5 };
                    let edited = file.saturating_sub(ago);
                    let old: Vec<String> = (100..104).map(|n| code(edited, n)).collect();
                    let evidence = std::iter::once(cited("path", path(edited)))
                        .chain(old.iter().map(|line| cited("edit", line.trim().to_owned())))
                        .collect();
                    let arguments = json!({
                        "path": path(edited),
                        "old_text": old.join("\n"),
                        "new_text": old.join("\n").replace("checked", "expected"),
                    });
                    let output = json!({"path": path(edited), "written_bytes": 280});
                    ("edit_file", arguments, output, evidence)
                }
                _ => {
                    let lines: Vec<String> = (0..60)
                        .map(|n| format!("test part_{}::case_{n} ... ok", (file + n) % 7))
                        .collect();
                    let output = json!({"exit_code": 0, "stdout": lines.join("\n")});
                    let command = json!({"command": format!("cargo test part_{}", file % 7)});
                    ("run_command", command, output, Vec::new())
                }
            };
            Recorded {
                text: format!("Step {i} looks at {}.", name(file, 1)),
                reasoning: String::new(),
                calls: vec![Called {
                    name: tool.into(),
                    arguments: arguments.to_string(),
                    output: output.to_string(),
                }],
                evidence,
            }
        })
        .collect()
}

/// What every change to the frames is held to. The numbers leave a little room above and
/// below what was measured when they were written.
#[test]
fn frames_cost_less_than_sending_everything_and_keep_what_is_quoted_in_view() {
    let chat = [
        asked(
            "Go through the modules and correct them.".into(),
            made_up(60),
        ),
        asked(
            "Now do the same for the rest of them, please.".into(),
            made_up(40),
        ),
    ];
    let base = Message::text(Role::System, "SYSTEM ".repeat(200));
    let (tools, mut settings) = (4000, Settings::default());
    settings.connection.model = "fixture".into();
    // The window, whether the service forgets the chat between the requests, the most the
    // frames may cost at two of the prices, in percent, and the least share of rounds that
    // find all they quote.
    for (window, pauses, [marks, auto], least) in [
        (100_000, false, [73., 56.], 98.),
        (32_000, true, [48., 33.], 90.),
    ] {
        settings.connection.context_window_tokens = window;
        let whole = append_only(&chat, &base, &settings, tools, pauses, None);
        for (i, most) in [(0, marks), (3, auto)] {
            let framed = frames(&chat, &base, &settings, tools, &RATES[i], pauses);
            let cost = framed.cost[i] * 100. / whole.cost[i];
            let seen = framed.whole as f64 * 100. / framed.acted as f64;
            let case = format!("{window}, {}", RATES[i].name);
            assert!(
                framed.peak < window as usize,
                "{case}: peak {}",
                framed.peak
            );
            assert!(cost <= most, "{case}: cost {cost:.1}%");
            assert!(seen >= least, "{case}: seen {seen:.1}%");
        }
    }
}

#[test]
#[ignore = "needs recorded runs; see script/context-bench/README.md"]
fn recorded_runs_through_the_frames() {
    let path = std::env::var("JANUS_TRAJECTORIES").expect("JANUS_TRAJECTORIES names the file");
    let every: usize = std::env::var("EVERY")
        .ok()
        .and_then(|n| n.parse().ok())
        .unwrap_or(1);
    let runs: Vec<Run> = std::fs::read_to_string(path)
        .unwrap()
        .lines()
        .step_by(every)
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let root = tempfile::tempdir().unwrap();
    let workspace = crate::workspace::Workspace::open(root.path()).unwrap();
    let session = SessionTools::new(workspace.clone());
    let mut settings = Settings::default();
    settings.connection.context_window_tokens = std::env::var("WINDOW")
        .ok()
        .and_then(|n| n.parse().ok())
        .unwrap_or(200_000);
    settings.connection.model = "fixture".into();
    let base = Message::text(Role::System, workspace.instructions());
    let mut definitions = session.definitions();
    definitions.push(recall_definition());
    let tools = estimate_tokens(&json!(definitions).to_string());

    let mut chats: Vec<(&str, Vec<Vec<Asked>>)> = Vec::new();
    chats.push((
        "one task",
        runs.iter()
            .map(|run| vec![asked(run.request.clone(), run.rounds.clone())])
            .collect(),
    ));
    chats.push((
        "one task in 3 requests",
        runs.iter().filter_map(|run| in_parts(run, 3)).collect(),
    ));
    chats.push((
        "one task in 6 requests",
        runs.iter().filter_map(|run| in_parts(run, 6)).collect(),
    ));
    // Tasks on the same repository, as one long request and as one chat.
    let mut together: std::collections::BTreeMap<(String, String), Vec<&Run>> = Default::default();
    for run in &runs {
        let instance = run.id.split_once("__").map_or("", |(_, rest)| rest);
        let repository = instance.rsplit_once('-').map_or("", |(name, _)| name);
        together
            .entry((run.source.clone(), repository.to_owned()))
            .or_default()
            .push(run);
    }
    let fives: Vec<&[&Run; 5]> = together
        .values()
        .flat_map(|runs| runs.as_chunks().0)
        .collect();
    chats.push((
        "5 tasks in one request",
        fives
            .iter()
            .map(|runs| {
                let texts: Vec<&str> = runs.iter().map(|run| run.request.as_str()).collect();
                let rounds = runs.iter().flat_map(|run| run.rounds.clone()).collect();
                vec![asked(texts.join("\n\n"), rounds)]
            })
            .collect(),
    ));
    chats.push((
        "5 tasks in one chat",
        fives
            .iter()
            .map(|runs| {
                runs.iter()
                    .map(|run| asked(run.request.clone(), run.rounds.clone()))
                    .collect()
            })
            .collect(),
    ));
    chats.push((
        "40 questions, then one task",
        runs.iter()
            .map(|run| {
                let task = asked(run.request.clone(), run.rounds.clone());
                (0..40).map(talked).chain([task]).collect()
            })
            .collect(),
    ));

    println!(
        "tools {tools} tokens, system {} tokens",
        estimate_tokens(&base.content)
    );
    let only = std::env::var("ONLY").unwrap_or_default();
    for (name, chats) in chats.iter().filter(|(name, _)| name.contains(&only)) {
        for pauses in [false, true] {
            if pauses && chats.iter().all(|chat| chat.len() == 1) {
                continue;
            }
            println!(
                "== {name}{}: {} chats",
                if pauses {
                    ", the cache gone between requests"
                } else {
                    ""
                },
                chats.len()
            );
            let (settings, base) = (&settings, &base);
            let whole = across(chats, |chat| {
                append_only(chat, base, settings, tools, pauses, None)
            });
            println!("  {:14}  {}", "everything", whole.line());
            let window = settings.connection.context_window_tokens as usize;
            let summed = across(chats, |chat| {
                append_only(chat, base, settings, tools, pauses, Some(window * 85 / 100))
            });
            let costs: Vec<String> = (summed.cost.iter().zip(whole.cost))
                .map(|(summed, whole)| format!("{:.1}%", summed * 100. / whole))
                .collect();
            println!(
                "  {:14}  {}  cost {}",
                "with summaries",
                summed.line(),
                costs.join(" ")
            );
            for (i, rate) in RATES.iter().enumerate() {
                let framed = across(chats, |chat| {
                    frames(chat, base, settings, tools, rate, pauses)
                });
                println!(
                    "  {:14}  {}  cost {:5.1}%",
                    rate.name,
                    framed.line(),
                    framed.cost[i] * 100. / whole.cost[i]
                );
            }
        }
    }
}

/// `measure` for every chat, on four threads.
fn across(chats: &[Vec<Asked>], measure: impl Fn(&[Asked]) -> Totals + Sync) -> Totals {
    let next = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|scope| {
        let threads: Vec<_> = (0..4)
            .map(|_| {
                scope.spawn(|| {
                    let mut total = Totals::default();
                    while let Some(chat) =
                        chats.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
                    {
                        total.add(&measure(chat));
                    }
                    total
                })
            })
            .collect();
        let mut total = Totals::default();
        for thread in threads {
            total.add(&thread.join().unwrap());
        }
        total
    })
}
