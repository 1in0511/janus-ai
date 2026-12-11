use super::ModelService;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ReasoningEffort {
    Off,
    On,
    Minimal,
    #[default]
    Low,
    Medium,
    High,
    Xhigh,
    Max,
}

impl ReasoningEffort {
    pub(crate) fn value(self) -> &'static str {
        match self {
            Self::Off => "none",
            Self::On => "enabled",
            Self::Minimal => "minimal",
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::Xhigh => "xhigh",
            Self::Max => "max",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ReasoningKind {
    OpenAi,
    AnthropicAdaptive,
    AnthropicBudget,
    GeminiLevel,
    GeminiBudget,
    ThinkingToggle,
    ThinkingEffort,
    EffortOnly,
    QwenToggle,
    QwenEffort,
    QwenBudget,
    OpenRouter,
    OpenRouterBudget,
    OllamaLevel,
    OllamaToggle,
    Extension,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct ReasoningBudget {
    pub min: Option<u32>,
    pub max: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct ReasoningProfile {
    pub kind: ReasoningKind,
    pub levels: Vec<ReasoningEffort>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget: Option<ReasoningBudget>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub controls: std::collections::BTreeMap<ReasoningEffort, ReasoningControl>,
}

impl ReasoningProfile {
    pub(crate) fn for_service(service: &super::Settings) -> Option<Self> {
        crate::inference::provider_profile(service, None)
    }

    pub(crate) fn empty(kind: ReasoningKind) -> Self {
        Self {
            kind,
            levels: Vec::new(),
            budget: None,
            controls: Default::default(),
        }
    }

    pub(crate) fn selected(&self, service: &ModelService) -> ReasoningEffort {
        self.select(service.reasoning.get(&service.model).copied())
    }

    pub(crate) fn select(&self, requested: Option<ReasoningEffort>) -> ReasoningEffort {
        requested
            .filter(|effort| self.levels.contains(effort))
            .unwrap_or_else(|| {
                [ReasoningEffort::Low, ReasoningEffort::On]
                    .into_iter()
                    .find(|effort| self.levels.contains(effort))
                    .or_else(|| {
                        self.levels
                            .iter()
                            .copied()
                            .find(|effort| *effort != ReasoningEffort::Off)
                    })
                    .unwrap_or(ReasoningEffort::Off)
            })
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct ReasoningControl {
    pub field: String,
    pub value: String,
    pub label: String,
}
impl ReasoningProfile {
    pub(crate) fn display_label(&self, effort: ReasoningEffort, service: &ModelService) -> String {
        self.controls
            .get(&effort)
            .map(|c| c.label.clone())
            .unwrap_or_else(|| match effort {
                ReasoningEffort::Off => t!("关闭", "Off").into(),
                ReasoningEffort::On => t!("开启", "On").into(),
                _ => self.value_label(effort, service),
            })
    }
    pub(crate) fn field(&self, effort: ReasoningEffort) -> &str {
        self.controls
            .get(&effort)
            .map(|c| c.field.as_str())
            .unwrap_or("reasoning")
    }
    pub(crate) fn value_label(&self, effort: ReasoningEffort, _service: &ModelService) -> String {
        self.controls
            .get(&effort)
            .map(|c| c.value.clone())
            .unwrap_or_else(|| effort.value().into())
    }
}
