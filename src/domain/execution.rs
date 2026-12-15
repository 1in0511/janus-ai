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
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Hash)]
pub(crate) struct Usage {
    pub input: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub cached: u64,
    pub output: u64,
}

impl Usage {
    /// Input and output together.
    pub(crate) fn total(&self) -> u64 {
        self.input.saturating_add(self.output)
    }
}

impl std::ops::AddAssign for Usage {
    // Counts come from services and backups; a wrong one must not wrap or panic.
    fn add_assign(&mut self, other: Self) {
        self.input = self.input.saturating_add(other.input);
        self.cached = self.cached.saturating_add(other.cached);
        self.output = self.output.saturating_add(other.output);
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

/// What model calls used in one month.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct MonthSpend {
    pub year: i64,
    pub month: i64,
    pub calls: usize,
    pub usage: Usage,
    /// What the calls of priced models cost.
    pub cost: f64,
    /// Some calls were to models without a known price.
    pub unpriced: bool,
    /// Each model's share, the most expensive first, then the most used.
    pub models: Vec<ModelSpend>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ModelSpend {
    pub model: String,
    pub calls: usize,
    pub usage: Usage,
    pub cost: Option<f64>,
}

/// What the model calls among `steps` used, month by month (UTC), newest first. A call
/// listed twice, as a chat and its branch both list the calls before the branch, counts
/// once.
pub(crate) fn monthly<'a>(
    steps: impl IntoIterator<Item = &'a Step>,
    price: impl Fn(&str) -> Option<crate::domain::model::Price>,
) -> Vec<MonthSpend> {
    let mut rates = std::collections::HashMap::new();
    let mut seen = std::collections::HashSet::new();
    let mut months: std::collections::BTreeMap<(i64, i64), Vec<ModelSpend>> = Default::default();
    for step in steps {
        let Some(used) = step.usage else {
            continue;
        };
        let model = step.model.as_deref().unwrap_or_default();
        if !seen.insert((step.started_at, step.id.as_str(), model, used)) {
            continue;
        }
        let rate = *rates.entry(model).or_insert_with(|| price(model));
        let (year, month, _) = super::date::civil((step.started_at / 1000 / 86_400) as i64);
        let models = months.entry((year, month)).or_default();
        let at = match models.iter().position(|entry| entry.model == model) {
            Some(at) => at,
            None => {
                models.push(ModelSpend {
                    model: model.into(),
                    calls: 0,
                    usage: Usage::default(),
                    cost: rate.map(|_| 0.),
                });
                models.len() - 1
            }
        };
        let entry = &mut models[at];
        entry.calls += 1;
        entry.usage += used;
        if let (Some(cost), Some(rate)) = (&mut entry.cost, rate) {
            *cost += rate.cost(&used);
        }
    }
    months
        .into_iter()
        .rev()
        .map(|((year, month), mut models)| {
            models.sort_by(|a, b| {
                b.cost
                    .unwrap_or(0.)
                    .total_cmp(&a.cost.unwrap_or(0.))
                    .then(b.usage.total().cmp(&a.usage.total()))
            });
            let mut usage = Usage::default();
            for model in &models {
                usage += model.usage;
            }
            MonthSpend {
                year,
                month,
                calls: models.iter().map(|model| model.calls).sum(),
                usage,
                cost: models.iter().filter_map(|model| model.cost).sum(),
                unpriced: models.iter().any(|model| model.cost.is_none()),
                models,
            }
        })
        .collect()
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
    /// It came from an imported file, whose file changes are shown but never undone:
    /// nothing shows they were made here, and undoing writes what they say.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub imported: bool,
    /// The workspace its file changes were made in, noted once the chat moved to
    /// another: they are undone only there, not written into a folder they never were.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<std::path::PathBuf>,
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
            imported: false,
            workspace: None,
            started_at: timestamp(),
            finished_at: None,
        }
    }

    pub(crate) fn finish(&mut self, status: StepStatus, detail: impl Into<String>) {
        // At the same moment, so thinking cut off by the end tells apart from thinking
        // that was over before the reply was stopped or failed.
        let now = timestamp();
        if self.kind == StepKind::Model && self.thinking_finished_at.is_none() {
            self.thinking_finished_at = Some(now);
        }
        self.status = status;
        self.detail = detail.into();
        self.finished_at = Some(now);
    }

    /// Whether the thinking ended before the step did, as when the reply that came
    /// after it was stopped. Steps saved before both were read at once may be a
    /// millisecond apart.
    pub(crate) fn thought_through(&self) -> bool {
        matches!(
            (self.thinking_finished_at, self.finished_at),
            (Some(thought), Some(finished)) if finished > thought + 1
        )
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::model::Price;

    #[test]
    fn usage_adds_up_by_month_and_model() {
        let step = |model: &str, at: &str, input, cached, output| {
            let mut step = Step::new("model".into(), StepKind::Model, "Model".into());
            step.model = (!model.is_empty()).then(|| model.to_owned());
            step.usage = Some(Usage {
                input,
                cached,
                output,
            });
            // Milliseconds at noon UTC on a day given as YYYY-MM-DD.
            let days = (0..30_000)
                .find(|&days| crate::domain::date::date(days) == at)
                .unwrap();
            step.started_at = (days as u64 * 86_400 + 43_200) * 1000;
            step
        };
        let mut tool = Step::new("tool".into(), StepKind::Tool, "Tool".into());
        tool.started_at = 0;
        let steps = [
            step("cheap", "2026-11-30", 1_000_000, 0, 0),
            step("dear", "2026-12-01", 1_000_000, 500_000, 100_000),
            step("cheap", "2026-12-12", 2_000_000, 0, 0),
            step("cheap", "2026-12-31", 0, 0, 1_000_000),
            step("unknown", "2026-12-05", 7, 0, 3),
            step("", "2026-12-05", 1, 0, 1),
            tool,
        ];
        let months = monthly(&steps, |model| match model {
            "cheap" => Some(Price {
                input: 1.,
                output: 2.,
                cache_read: None,
            }),
            "dear" => Some(Price {
                input: 10.,
                output: 20.,
                cache_read: Some(1.),
            }),
            _ => None,
        });
        assert_eq!(months.len(), 2);
        let december = &months[0];
        assert_eq!((december.year, december.month), (2026, 12));
        assert_eq!(december.calls, 5);
        assert_eq!(december.usage.input, 3_000_008);
        assert_eq!(december.usage.output, 1_100_004);
        assert!(december.unpriced);
        // dear: 5 + 0.5 + 2 = 7.5; cheap: 2 + 2 = 4.
        assert!((december.cost - 11.5).abs() < 1e-9);
        let names: Vec<_> = december.models.iter().map(|m| m.model.as_str()).collect();
        assert_eq!(names, ["dear", "cheap", "unknown", ""]);
        assert_eq!(december.models[1].calls, 2);
        assert_eq!(december.models[2].cost, None);
        let november = &months[1];
        assert_eq!((november.year, november.month), (2026, 11));
        assert!(!november.unpriced);
        assert!((november.cost - 1.).abs() < 1e-9);
        assert!(monthly(&[], |_| None).is_empty());
        // The same call listed twice, as a chat and its branch list it, counts once;
        // huge counts from a damaged backup stop at the largest number.
        let mut copy = steps[1].clone();
        copy.usage = steps[1].usage;
        let mut huge = step("dear", "2026-12-02", u64::MAX, 0, u64::MAX);
        huge.id = "other".into();
        let twice = monthly([&steps[1], &copy, &huge], |_| None);
        assert_eq!(twice[0].calls, 2);
        assert_eq!(twice[0].usage.input, u64::MAX);
        assert_eq!(twice[0].usage.total(), u64::MAX);
    }
}
