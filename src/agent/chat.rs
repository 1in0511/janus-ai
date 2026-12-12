use super::runtime::{Reply, Session};
use crate::domain::{Message, Settings, execution::StepUpdate};

pub(crate) async fn stream_chat(
    settings: &Settings,
    messages: &[Message],
    mut delta: impl FnMut(String),
    steps: impl FnMut(StepUpdate),
) -> Result<(), String> {
    // Only the streamed text is passed on: a chat without a workspace takes text back
    // only to settle a reply that differs at its end from what streamed, which tests
    // that need it check through the app.
    Session {
        settings,
        messages,
        workspace: None,
        tools: None,
        interaction: None,
    }
    .run(
        |reply| {
            if let Reply::Text(text) = reply {
                delta(text);
            }
        },
        steps,
        &janus::core::Cancellation::default(),
    )
    .await
}
