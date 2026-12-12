//! Some services send a reasoning model's thinking inside its reply, between `<think>`
//! and `</think>` at the start (MiniMax, and Qwen, DeepSeek-R1 or GLM served without a
//! reasoning parser). It is taken out and shown as thinking, as when it comes apart,
//! and does not go back to the model as part of the reply.

const OPEN: &str = "<think>";
const CLOSE: &str = "</think>";

#[derive(Default)]
pub(super) struct Inline {
    state: State,
    /// What may still turn out to be part of a tag.
    held: String,
    /// The reply opened with the tag, so a closing tag later on is the model's text.
    opened: bool,
}

#[derive(Default, Clone, Copy, PartialEq)]
enum State {
    /// Nothing but blanks seen yet, so the reply may still open with the tag.
    #[default]
    Start,
    /// Just after the opening tag, where the blank lines before the thinking are left out.
    Opened,
    Thinking,
    /// Just after the closing tag, where the blank lines before the reply are left out.
    Closed,
    Reply,
}

#[derive(Default, Debug, PartialEq)]
pub(super) struct Split {
    pub reply: String,
    pub thinking: String,
    /// The thinking ended in this piece.
    pub closed: bool,
}

impl Inline {
    /// The next piece of the reply, split into what is reply and what is thinking.
    pub(super) fn push(&mut self, text: &str) -> Split {
        let mut split = Split::default();
        if self.state == State::Reply {
            split.reply.push_str(text);
            return split;
        }
        self.held.push_str(text);
        loop {
            match self.state {
                State::Start => {
                    let start = self.held.trim_start();
                    if let Some(rest) = start.strip_prefix(OPEN) {
                        self.held = rest.to_owned();
                        self.state = State::Opened;
                        self.opened = true;
                    } else if OPEN.starts_with(start) {
                        break;
                    } else {
                        self.state = State::Reply;
                    }
                }
                State::Thinking => {
                    if let Some(end) = self.held.find(CLOSE) {
                        split.thinking.push_str(&self.held[..end]);
                        self.held.drain(..end + CLOSE.len());
                        split.closed = true;
                        self.state = State::Closed;
                        continue;
                    }
                    // Keep back what may be the start of the closing tag; the tag is
                    // ASCII, so what is kept starts on a character boundary.
                    let keep = (1..CLOSE.len())
                        .rev()
                        .find(|&length| self.held.ends_with(&CLOSE[..length]))
                        .unwrap_or(0);
                    let at = self.held.len() - keep;
                    split.thinking.push_str(&self.held[..at]);
                    self.held.drain(..at);
                    break;
                }
                State::Opened | State::Closed => {
                    let rest = self.held.trim_start();
                    if rest.is_empty() {
                        self.held.clear();
                        break;
                    }
                    self.held = rest.to_owned();
                    self.state = if self.state == State::Opened {
                        State::Thinking
                    } else {
                        State::Reply
                    };
                }
                State::Reply => {
                    split.reply.push_str(&std::mem::take(&mut self.held));
                    break;
                }
            }
        }
        split
    }

    /// Whether the reply opened with the tag.
    pub(super) fn opened(&self) -> bool {
        self.opened
    }

    /// What is still held when the reply ends: thinking that was never closed stays
    /// thinking, and anything else is reply.
    pub(super) fn finish(&mut self) -> Split {
        let held = std::mem::take(&mut self.held);
        match std::mem::replace(&mut self.state, State::Reply) {
            State::Thinking => Split {
                thinking: held,
                ..Split::default()
            },
            State::Opened | State::Closed => Split::default(),
            State::Start | State::Reply => Split {
                reply: held,
                ..Split::default()
            },
        }
    }
}

