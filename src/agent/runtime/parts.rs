//! A reply longer than its model writes at once goes on in the next model call: what it
//! said stays, the model is asked for the rest, and the reader gets one text.
use super::Reply;
use crate::{
    domain::{Message, Role},
    inference::Turn,
};
use janus_context::byte_floor;

/// How many calls in a row may each take a reply further.
const MOST: usize = 8;
/// How many in a row may bring nothing but thinking.
const MOST_SILENT: usize = 2;
/// How much of the end of a part the next one begins with, in bytes, so that the two can
/// be joined where they overlap: in the middle of a word, or of a line of code.
const OVERLAP: usize = 96;

/// Sent after a reply that was cut off, before its last words.
const GO_ON: &str = "[Janus] That reply reached the output limit and was cut off. Go on from there: \
    the user reads the parts as one text, so add no introduction, no summary and no apology. Begin \
    with the last words you wrote, exactly as they are, so that the parts can be joined, and then go \
    on. Those words were:";
/// Sent where the limit came before anything was said.
const SAY_SOMETHING: &str = "[Janus] Your last reply reached the output limit while you were still \
    thinking, so nothing of it was kept. Think briefly this time, and act or answer in small steps.";

/// Whether a reply goes on after `turn`, the `nth` in a row that was cut off.
pub(super) fn goes_on(turn: &Turn, nth: usize) -> bool {
    match last_words(&turn.text) {
        None => nth <= MOST_SILENT,
        // A model that repeats itself without end reaches the limit every time.
        Some(end) => nth <= MOST && turn.text.matches(end).count() < 4,
    }
}

/// What a part ends with, for the next one to begin with. None for one that said nothing.
pub(super) fn last_words(text: &str) -> Option<&str> {
    if text.trim().is_empty() {
        return None;
    }
    let end = &text[byte_floor(text, text.len().saturating_sub(OVERLAP))..];
    // Whole words, where there are any.
    let word = end
        .find(char::is_whitespace)
        .filter(|&at| at < OVERLAP / 2 && end.len() < text.len());
    let end = word.map_or(end, |at| end[at..].trim_start());
    Some(end).filter(|end| !end.is_empty())
}

/// What asks for the rest of a reply of which `text` was the last part.
pub(super) fn instruction(text: &str) -> String {
    match last_words(text) {
        Some(end) => format!("{GO_ON}\n\n{end}"),
        None => SAY_SOMETHING.into(),
    }
}

/// What a chat whose history goes out as it is sends after `turn`, which was cut off.
pub(super) fn ask_for_more(turn: &Turn) -> impl Iterator<Item = Message> + use<> {
    let said = (!turn.text.trim().is_empty()).then(|| Message {
        reasoning_content: turn.reasoning_content.clone(),
        ..Message::text(Role::Assistant, turn.text.clone())
    });
    let more = Message::text(Role::User, instruction(&turn.text));
    said.into_iter().chain([more])
}

/// Why a request ends whose reply reached the limit again and again.
pub(super) fn too_long() -> String {
    t!(
        "模型连续多次写到输出长度上限（finish_reason=length）仍未写完，已停止；收到的内容都保留了。点“继续”可以接着写，也可以调高模型的输出上限，或把任务分成几步。",
        "The model reached its output limit several times in a row (finish_reason=length) without finishing, so the request stopped; everything received is kept. Click Continue to go on, raise the model's output limit, or split the task into steps."
    )
    .into()
}

/// How the text of a part goes together with the end of the one before.
#[derive(Debug, PartialEq, Eq)]
enum Joint {
    /// It begins with that end and goes on from here.
    At(usize),
    /// All of it may be the beginning of that end.
    Open,
    /// It does not repeat it.
    Apart,
}

/// Compares what `text` begins with to `end`, the last words of the part before. Spaces
/// and line breaks do not count, and neither does a code block opened again.
fn joint(end: &str, text: &str) -> Joint {
    let begin = text.trim_start();
    let mut from = text.len() - begin.len();
    if begin.starts_with("```") && !end.trim_start().starts_with("```") {
        let Some(line) = begin.find('\n') else {
            return Joint::Open;
        };
        from += line;
    } else if !begin.is_empty() && "```".starts_with(begin) {
        return Joint::Open;
    }
    for tail in tails(end) {
        match overlap(tail, &text[from..]) {
            Joint::At(at) => return Joint::At(from + at),
            Joint::Open => return Joint::Open,
            Joint::Apart => {}
        }
    }
    Joint::Apart
}

