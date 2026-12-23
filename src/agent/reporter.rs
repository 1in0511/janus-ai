use crate::{
    domain::{
        changes::FileChange,
        execution::{Step, StepKind, StepStatus, StepUpdate},
    },
    inference::{ToolCall, Turn, TurnProgress},
};
use serde_json::Value;
use std::collections::HashMap;

pub(crate) struct Reporter<F> {
    emit: F,
    round: usize,
    model_id: String,
    model: Option<String>,
    steps: HashMap<String, Step>,
}

impl<F: FnMut(StepUpdate)> Reporter<F> {
    pub(crate) fn model_event(&mut self, round: usize, event: super::context::ModelEvent<'_>) {
        use janus::core::ModelEvent;
        match event {
            ModelEvent::AttemptStarted => self.model_started(round),
            ModelEvent::Progress(progress) => self.progress(progress),
            ModelEvent::AttemptFinished(result) => self.model_finished(result),
            ModelEvent::Text(_) => {}
        }
    }
    pub(crate) fn new(emit: F) -> Self {
        Self {
            emit,
            round: 0,
            model_id: String::new(),
            model: None,
            steps: HashMap::new(),
        }
    }

    /// Names the model on each model step, so a reply can show what answered it.
    pub(crate) fn with_model(mut self, model: &str) -> Self {
        let model = model.trim();
        self.model = (!model.is_empty()).then(|| model.to_owned());
        self
    }

    pub(crate) fn model_started(&mut self, round: usize) {
        self.round = round;
        // Each attempt at a round gets its own step, so a void attempt and its tool
        // previews never share ids with the one that completes.
        let base = format!("model:{round}");
        let mut id = base.clone();
        let mut attempt = 1;
        while self.steps.contains_key(&id) {
            id = if attempt == 1 {
                format!("{base}:retry")
            } else {
                format!("{base}:retry{attempt}")
            };
            attempt += 1;
        }
        self.model_id.clone_from(&id);
        let mut step = Step::new(
            id.clone(),
            StepKind::Model,
            tf!("第 {round} 轮 · 模型决策", "Round {round} · model decision"),
        );
        step.model.clone_from(&self.model);
        step.detail = t!("等待模型服务响应", "Waiting for the model service").into();
        (self.emit)(step.clone().into());
        self.steps.insert(id, step);
    }

    pub(crate) fn progress(&mut self, progress: TurnProgress) {
        if let TurnProgress::Reasoning(update) = progress {
            if let Some(step) = self.steps.get_mut(&self.model_id) {
                let title = tf!("第 {} 轮 · 思考过程", "Round {} · thinking", self.round);
                if step.title != title
                    || (step.thinking_active() && !is_thinking_detail(&step.detail))
                {
                    step.title = title;
                    if step.thinking_active() {
                        step.detail = t!("模型正在思考", "Model is thinking").into();
                    }
                    (self.emit)(step.clone().into());
                }
                (self.emit)(StepUpdate::Thinking {
                    id: step.id.clone(),
                    update,
                });
            }
            return;
        }
        if matches!(&progress, TurnProgress::ReasoningFinished) {
            if let Some(step) = self.steps.get_mut(&self.model_id) {
                if step.thinking_active() {
                    step.finish_thinking();
                    step.detail = t!(
                        "思考完成，等待模型继续输出",
                        "Thinking done, waiting for the model to continue"
                    )
                    .into();
                }
                (self.emit)(step.clone().into());
            }
            return;
        }
        if matches!(
            &progress,
            TurnProgress::Receiving | TurnProgress::ToolPreparing(_)
        ) && let Some(step) = self.steps.get_mut(&self.model_id)
        {
            step.finish_thinking();
        }
        if let TurnProgress::Restarting { attempt, delay } = progress {
            self.restart(attempt, delay);
            return;
        }
        if let TurnProgress::Retrying { attempt, delay } = progress {
            self.model_detail(&tf!(
                "连接暂时不可用，{:.1} 秒后重试（第 {attempt} 次）",
                "Connection unavailable, retrying in {:.1} s (attempt {attempt})",
                delay.as_secs_f32()
            ));
            return;
        }
        if let TurnProgress::ToolPreparing(call) = progress {
            self.model_detail(t!("模型正在生成工具调用", "Model is preparing a tool call"));
            let id = self.tool_id(&call);
            let step = self
                .steps
                .entry(id.clone())
                .or_insert_with(|| Step::new(id, StepKind::Tool, tool_title(&call)));
            step.title = tool_title(&call);
            step.display = Some(
                super::tools::catalog::behavior(&call.name)
                    .unwrap_or_default()
                    .display(&call.name, &call.arguments),
            );
            step.detail = t!("模型正在生成参数", "The model is generating parameters").into();
            step.arguments = call.arguments;
            (self.emit)(step.clone().into());
        } else {
            self.model_detail(match progress {
                TurnProgress::Requesting => {
                    if self.round > 1 {
                        t!(
                            "正在回传工具结果，等待模型继续决策",
                            "Sending tool results, waiting for the model to decide"
                        )
                    } else {
                        t!("正在请求模型", "Requesting the model")
                    }
                }
                TurnProgress::Connected => {
                    if self.round > 1 {
                        t!(
                            "工具结果已提交，等待模型继续输出",
                            "Tool results sent, waiting for the model to continue"
                        )
                    } else {
                        t!(
                            "服务已连接，等待模型输出",
                            "Service connected, waiting for the model"
                        )
                    }
                }
                TurnProgress::Receiving => {
                    t!("模型已响应，正在生成", "Model responded, generating")
                }
                TurnProgress::Thinking => t!("模型正在思考", "Model is thinking"),
                TurnProgress::Heartbeat => t!(
                    "服务心跳正常，等待模型继续输出",
                    "Service is alive, waiting for the model to continue"
                ),
                TurnProgress::Reasoning(_) => unreachable!(),
                TurnProgress::ReasoningFinished => unreachable!(),
                TurnProgress::ToolPreparing(_) => unreachable!(),
                TurnProgress::Retrying { .. } | TurnProgress::Restarting { .. } => {
                    unreachable!()
                }
            });
        }
    }

