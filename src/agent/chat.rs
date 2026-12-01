use super::runtime::Session;
use crate::domain::{Message, Settings, execution::StepUpdate};

pub(crate) async fn stream_chat(
    settings: &Settings,
    messages: &[Message],
    delta: impl FnMut(String),
    steps: impl FnMut(StepUpdate),
) -> Result<(), String> {
    Session {
        settings,
        messages,
        workspace: None,
        tools: None,
        interaction: None,
    }
    .run(delta, steps, &janus::core::Cancellation::default())
    .await
}