/// `end`, and what of it a model may begin with instead: fewer of the last words, as long
/// as they are enough to be no chance, or the line it stopped in.
fn tails(end: &str) -> impl Iterator<Item = &str> {
    let letters = |text: &str| text.chars().filter(|c| !c.is_whitespace()).count();
    let line = end.rfind('\n').map_or(0, |at| at + 1);
    let apart =
        |c: char| c.is_whitespace() || matches!(c, '，' | '。' | '；' | '：' | '、' | '！' | '？');
    let starts = end
        .match_indices(apart)
        .map(|(at, space)| at + space.len())
        .filter(move |&at| {
            let left = letters(&end[at..]);
            left >= 12 || at == line && left >= 2
        });
    std::iter::once(0).chain(starts).map(|at| &end[at..])
}

/// How `text` goes on after `end`, if it begins with it.
fn overlap(end: &str, text: &str) -> Joint {
    let mut given = text
        .char_indices()
        .filter(|(_, letter)| !letter.is_whitespace());
    let mut at = 0;
    for expected in end.chars().filter(|letter| !letter.is_whitespace()) {
        match given.next() {
            Some((place, letter)) if letter == expected => at = place + letter.len_utf8(),
            Some(_) => return Joint::Apart,
            None => return Joint::Open,
        }
    }
    // Of the space after the last word, what was there already is not said twice.
    let space = &end[end.trim_end().len()..];
    let same = space
        .chars()
        .zip(text[at..].chars())
        .take_while(|(there, here)| there == here)
        .map(|(letter, _)| letter.len_utf8())
        .sum::<usize>();
    if at + same == text.len() && same < space.len() {
        return Joint::Open;
    }
    Joint::At(at + same)
}

/// The text of one model call on its way to the reader.
pub(super) struct Live<'a, F> {
    reply: &'a mut F,
    /// The last words of the part before, which this one begins with.
    end: Option<&'a str>,
    /// What arrived, and what of it was passed on: nothing until it is known how it goes
    /// together with the part before.
    arrived: String,
    shown: String,
    joined: bool,
}

impl<'a, F: FnMut(Reply)> Live<'a, F> {
    pub(super) fn new(reply: &'a mut F, end: Option<&'a str>) -> Self {
        Self {
            reply,
            end,
            arrived: String::new(),
            shown: String::new(),
            joined: end.is_none(),
        }
    }

    pub(super) fn text(&mut self, text: String) {
        self.arrived.push_str(&text);
        let text = match self.end.filter(|_| !self.joined) {
            None => text,
            Some(end) => match joint(end, &self.arrived) {
                Joint::Open => return,
                Joint::At(at) => self.arrived[at..].to_owned(),
                Joint::Apart => self.arrived.clone(),
            },
        };
        self.joined = true;
        self.shown.push_str(&text);
        if !text.is_empty() {
            (self.reply)(Reply::Text(text));
        }
    }

    /// Takes back what the call has said, as when it starts over.
    pub(super) fn take_back(&mut self) {
        if !self.shown.is_empty() {
            (self.reply)(Reply::Retract(self.shown.len()));
        }
        self.arrived.clear();
        self.shown.clear();
        self.joined = self.end.is_none();
    }

