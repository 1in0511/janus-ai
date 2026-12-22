//! Which rounds are likely to be needed again, for a frame that is sent anew as a whole
//! and can show any of them in full (`janus_context::pick`).
//!
//! The numbers say how much older, in tokens, a round counts than it is. They are a fit of
//! 500 recorded runs of four agents (`script/context-bench`): whether one of the next calls
//! quoted something that only this round had shown. Fitted to any three of the agents they
//! come out much alike, and hold for the fourth.
use super::{Exchange, Round};
use std::collections::{HashMap, HashSet};

/// Names of files and places in them are what later calls quote most, at any age.
const FOUND: i64 = -8_000;
/// A file is rather read again than quoted from far back.
const READ: i64 = 30_000;
const WRITTEN: i64 = 28_000;
const OTHER: i64 = 13_000;
/// At least half of its lines were read again since.
const READ_AGAIN: i64 = 50_000;
/// One of the last few rounds was about the same path.
const AT_HAND: i64 = -24_000;
const LAST_ROUNDS: usize = 8;

/// What a call was about, as far as it tells how soon its result is needed again.
struct Subject {
    kind: i64,
    path: Option<String>,
    /// The lines of the file it showed.
    lines: Option<(u64, u64)>,
}

impl Subject {
    fn of(exchange: &Exchange) -> Self {
        let kind = match exchange.call.name.as_str() {
            "glob_files" | "search_files" | "list_directory" | "web_search" => FOUND,
            "read_file" => READ,
            "write_file" | "edit_file" | "apply_patch" => WRITTEN,
            _ => OTHER,
        };
        let path = exchange.arguments()["path"]
            .as_str()
            .map(|path| path.trim_start_matches("./").to_owned());
        let lines = (kind == READ).then(|| {
            let result = exchange.result();
            let start = result["start_line"].as_u64()?;
            let count = result["content"].as_str()?.lines().count() as u64;
            Some((start, start + count))
        });
        Self {
            kind,
            path,
            lines: lines.flatten(),
        }
    }
}

/// What to add to the age of each of `rounds`, which come oldest first.
pub(super) fn handicaps(rounds: &[&Round]) -> Vec<i64> {
    let subjects: Vec<Vec<Subject>> = rounds
        .iter()
        .map(|round| round.exchanges.iter().map(Subject::of).collect())
        .collect();
    let at_hand: HashSet<&str> = subjects
        .iter()
        .rev()
        .take(LAST_ROUNDS)
        .flatten()
        .filter_map(|subject| subject.path.as_deref())
        .collect();
    let mut read_later: HashMap<&str, Vec<(u64, u64)>> = HashMap::new();
    let mut handicaps: Vec<i64> = subjects
        .iter()
        .rev()
        .map(|calls| {
            // A round stays or goes as a whole: its likeliest result speaks for it.
            let handicap = calls.iter().map(|call| {
                let mut handicap = call.kind;
                let Some(path) = call.path.as_deref() else {
                    return handicap;
                };
                if at_hand.contains(path) {
                    handicap += AT_HAND;
                }
                if let (Some((from, to)), Some(later)) = (call.lines, read_later.get(path))
                    && later.iter().any(|&(start, end)| {
                        2 * end.min(to).saturating_sub(start.max(from)) >= to - from
                    })
                {
                    handicap += READ_AGAIN;
                }
                handicap
            });
            let handicap = handicap.min().unwrap_or(OTHER);
            for call in calls {
                if let (Some(path), Some(lines)) = (call.path.as_deref(), call.lines) {
                    read_later.entry(path).or_default().push(lines);
                }
            }
            handicap
        })
        .collect();
    handicaps.reverse();
    handicaps
}
