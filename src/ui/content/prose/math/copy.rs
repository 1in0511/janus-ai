//! An inline formula holds two non-breaking spaces in its paragraph's text, and those are
//! what egui copies from a selection. At the end of a pass in which a selection was
//! copied, each pair goes back to the formula it stands for, as `$…$`.

use eframe::egui;
use std::{ops::Range, sync::Arc};

const SLOT: &str = "\u{a0}\u{a0}";
/// How much text on either side of a formula tells it from the others.
const CONTEXT: usize = 32;

/// The inline formulas painted in this pass, in order, each with the text around it.
#[derive(Clone, Default)]
struct Painted(Vec<Slot>);

#[derive(Clone)]
struct Slot {
    before: String,
    source: String,
    after: String,
}

fn painted() -> egui::Id {
    egui::Id::new("inline-formulas-painted")
}

/// Keeps the formulas at `slots` of `text` for this pass's copy, if there is one.
pub(super) fn note<'a>(
    ctx: &egui::Context,
    text: &str,
    slots: impl Iterator<Item = (Range<usize>, &'a str)>,
) {
    let copying = ctx.input(|input| {
        input
            .events
            .iter()
            .any(|event| matches!(event, egui::Event::Copy | egui::Event::Cut))
    });
    if !copying {
        return;
    }
    let hooked = ctx.data_mut(|data| {
        std::mem::replace(data.get_temp_mut_or(painted().with("hooked"), false), true)
    });
    if !hooked {
        // egui's own selection hook is added with the context, so it has copied by then.
        ctx.on_end_pass("inline formula copies", Arc::new(put_back));
    }
    let slots: Vec<_> = slots.collect();
    let mut noted = Vec::with_capacity(slots.len());
    for (index, (range, source)) in slots.iter().enumerate() {
        let from = index
            .checked_sub(1)
            .map_or(0, |previous| slots[previous].0.end);
        let to = slots
            .get(index + 1)
            .map_or(text.len(), |(next, _)| next.start);
        let (Some(before), Some(after)) = (text.get(from..range.start), text.get(range.end..to))
        else {
            continue;
        };
        let skip = before.chars().count().saturating_sub(CONTEXT);
        noted.push(Slot {
            before: before.chars().skip(skip).collect(),
            source: format!("${source}$"),
            after: after.chars().take(CONTEXT).collect(),
        });
    }
    ctx.data_mut(|data| {
        data.get_temp_mut_or_default::<Painted>(painted())
            .0
            .extend(noted);
    });
}

fn put_back(ctx: &egui::Context) {
    let Some(Painted(slots)) = ctx.data_mut(|data| data.remove_temp::<Painted>(painted())) else {
        return;
    };
    ctx.output_mut(|output| {
        for command in &mut output.commands {
            if let egui::OutputCommand::CopyText(text) = command
                && text.contains(SLOT)
            {
                *text = restore(text, &slots);
            }
        }
    });
}

/// `copied` with its formula slots filled. A selection runs unbroken down the page, so
/// the formulas in it are a run of those painted: the one whose surrounding text matches
/// best is taken.
fn restore(copied: &str, slots: &[Slot]) -> String {
    let pieces: Vec<&str> = copied.split(SLOT).collect();
    let count = pieces.len() - 1;
    if count > slots.len() {
        return copied.to_owned();
    }
    let shared = |a: &mut dyn Iterator<Item = char>, b: &mut dyn Iterator<Item = char>| {
        a.zip(b).take_while(|(a, b)| a == b).count()
    };
    let score = |start: usize| -> usize {
        (0..count)
            .map(|k| {
                let slot = &slots[start + k];
                shared(&mut pieces[k].chars().rev(), &mut slot.before.chars().rev())
                    + shared(&mut pieces[k + 1].chars(), &mut slot.after.chars())
            })
            .sum()
    };
    let start = (0..=slots.len() - count)
        .max_by_key(|&start| (score(start), std::cmp::Reverse(start)))
        .unwrap_or(0);
    let mut out = pieces[0].to_owned();
    for (k, piece) in pieces[1..].iter().enumerate() {
        out.push_str(&slots[start + k].source);
        out.push_str(piece);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_copy_starting_past_some_formulas_fills_in_the_ones_it_holds() {
        let slot = |before: &str, source: &str, after: &str| Slot {
            before: before.into(),
            source: source.into(),
            after: after.into(),
        };
        let slots = [
            slot("Before ", "$a$", " after "),
            slot(" after ", "$b$", " end."),
            slot("Then ", "$c$", " last."),
        ];
        assert_eq!(
            restore("ter \u{a0}\u{a0} end.\nThen \u{a0}\u{a0} la", &slots),
            "ter $b$ end.\nThen $c$ la"
        );
        // More slots than were painted: the text stays as copied.
        let copied = "\u{a0}\u{a0}\u{a0}\u{a0}\u{a0}\u{a0}\u{a0}\u{a0}";
        assert_eq!(restore(copied, &slots), copied);
    }
}
