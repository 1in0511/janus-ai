//! What a model call was sent, in sizes: what the context panel shows.
use serde::{Deserialize, Serialize};

/// What a part of a frame holds, in the order the parts are sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Content {
    /// The descriptions of the tools.
    Tools,
    /// The system text: Janus's, the user's instructions, the folder's rules.
    Instructions,
    /// Requests and replies before the current one, as text or as a list.
    Earlier,
    /// Older tool calls, one line each.
    Lines,
    /// Older tool calls shown in full once more.
    Picked,
    /// What the user asked now.
    Request,
    /// The latest tool calls, in full.
    Steps,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Part {
    pub content: Content,
    /// About as many as the model counts.
    pub tokens: u64,
    /// How many requests, calls or tools it holds.
    pub count: usize,
}

/// One frame, as far as it can be told without repeating what it says.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Frame {
    /// Which model call of the request it was sent with, from 1.
    pub round: usize,
    /// In the order they are sent; those that hold nothing are left out.
    pub parts: Vec<Part>,
}

impl Frame {
    pub(crate) fn new(round: usize, parts: impl IntoIterator<Item = Part>) -> Self {
        Self {
            round,
            parts: parts.into_iter().filter(|part| part.tokens > 0).collect(),
        }
    }

    pub(crate) fn tokens(&self) -> u64 {
        self.parts.iter().map(|part| part.tokens).sum()
    }

    /// How many calls are only a line, and how many are there in full.
    pub(crate) fn calls(&self) -> (usize, usize) {
        let count = |contents: &[Content]| {
            self.parts
                .iter()
                .filter(|part| contents.contains(&part.content))
                .map(|part| part.count)
                .sum()
        };
        (
            count(&[Content::Lines]),
            count(&[Content::Picked, Content::Steps]),
        )
    }
}
