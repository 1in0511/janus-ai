use super::runtime::{Reply, Session};
use crate::domain::{Message, Settings, execution::StepUpdate};

pub(crate) async fn stream_chat(
    settings: &Settings,
    messages: &[Message],
    mut delta: impl FnMut(String),
    steps: impl FnMut(StepUpdate),
) -> Result<(), String> {
    // Without a workspace nothing is asked again once shown, so nothing is retracted.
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