    /// Makes what is shown exactly the text of `turn`, which loses what it repeats of the
    /// part before. Some services report the text only at the end, or differently from
    /// what they streamed, and thinking the model closed without opening is known only
    /// then.
    pub(super) fn settle(self, turn: &mut Turn) {
        if turn.text.is_empty() && !turn.thinking_taken_from_text() {
            turn.text = self.arrived;
        }
        if let Some(Joint::At(at)) = self.end.map(|end| joint(end, &turn.text)) {
            turn.text.drain(..at);
        }
        if let Some(rest) = turn.text.strip_prefix(self.shown.as_str()) {
            if !rest.is_empty() {
                (self.reply)(Reply::Text(rest.to_owned()));
            }
            return;
        }
        (self.reply)(Reply::Retract(self.shown.len()));
        if !turn.text.is_empty() {
            (self.reply)(Reply::Text(turn.text.clone()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_part_is_joined_to_the_one_before_where_they_overlap() {
        for (end, text, joined) in [
            ("the quick brow", "the quick brown fox", "n fox"),
            ("the quick", "the quick brown", " brown"),
            // Spaces at the start of a reply get lost, and those that were there stay.
            ("    return x + ", "return x + y", "y"),
            ("a();\n    ", "a();\n    b();", "b();"),
            ("a();\n    ", "a();\n        b();", "    b();"),
            ("a();\n", "a();\nb();", "b();"),
            // The code block is still open; the model opens it again.
            ("    let x =", "```rust\n    let x = 1;", " 1;"),
            ("天地玄", "天地玄黄", "黄"),
            // Fewer of the last words, or only the line it stopped in.
            (
                "we saw that the quick brow",
                "that the quick brown fox",
                "n fox",
            ),
            ("fn one() {\n    le", "    let y = 2;", "t y = 2;"),
            (
                "先说天地玄黄，再说宇宙洪荒日月盈昃辰宿列",
                "再说宇宙洪荒日月盈昃辰宿列张",
                "张",
            ),
        ] {
            let Joint::At(at) = joint(end, text) else {
                panic!("{end:?} {text:?}: {:?}", joint(end, text));
            };
            assert_eq!(&text[at..], joined, "{end:?} {text:?}");
        }
        for (end, text) in [
            ("the quick brow", "n fox"),
            ("a();", "b();"),
            // One more of the same, not the same again.
            ("    }\n}\n", "}\n\nfn next()"),
            ("| a | b |\n", "| b | c |\n"),
            ("say no no", "no more"),
        ] {
            assert_eq!(joint(end, text), Joint::Apart, "{end:?} {text:?}");
        }
        for (end, text) in [
            ("the quick brow", "the qu"),
            ("the quick brow", ""),
            ("let x", "``"),
            ("let x", "```rust"),
            ("a();\n    ", "a();\n"),
        ] {
            assert_eq!(joint(end, text), Joint::Open, "{end:?} {text:?}");
        }
    }

    #[test]
    fn the_reader_sees_each_word_once_however_the_text_arrives() {
        let end = "the quick brow";
        for (whole, expected) in [
            ("the quick brown fox", "n fox"),
            ("n fox", "n fox"),
            ("the end", "the end"),
        ] {
            for size in 1..=whole.len() {
                let mut shown = String::from(end);
                let mut reply = |reply| match reply {
                    Reply::Text(text) => shown.push_str(&text),
                    Reply::Retract(bytes) => shown.truncate(shown.len() - bytes),
                };
                let mut live = Live::new(&mut reply, Some(end));
                // Lost on the way once.
                live.text(whole[..size].to_owned());
                live.take_back();
                for piece in whole.as_bytes().chunks(size) {
                    live.text(String::from_utf8(piece.to_vec()).unwrap());
                }
                let mut turn = Turn {
                    text: whole.into(),
                    ..Turn::default()
                };
                live.settle(&mut turn);
                assert_eq!(turn.text, expected, "{size}");
                assert_eq!(shown, format!("{end}{expected}"), "{size}");
            }
        }
    }

    #[test]
    fn the_last_words_are_whole_and_few() {
        assert_eq!(last_words(" \n"), None);
        assert_eq!(last_words("short"), Some("short"));
        let long = "one two three ".repeat(20);
        let end = last_words(&long).unwrap();
        assert!(end.len() <= OVERLAP && long.ends_with(end), "{end:?}");
        assert!(
            ["one", "two", "three"].contains(&end.split(' ').next().unwrap()),
            "{end:?}"
        );
        let chinese = "天地玄黄宇宙洪荒".repeat(20);
        let end = last_words(&chinese).unwrap();
        assert!(end.len() <= OVERLAP + 3 && chinese.ends_with(end));
    }

    #[test]
    fn a_reply_that_repeats_itself_does_not_go_on() {
        let turn = |text: &str| Turn {
            text: text.into(),
            ..Turn::default()
        };
        let counted: String = (0..400).map(|n| format!("line {n}\n")).collect();
        assert!(goes_on(&turn(&counted), 1) && goes_on(&turn(&counted), MOST));
        assert!(!goes_on(&turn(&counted), MOST + 1));
        assert!(!goes_on(&turn(&"and so on ".repeat(400)), 1));
        // Thinking alone.
        assert!(goes_on(&turn(""), MOST_SILENT) && !goes_on(&turn(""), MOST_SILENT + 1));
    }
}
