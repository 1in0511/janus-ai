use super::{Emit, Event, jobs::run_request};
use crate::domain::{
    Message, Role, Settings,
    settings::{ReasoningKind, ReasoningProfile},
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
    let mut settings = settings.clone();
    // A title needs no thinking, and a long one is cut short anyway.
    settings.max_output_tokens = Some(256);
    let model = settings.model.clone();
    settings
        .reasoning_profiles
        .insert(model, ReasoningProfile::empty(ReasoningKind::OpenAi));
    let messages = [
        Message::text(Role::System, PROMPT),
        Message::text(
            Role::User,
            format!("User:\n{question}\n\nAssistant:\n{answer}"),
        ),
    ];
    let turn = crate::inference::request_turn(
        &settings,
        || crate::inference::request_body(&settings, &messages),
        |_| {},
        |_| {},
    )
    .await?;
    crate::domain::tidy_title(&turn.text).ok_or_else(|| "empty title".to_owned())
}

#[cfg(test)]
mod tests;