/// A reply whose thinking began in the prompt, as chat templates that open the tag
/// themselves do (Qwen3's thinking models, QwQ, DeepSeek-R1 served without a reasoning
/// parser): the model writes only the closing tag. Known only when the reply ends, so
/// the thinking and the reply it splits into are returned then. The tag ends or starts
/// its line, as templates write it; one inside a code block or a sentence, or after an
/// opening one, is the model's text.
pub(super) fn closed_only(text: &str) -> Option<(&str, &str)> {
    let end = text.find(CLOSE)?;
    let (before, after) = (&text[..end], &text[end + CLOSE.len()..]);
    let thinking = before.trim();
    let fenced = before.matches("```").count() % 2 == 1;
    let own_line = before.trim_end_matches([' ', '\t']).ends_with('\n')
        || after
            .trim_start_matches([' ', '\t'])
            .starts_with(['\n', '\r']);
    if thinking.is_empty() || fenced || !own_line || before.contains(OPEN) {
        return None;
    }
    Some((thinking, after.trim_start()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn split_all(pieces: &[&str]) -> (String, String, usize) {
        let mut inline = Inline::default();
        let (mut reply, mut thinking, mut closed) = (String::new(), String::new(), 0);
        let mut splits: Vec<Split> = pieces.iter().map(|piece| inline.push(piece)).collect();
        splits.push(inline.finish());
        for split in splits {
            reply.push_str(&split.reply);
            thinking.push_str(&split.thinking);
            closed += usize::from(split.closed);
        }
        (reply, thinking, closed)
    }

    #[test]
    fn thinking_at_the_start_of_a_reply_is_taken_out_however_the_pieces_fall() {
        let text = "\n<think>\n先看看文件，再回答。</think>\n\n答案是 42。";
        let expected = (
            "答案是 42。".to_owned(),
            "先看看文件，再回答。".to_owned(),
            1,
        );
        assert_eq!(split_all(&[text]), expected);
        // Every way of cutting it in two, and one character at a time.
        let cuts: Vec<usize> = (1..text.len())
            .filter(|&at| text.is_char_boundary(at))
            .collect();
        for at in cuts {
            assert_eq!(split_all(&[&text[..at], &text[at..]]), expected, "{at}");
        }
        let characters: Vec<String> = text.chars().map(String::from).collect();
        let characters: Vec<&str> = characters.iter().map(String::as_str).collect();
        assert_eq!(split_all(&characters), expected);
    }

    #[test]
    fn a_reply_without_the_tag_at_its_start_is_left_as_it_is() {
        for text in [
            "答案是 42。",
            "  indented",
            "<thinking>not the tag</thinking>",
            "<b>bold</b>",
            "Use <think> tags like this: <think>…</think>",
            "<",
            "<thi",
        ] {
            assert_eq!(split_all(&[text]), (text.to_owned(), String::new(), 0));
        }
        // A tag later in the reply is the model's text.
        let text = "Answer.\n<think>later</think>";
        assert_eq!(split_all(&[text]), (text.to_owned(), String::new(), 0));
    }

    #[test]
    fn a_reply_with_only_the_closing_tag_splits_when_it_ends() {
        assert_eq!(
            closed_only("先想一想。\n</think>\n\n答案是 42。"),
            Some(("先想一想。", "答案是 42。"))
        );
        // The tag may end the thinking's last line instead of starting its own.
        assert_eq!(
            closed_only("Let me check.</think>\n\nThe answer is 42."),
            Some(("Let me check.", "The answer is 42."))
        );
        for text in [
            "No tags here.",
            "</think> at the very start",
            "Write `<think>` and then </think> to close it.",
            "```xml\n</think>\n```",
            "Close it with `</think>`.\nThen reply.",
            "The closing tag is </think>",
        ] {
            assert_eq!(closed_only(text), None, "{text}");
        }
    }

    #[test]
    fn thinking_that_is_never_closed_stays_thinking() {
        assert_eq!(
            split_all(&["<think>still going", " and </thi"]),
            (String::new(), "still going and </thi".to_owned(), 0)
        );
        assert_eq!(
            split_all(&["<think>done</think>\n\n"]),
            (String::new(), "done".to_owned(), 1)
        );
    }
}
