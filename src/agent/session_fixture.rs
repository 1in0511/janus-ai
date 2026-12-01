use super::{SessionTools, runtime::Session};
use crate::{
    domain::{Message, Settings, execution::StepUpdate},
    workspace::Workspace,
};

pub async fn run(
    settings: &Settings,
    messages: &[Message],
    workspace: &Workspace,
    delta: impl FnMut(String),
    steps: impl FnMut(StepUpdate),
) -> Result<(), String> {
    let tools = SessionTools::new(workspace.clone());
    Session {
        settings,
        messages,
        workspace: Some(workspace),
        tools: Some(&tools),
        interaction: None,
    }
    .run(delta, steps, &janus::core::Cancellation::default())
    .await
}
