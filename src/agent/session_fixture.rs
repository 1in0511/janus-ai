use super::{
    SessionTools,
    runtime::{Reply, Session},
};
use crate::{
    domain::{Message, Settings, execution::StepUpdate},
    workspace::Workspace,
};

pub async fn run(
    settings: &Settings,
    messages: &[Message],
    workspace: &Workspace,
    mut delta: impl FnMut(String),
    steps: impl FnMut(StepUpdate),
) -> Result<(), String> {
    let tools = SessionTools::new(workspace.clone());
    // The reply as the chat would hold it once the request ends, retractions applied.
    let mut text = String::new();
    let result = Session {
        settings,
        messages,
        workspace: Some(workspace),
        tools: Some(&tools),
        interaction: None,
    }
    .run(
        |reply| apply(&mut text, reply),
        steps,
        &janus::core::Cancellation::default(),
    )
    .await;
    if !text.is_empty() {
        delta(text);
    }
    result
}

pub(crate) fn apply(text: &mut String, reply: Reply) {
    match reply {
        Reply::Text(more) => text.push_str(&more),
        Reply::Retract(bytes) => text.truncate(text.len().saturating_sub(bytes)),
    }
}
