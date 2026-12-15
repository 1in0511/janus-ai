use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Question {
    pub id: String,
    pub question: String,
    #[serde(default)]
    pub options: Vec<String>,
    #[serde(default)]
    pub multiple: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct QuestionPrompt {
    pub questions: Vec<Question>,
    /// Janus asking to run a tool call, never the model: one question whose options are
    /// allow, allow for the rest of the request, and decline.
    #[serde(skip)]
    pub approval: bool,
}

/// The longest written answer, in characters as the answer field counts them.
pub(crate) const MAX_ANSWER_CHARS: usize = 16_000;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct Answer {
    pub id: String,
    pub selected: Vec<String>,
    pub text: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct QuestionReply {
    pub answers: Vec<Answer>,
    pub skipped: bool,
}

impl QuestionPrompt {
    pub(crate) fn validate(&self) -> Result<(), String> {
        if self.questions.is_empty() || self.questions.len() > 4 {
            return Err(t!(
                "每次需要提出 1 到 4 个问题",
                "Ask 1 to 4 questions at a time"
            )
            .into());
        }
        let mut ids = HashSet::new();
        for q in &self.questions {
            if q.id.trim().is_empty()
                || q.id.len() > 100
                || !ids.insert(&q.id)
                || q.question.trim().is_empty()
                || q.question.len() > 4000
                || q.options.len() > 6
                || q.options
                    .iter()
                    .any(|s| s.trim().is_empty() || s.len() > 1000)
                || q.options.iter().collect::<HashSet<_>>().len() != q.options.len()
            {
                return Err(t!(
                    "问题、选项或唯一 id 不符合要求",
                    "A question, option, or unique ID is invalid"
                )
                .into());
            }
        }
        Ok(())
    }

    pub(crate) fn validate_reply(&self, reply: &QuestionReply) -> Result<(), String> {
        if reply.skipped {
            return Ok(());
        }
        if reply.answers.len() != self.questions.len() {
            return Err(t!("请回答所有问题", "Answer all the questions").into());
        }
        let mut ids = HashSet::new();
        for answer in &reply.answers {
            let q = self.questions.iter().find(|q| q.id == answer.id).ok_or(t!(
                "回答对应的问题不存在",
                "The question for this answer doesn't exist"
            ))?;
            if !ids.insert(&answer.id)
                || (!q.multiple && answer.selected.len() > 1)
                || answer.selected.iter().any(|s| !q.options.contains(s))
                || answer.selected.iter().collect::<HashSet<_>>().len() != answer.selected.len()
                || answer.text.chars().count() > MAX_ANSWER_CHARS
                || (answer.selected.is_empty() && answer.text.trim().is_empty())
            {
                return Err(t!(
                    "请选择选项或填写回答",
                    "Choose an option or write an answer"
                )
                .into());
            }
        }
        Ok(())
    }
}
