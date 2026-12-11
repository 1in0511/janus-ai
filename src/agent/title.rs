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
    let mut settings = settings.clone();
    let model = settings.model.clone();
    // A title needs as little thinking as the model allows. Only a reply without any is
    // kept short: a model that must think would spend the limit before it answered.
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

#[cfg(test)]
mod tests;