    /// The connection dropped mid-response: close this attempt and its unfinished tool
    /// previews (none of them ran), then open a fresh step for the next attempt.
    fn restart(&mut self, attempt: usize, delay: std::time::Duration) {
        self.calls_not_run(t!(
            "连接中断，本次调用未执行",
            "Connection lost, this call did not run"
        ));
        if let Some(step) = self.steps.get_mut(&self.model_id) {
            step.finish(
                StepStatus::Failed,
                t!(
                    "连接中断，已重新发起本轮",
                    "Connection lost, restarted this round"
                ),
            );
            (self.emit)(step.clone().into());
        }
        self.model_started(self.round);
        self.model_detail(&tf!(
            "连接中断，{:.1} 秒后重新发起本轮（第 {attempt} 次）",
            "Connection lost, restarting this round in {:.1} s (attempt {attempt})",
            delay.as_secs_f32()
        ));
    }

    /// Closes the tool calls the current model call announced that never ran, saying
    /// why. Left running, they would read as stopped by the user once the request ends.
    pub(crate) fn calls_not_run(&mut self, detail: &str) {
        self.close_previews(detail, None);
    }

    /// The calls of the round the request's round limit stopped, which did not run: so
    /// recorded, that a later request tells the model they did not run rather than that
    /// they may have been cut off after doing something.
    pub(crate) fn calls_past_the_limit(&mut self) {
        self.close_previews(
            t!(
                "已到本次请求的轮数上限，这次调用没有执行",
                "The request reached its round limit, so this call did not run"
            ),
            Some("The request reached its round limit before this call, so it did not run."),
        );
    }

    fn close_previews(&mut self, detail: &str, not_run: Option<&str>) {
        let prefix = format!("{}:", self.model_id.replacen("model:", "tool:", 1));
        for step in self.steps.values_mut() {
            let preview = step.id.strip_prefix(&prefix).is_some_and(|index| {
                !index.is_empty() && index.bytes().all(|b| b.is_ascii_digit())
            });
            if preview && step.status == StepStatus::Running {
                if let Some(not_run) = not_run {
                    step.output = serde_json::json!({ "not_run": not_run }).to_string();
                    step.result_confirmed = true;
                }
                step.finish(StepStatus::Failed, detail);
                (self.emit)(step.clone().into());
            }
        }
    }

    fn model_detail(&mut self, detail: &str) {
        if let Some(step) = self.steps.get_mut(&self.model_id) {
            step.detail = detail.into();
            (self.emit)(step.clone().into());
        }
    }

