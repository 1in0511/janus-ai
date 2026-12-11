use super::changes::FileChange;
use serde::{Deserialize, Serialize};
use std::time::{SystemTime, UNIX_EPOCH};

pub(crate) fn timestamp() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Hash)]
#[serde(rename_all = "snake_case")]
pub(crate) enum StepKind {
    Model,
    Tool,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Hash)]
#[serde(rename_all = "snake_case")]
pub(crate) enum StepStatus {
    Running,
    Completed,
    Failed,
    Stopped,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct TextUpdate {
    pub offset: usize,
    pub text: String,
}

impl TextUpdate {
    pub(crate) fn apply(self, target: &mut String) -> bool {
        if !target.is_char_boundary(self.offset) {
            return false;
        }
        if self.offset == 0 {
            *target = self.text;
        } else {
            target.truncate(self.offset);
            target.push_str(&self.text);
        }
        true
    }
}

#[derive(Debug)]
pub(crate) enum StepUpdate {
    Snapshot(Box<Step>),
    Thinking { id: String, update: TextUpdate },
}

impl From<Step> for StepUpdate {
    fn from(step: Step) -> Self {
        Self::Snapshot(Box::new(step))
    }
}

impl StepUpdate {
    #[cfg(test)]
    pub fn record(self, snapshots: &mut Vec<Step>) {
        let id = match &self {
            Self::Snapshot(step) => &step.id,
            Self::Thinking { id, .. } => id,
        };
        let mut latest = snapshots
            .iter()
            .rev()
            .find(|step| &step.id == id)
            .cloned()
            .into_iter()
            .collect();
        if let Some(index) = self.apply(&mut latest) {
            snapshots.push(latest.swap_remove(index));
        }
    }

    pub(crate) fn apply(self, steps: &mut Vec<Step>) -> Option<usize> {
        match self {
            Self::Snapshot(mut step) => {
                if let Some(index) = steps.iter().position(|old| old.id == step.id) {
                    let previous = &mut steps[index];
                    step.text_offset = previous.text_offset;
                    if step.kind == StepKind::Model && step.thinking.is_empty() {
                        step.thinking = std::mem::take(&mut previous.thinking);
                    }
                    *previous = *step;
                    Some(index)
                } else {
                    steps.push(*step);
                    Some(steps.len() - 1)
                }
            }
            Self::Thinking { id, update } => {
                let index = steps.iter().position(|step| step.id == id)?;
                update.apply(&mut steps[index].thinking).then_some(index)
            }
        }
    }
}

/// Tokens a model call used. `input` includes the `cached` part read from the
/// provider's prompt cache; `output` includes thinking.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize, Hash)]
pub(crate) struct Usage {
    pub input: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub cached: u64,
    pub output: u64,
}

impl std::ops::AddAssign for Usage {
    fn add_assign(&mut self, other: Self) {
        self.input += other.input;
        self.cached += other.cached;
        self.output += other.output;
    }
}

/// The tokens `steps` used, and what they cost when `price` knows the price of every
/// model involved; `None` when no step reported any usage.
pub(crate) fn spend<'a>(
    steps: impl IntoIterator<Item = &'a Step>,
    price: impl Fn(&str) -> Option<crate::domain::model::Price>,
) -> Option<(Usage, Option<f64>)> {
    let mut total = Usage::default();
    let mut cost = Some(0.);
    let mut any = false;
    for step in steps {
        let Some(used) = step.usage else {
            continue;
        };
        any = true;
        total += used;
        let rate = step.model.as_deref().and_then(&price);
        cost = cost.zip(rate).map(|(cost, rate)| cost + rate.cost(&used));
    }
    any.then_some((total, cost))
}

fn is_zero(value: &u64) -> bool {
    *value == 0
}

#[derive(Clone, Debug, Serialize, Deserialize, Hash)]
pub(crate) struct Step {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub result_confirmed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn: Option<super::transcript::RecordedTurn>,
    pub id: String,
    pub kind: StepKind,
    /// The model that answered, on model steps.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// The tokens a model step used, as the service reported them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<Usage>,
    pub title: String,
    pub status: StepStatus,
    pub detail: String,
    pub arguments: String,
    pub output: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display: Option<crate::domain::tool::ToolDisplay>,
    /// Byte position in the assistant message when this action first appeared.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_offset: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_content: Option<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub thinking: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking_finished_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub change: Option<FileChange>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub changes: Vec<FileChange>,
    pub started_at: u64,
    pub finished_at: Option<u64>,
}

impl Step {
    pub(crate) fn new(id: String, kind: StepKind, title: String) -> Self {
        Self {
            result_confirmed: false,
            turn: None,
            id,
            kind,
            model: None,
            usage: None,
            title,
            status: StepStatus::Running,
            detail: String::new(),
            arguments: String::new(),
            output: String::new(),
            display: None,
            text_offset: None,
            reasoning_content: None,
            thinking: String::new(),
            thinking_finished_at: None,
            change: None,
            changes: Vec::new(),
            started_at: timestamp(),
            finished_at: None,
        }
    }

    pub(crate) fn finish(&mut self, status: StepStatus, detail: impl Into<String>) {
        self.finish_thinking();
        self.status = status;
        self.detail = detail.into();
        self.finished_at = Some(timestamp());
    }

    pub(crate) fn elapsed_ms(&self) -> u64 {
        self.finished_at
            .unwrap_or_else(timestamp)
            .saturating_sub(self.started_at)
    }

    pub(crate) fn finish_thinking(&mut self) {
        if self.kind == StepKind::Model && self.thinking_finished_at.is_none() {
            self.thinking_finished_at = Some(timestamp());
        }
    }

    pub(crate) fn thinking_active(&self) -> bool {
        self.status == StepStatus::Running && self.thinking_finished_at.is_none()
    }

    pub(crate) fn thinking_elapsed_ms(&self) -> u64 {
        self.thinking_finished_at
            .or(self.finished_at)
            .unwrap_or_else(timestamp)
            .saturating_sub(self.started_at)
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Trace {
    pub message: usize,
    pub request: u64,
    pub steps: Vec<Step>,
}
