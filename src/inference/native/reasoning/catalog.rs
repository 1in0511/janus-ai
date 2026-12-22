use crate::inference::native::{
    model::{Api, ModelService, Provider},
    reasoning::{ReasoningBudget, ReasoningEffort, ReasoningKind, ReasoningProfile},
};
use serde_json::Value;
pub(crate) fn catalog(settings: &ModelService, model: &Value) -> Option<ReasoningProfile> {
    use ReasoningEffort::*;
    use ReasoningKind::*;
    if model["reasoning"] == false {
        return Some(ReasoningProfile::empty(OpenAi));
    }
    let options = model["reasoning_options"].as_array()?;
    let effort = options
        .iter()
        .find(|option| option["type"] == "effort")
        .and_then(|option| option["values"].as_array());
    let toggle = options.iter().any(|option| option["type"] == "toggle");
    let budget = options
        .iter()
        .find(|option| option["type"] == "budget_tokens");
    let fallback = super::profile(settings);
    let api = settings.api();
    let kind = match api {
        Api::Anthropic => {
            if effort.is_some() {
                AnthropicAdaptive
            } else {
                AnthropicBudget
            }
        }
        Api::Gemini => {
            if effort.is_some() {
                GeminiLevel
            } else {
                GeminiBudget
            }
        }
        Api::Chat | Api::Responses if settings.provider == Provider::OpenRouter => {
            if effort.is_some() {
                OpenRouter
            } else if budget.is_some() {
                OpenRouterBudget
            } else {
                return None;
            }
        }
        _ if settings.provider == Provider::Qwen || settings.base_url.contains("dashscope.") => {
            if effort.is_some() {
                QwenEffort
            } else if budget.is_some() {
                QwenBudget
            } else {
                QwenToggle
            }
        }
        _ => fallback?.kind,
    };
    let mut levels = if let Some(efforts) = effort {
        [Off, Minimal, Low, Medium, High, Xhigh, Max]
            .into_iter()
            .filter(|level| efforts.iter().any(|value| value == level.value()))
            .collect::<Vec<_>>()
    } else if budget.is_some() {
        vec![Low, Medium, High]
    } else if toggle {
        vec![Off, On]
    } else {
        Vec::new()
    };
    if toggle && !levels.contains(&Off) {
        levels.insert(0, Off);
    }
    Some(ReasoningProfile {
        kind,
        levels,
        controls: Default::default(),
        default: None,
        budget: budget.map(|budget| ReasoningBudget {
            min: budget["min"].as_u64().and_then(|v| u32::try_from(v).ok()),
            max: budget["max"].as_u64().and_then(|v| u32::try_from(v).ok()),
        }),
    })
}

pub(crate) fn present(mut profile: ReasoningProfile, service: &ModelService) -> ReasoningProfile {
    profile.controls = profile
        .levels
        .iter()
        .map(|&effort| {
            (
                effort,
                crate::domain::settings::ReasoningControl {
                    field: profile.native_field(effort).into(),
                    value: profile.native_value(effort, service),
                    label: profile.native_label(effort, service),
                },
            )
        })
        .collect();
    profile
}