    pub(crate) fn model_finished(&mut self, result: Result<&Turn, &str>) {
        if result.is_err() {
            self.calls_not_run(t!(
                "模型调用失败，本次调用未执行",
                "The model call failed, this call did not run"
            ));
        }
        if let Some(step) = self.steps.get_mut(&self.model_id) {
            if let Ok(turn) = result {
                step.turn = Some(crate::domain::transcript::RecordedTurn {
                    origin: turn.origin.clone(),
                    text: turn.text.clone(),
                    calls: turn
                        .calls
                        .iter()
                        .map(|call| crate::domain::transcript::RecordedCall {
                            index: call.index,
                            id: call.id.clone(),
                            name: call.name.clone(),
                            arguments: call.arguments.clone(),
                        })
                        .collect(),
                    output: turn.output.clone(),
                    reasoning: turn.reasoning_content.clone(),
                    note: turn.note().map(str::to_owned),
                });
                step.reasoning_content = turn.reasoning_content.clone();
                step.thinking = turn.thinking.clone();
            }
            match result {
                Ok(turn) => {
                    let mut detail = if turn.calls.is_empty() {
                        t!("模型已完成回复", "Model finished replying").into()
                    } else {
                        let calls = turn.calls.len();
                        let tools = crate::i18n::count(calls, "tool", "tools");
                        tf!("模型决定调用 {calls} 个工具", "Model chose to call {tools}")
                    };
                    if let Some(usage) = turn.usage.summary() {
                        detail.push_str(" · ");
                        detail.push_str(&usage);
                    }
                    step.usage = turn.usage.recorded();
                    if let Some(reason) = &turn.finish_reason {
                        detail.push_str(t!(" · 结束原因：", " · finish reason: "));
                        detail.extend(reason.chars().take(80));
                    }
                    step.finish(StepStatus::Completed, detail);
                }
                Err(error) => step.finish(StepStatus::Failed, error),
            }
            (self.emit)(step.clone().into());
        }
    }

    fn tool_id(&self, call: &ToolCall) -> String {
        format!(
            "{}:{}",
            self.model_id.replacen("model:", "tool:", 1),
            call.index
        )
    }

    pub(crate) fn tool_started(&mut self, call: &ToolCall) {
        let id = self.tool_id(call);
        let step = self
            .steps
            .entry(id.clone())
            .or_insert_with(|| Step::new(id, StepKind::Tool, tool_title(call)));
        step.title = tool_title(call);
        step.display = Some(
            super::tools::catalog::behavior(&call.name)
                .unwrap_or_default()
                .display(&call.name, &call.arguments),
        );
        step.detail = t!("执行中", "Running").into();
        step.arguments = call.arguments.clone();
        (self.emit)(step.clone().into());
    }

    pub(crate) fn tool_finished(
        &mut self,
        call: &ToolCall,
        output: &str,
        change: Option<FileChange>,
    ) {
        let id = self.tool_id(call);
        if let Some(step) = self.steps.get_mut(&id) {
            step.output = output.into();
            step.result_confirmed = true;
            step.change = change;
            let result: Value = serde_json::from_str(output).unwrap_or(Value::Null);
            let behavior = super::tools::catalog::behavior(&call.name).unwrap_or_default();
            let note = if let Some(error) = result.get("error").and_then(Value::as_str) {
                step.finish(StepStatus::Failed, error);
                error
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .chars()
                    .take(200)
                    .collect()
            } else {
                step.finish(StepStatus::Completed, behavior.result_summary(&result));
                behavior.result_note(&result)
            };
            if let Some(display) = &mut step.display {
                display.note = note;
            }
            (self.emit)(step.clone().into());
        }
    }

    pub(crate) fn tool_output(&mut self, call: &ToolCall, output: &str) {
        let id = self.tool_id(call);
        if let Some(step) = self.steps.get_mut(&id) {
            step.output = output.into();
            step.detail = super::tools::catalog::behavior(&call.name)
                .map(|b| b.progress)
                .filter(|p| !p.is_empty())
                .unwrap_or_else(|| t!("正在接收工具输出", "Receiving tool output").into());
            (self.emit)(step.clone().into());
        }
    }

    pub(crate) fn tool_waiting(&mut self, call: &ToolCall) {
        let id = self.tool_id(call);
        if let Some(step) = self.steps.get_mut(&id) {
            step.detail = t!("等待你的回答", "Waiting for your answer").into();
            (self.emit)(step.clone().into());
        }
    }

    pub(crate) fn tool_completed(&mut self, call: &ToolCall, result: crate::workspace::ToolResult) {
        let id = self.tool_id(call);
        if let Some(step) = self.steps.get_mut(&id) {
            step.changes = result.additional_changes;
        }
        self.tool_finished(call, &result.output, result.change);
    }
}

/// The detail shown while the model thinks, as saved in either language.
fn is_thinking_detail(detail: &str) -> bool {
    detail == "模型正在思考" || detail == "Model is thinking"
}

fn tool_title(call: &ToolCall) -> String {
    if call.name.is_empty() {
        return t!("准备工具调用", "Preparing tool call").into();
    }
    let display = super::tools::catalog::behavior(&call.name)
        .unwrap_or_default()
        .display(&call.name, &call.arguments);
    if display.chip.is_empty() {
        display.label
    } else {
        format!(
            "{} · {}",
            display.label,
            display.chip.chars().take(70).collect::<String>()
        )
    }
}
