use super::{Policy, policy::Limits, weight};

/// The omitted interval between a retained prefix and suffix, in message or
/// index-line positions. No tool result or message body is stored here.
#[derive(Clone, Copy)]
pub struct Gap {
    pub start: usize,
    pub end: usize,
}

/// Pick an exchange boundary for a chat that no longer fits. Prefer preserving
/// the first exchange, then maximize the recent history. The host measures
/// each candidate after encoding it, including tools and the omission notice.
pub fn history_gap(
    system: usize,
    starts: &[usize],
    mut fits: impl FnMut(Gap) -> bool,
) -> Option<Gap> {
    let current = *starts.last()?;
    let second = starts.get(1).copied().unwrap_or(current);
    for start in [second, system] {
        // The user-message positions are sorted. Every candidate omits at
        // least one message and retains the current request in the suffix.
        if start >= current
            || !fits(Gap {
                start,
                end: current,
            })
        {
            continue;
        }
        let mut low = starts.partition_point(|&i| i <= start);
        let mut high = starts.len() - 1;
        while low < high {
            let middle = low + (high - low) / 2;
            if fits(Gap {
                start,
                end: starts[middle],
            }) {
                high = middle;
            } else {
                low = middle + 1;
            }
        }
        return Some(Gap {
            start,
            end: starts[low],
        });
    }
    None
}

/// The exchange a chat that outgrew its window goes on from after its first one, or
/// after nothing when there is no `first`. `exchanges` are the sizes of the others.
///
/// It goes through the chat as it grew: whenever one more exchange would not fit, the
/// oldest leave until a quarter of `room` is free. The same history gives the same
/// answer, so for a while each message only adds to the request before it, and the
/// service still holds the rest.
pub fn settled_start(first: usize, exchanges: &[usize], room: usize) -> usize {
    let (room, lower) = (room as u128, Limits::three_quarters(room) as u128);
    let mut used = first as u128;
    let mut start = 0;
    for (i, &size) in exchanges.iter().enumerate() {
        used += size as u128;
        if used > room {
            while start < i && used > lower {
                used -= exchanges[start] as u128;
                start += 1;
            }
        }
    }
    start
}

/// The first requests often set rules. They get a quarter of the index and
/// the newest fill the rest, with at least one line retained at either end.
pub fn index_gap(lines: &[String], budget: usize) -> Option<Gap> {
    // When the two scans meet everything fits. The omitted middle never
    // needs to be measured, even in a very long conversation.
    let cost = |line: &str| weight(line).saturating_add(1);
    let mut used = 0usize;
    let mut start = 0;
    while start < lines.len() {
        let next = used.saturating_add(cost(&lines[start]));
        if start > 0 && next > budget / 4 {
            break;
        }
        used = next;
        start += 1;
    }
    let mut end = lines.len();
    while end > start {
        let next = used.saturating_add(cost(&lines[end - 1]));
        if end < lines.len() && next > budget {
            break;
        }
        used = next;
        end -= 1;
    }
    (start < end).then_some(Gap { start, end })
}
