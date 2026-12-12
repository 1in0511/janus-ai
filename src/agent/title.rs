use super::{Emit, Event, jobs::run_request};
use crate::domain::{
    Message, Role, Settings,
    settings::{ReasoningEffort, ReasoningProfile},
};
use std::thread;

const PROMPT: &str = "Name this conversation for a list of chats. Reply with the title only: \
at most eight words, or about fifteen characters in Chinese or Japanese, in the language \
the user wrote in. No quotes, no full stop.";

/// Asks the model that answered for a short title for a chat's first exchange. Nothing
/// is reported when it fails: the chat keeps the title its first message gave it.
pub(crate) fn spawn_title(
    settings: Settings,
    chat: u64,
    expected: String,
    exchange: (String, String),
    emit: Emit,
) {
    thread::spawn(move || {
        if let Ok(title) = run_request(title(&settings, &exchange.0, &exchange.1)) {
            emit(Event::Titled {
                chat,
                expected,
                question: exchange.0,
                title,
            });
        }
    });
}

pub(crate) async fn title(
    settings: &Settings,
    question: &str,
    answer: &str,
) -> Result<String, String> {
    let settings = quick(settings);
    let messages = [
        Message::text(Role::System, PROMPT),
        Message::text(
            Role::User,
            format!("User:\n{question}\n\nAssistant:\n{answer}"),
        ),
    ];
    let turn = crate::inference::request_once(&settings, || {
        crate::inference::request_body(&settings, &messages)
    })
    .await?;
    crate::domain::tidy_title(&turn.text).ok_or_else(|| "empty title".to_owned())
}

const QUERY_PROMPT: &str = "Turn the user's latest message into one web search query. Use the \
earlier conversation to make clear what the message refers to, such as names, products and \
versions. Write the query in the language most likely to find the answer, usually the \
message's own. Reply with the query only, in at most twelve words: no quotes, no explanation.";

/// Asks the model for a web search query for `message`, read in the light of the
/// `conversation` before it, so a follow-up such as "does it run on Linux?" searches
/// for what "it" is.
pub(crate) async fn search_query(
    settings: &Settings,
    conversation: &str,
    message: &str,
) -> Result<String, String> {
    let settings = quick(settings);
    let messages = [
        Message::text(Role::System, QUERY_PROMPT),
        Message::text(
            Role::User,
            format!(
                "Today's date: {}.\n\nConversation so far:\n{conversation}\n\nLatest message:\n{message}",
                crate::domain::date::today()
            ),
        ),
    ];
    let turn = crate::inference::request_once(&settings, || {
        crate::inference::request_body(&settings, &messages)
    })
    .await?;
    tidy_query(&turn.text).ok_or_else(|| "empty query".to_owned())
}

/// The query in a model's answer, without thinking, labels or quotes.
fn tidy_query(text: &str) -> Option<String> {
    let text = text
        .rfind("</think>")
        .map_or(text, |end| &text[end + "</think>".len()..]);
    let line = text.lines().map(str::trim).find(|line| !line.is_empty())?;
    let decorated = |c: char| c.is_whitespace() || "\"'`*#“”‘’「」『』".contains(c);
    let mut line = line.trim_matches(decorated);
    for label in [
        "search query:",
        "query:",
        "搜索词：",
        "搜索词:",
        "查询：",
        "查询:",
    ] {
        if line.len() >= label.len()
            && line.is_char_boundary(label.len())
            && line[..label.len()].eq_ignore_ascii_case(label)
        {
            line = line[label.len()..].trim_matches(decorated);
        }
    }
    let query = line.split_whitespace().collect::<Vec<_>>().join(" ");
    (!query.is_empty() && query.chars().count() <= 200).then_some(query)
}

/// Settings for a short side request: as little thinking as the model allows. Only a
/// reply without any is kept short, since a model that must think would spend the
/// limit before it answered.
fn quick(settings: &Settings) -> Settings {
    let mut settings = settings.clone();
    let model = settings.model.clone();
    if let Some(profile) = ReasoningProfile::for_service(&settings) {
        if profile.levels.contains(&ReasoningEffort::Off) {
            settings.reasoning.insert(model, ReasoningEffort::Off);
            settings.max_output_tokens = Some(
                settings
                    .max_output_tokens
                    .map_or(256, |limit| limit.min(256)),
            );
        } else if let Some(lowest) = profile.levels.iter().min() {
            settings.reasoning.insert(model, *lowest);
        }
    }
    settings
}

#[cfg(test)]
mod tests;
