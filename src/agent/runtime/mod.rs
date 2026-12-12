//! Request dispatch: a tool loop when a workspace is granted, a plain reply otherwise.
mod agent_loop;
mod connectors;

use super::{SessionTools, reporter::Reporter, tools::Interaction};
use crate::{
    domain::{Settings, execution::StepUpdate},
    workspace::Workspace,
};
use janus::core::{Cancellation, ModelEvent};

/// What a request adds to the reply being written.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Reply {
    Text(String),
    /// Takes back the last this many bytes: what an abandoned attempt at a round said
    /// before the round was asked again, or a reply refused after it was shown.
    Retract(usize),
}

pub(super) struct Session<'a> {
    pub messages: &'a [crate::domain::Message],
    pub settings: &'a Settings,
    pub workspace: Option<&'a Workspace>,
    pub tools: Option<&'a SessionTools>,
    pub interaction: Option<&'a Interaction>,
}

impl Session<'_> {
    pub(super) async fn run(
        self,
        mut reply: impl FnMut(Reply),
        steps: impl FnMut(StepUpdate),
        cancel: &Cancellation,
    ) -> Result<(), String> {
        // A workspace grants its tools; a chat without one gets only its MCP servers'.
        let tools = self
            .tools
            .filter(|tools| tools.connectors_only() == self.workspace.is_none());
        if let Some(tools) = tools {
            tools.set_disabled(&self.settings.disabled_tool_groups);
            tools.set_mcp(&self.settings.mcp_servers);
            tools.set_approval(self.settings.approval);
            tools.set_images(self.settings.model_takes_images(&self.settings.model));
            tokio::select! {
                biased;
                _ = cancel.cancelled() => return Ok(()),
                result = tools.prepare() => result?,
            }
        }
        let connectors =
            tools.filter(|tools| tools.connectors_only() && !tools.definitions().is_empty());
        let messages =
            super::context::prepare_messages(self.settings, self.messages, self.workspace, tools)?;
        let mut reporter = Reporter::new(steps).with_model(&self.settings.model);
        crate::trace::event(
            || serde_json::json!({"event":"runtime_start","workspace_granted":self.workspace.is_some(),"connectors":connectors.is_some()}),
        );
        let work = async {
            if let Some(tools) = tools.filter(|_| self.workspace.is_some()) {
                return agent_loop::run(
                    self.settings,
                    &messages,
                    self.messages,
                    tools,
                    self.interaction,
                    &mut reporter,
                    &mut reply,
                )
                .await;
            }
            let messages = super::context::fit(self.settings, messages);
            if let Some(tools) = connectors {
                return connectors::run(
                    self.settings,
                    messages,
                    tools,
                    self.interaction,
                    &mut reporter,
                    &mut reply,
                )
                .await;
            }
            let mut context = super::context::Context::new(messages, self.interaction);
            let mut report = |event: super::context::ModelEvent<'_>| match event {
                ModelEvent::Text(text) => reply(Reply::Text(text)),
                event => reporter.model_event(1, event),
            };
            let turn = context.turn(self.settings, &mut report).await?;
            if !turn.calls.is_empty() {
                return Err(t!(
                    "未选择工作区，不能调用本地工具",
                    "No workspace selected, so local tools cannot be used"
                )
                .into());
            }
            Ok(())
        };
        tokio::select! {
            biased;
            _ = cancel.cancelled() => {
                if let Some(tools) = tools { tools.terminals().stop_all(); }
                Ok(())
            }
            result = work => {
                crate::trace::event(||serde_json::json!({"event":"runtime_finish","success":result.is_ok()}));
                result
            },
        }
    }
}
