pub(crate) use crate::domain::settings::{
    ReasoningBudget, ReasoningEffort, ReasoningKind, ReasoningProfile,
};
use crate::inference::native::model::{Api, ModelService};
impl ReasoningEffort {
    /// The tokens a level stands for where a model takes a budget, as Google maps the
    /// levels of OpenAI's format to the budgets of its own models.
    pub(crate) fn budget(self) -> u32 {
        match self {
            Self::Off => 0,
            Self::Minimal => 512,
            Self::Low => 1024,
            Self::Medium => 8192,
            Self::High => 24_576,
            _ => 32_768,
        }
    }
}

/// The most `max_tokens` asked of a thinking model in Anthropic's format when the user set no
/// limit, unless it is known to write more: every model that takes a thinking budget
/// accepts this many. Of a longer limit, this much of the window is kept free.
pub(crate) const ANTHROPIC_MAX_TOKENS: u32 = 32_000;
/// Room kept for the reply and its tool calls beside a thinking budget.
pub(crate) const ANTHROPIC_REPLY_TOKENS: u32 = 8192;

pub(crate) mod apply;
mod catalog;
pub(crate) mod discovery;
mod profiles;
pub(crate) fn profile(service: &ModelService) -> Option<ReasoningProfile> {
    profiles::for_model(service, &service.model)
}
pub(crate) use catalog::{catalog, present};

impl ReasoningProfile {
    pub(crate) fn native_label(&self, effort: ReasoningEffort, service: &ModelService) -> String {
        match effort {
            ReasoningEffort::Off => t!("关闭", "Off").into(),
            ReasoningEffort::On => t!("开启", "On").into(),
            _ => self.native_value(effort, service),
        }
    }

    pub(crate) fn budget_tokens(&self, effort: ReasoningEffort, service: &ModelService) -> u32 {
        if effort == ReasoningEffort::Off {
            return 0;
        }
        let min = self
            .budget
            .as_ref()
            .and_then(|budget| budget.min)
            .unwrap_or(1024);
        let max = self
            .budget
            .as_ref()
            .and_then(|budget| budget.max)
            .unwrap_or(u32::MAX);
        let tokens = effort.budget().max(min).min(max.max(min));
        if self.kind == ReasoningKind::AnthropicBudget {
            // Thinking counts against max_tokens. A limit the user set leaves the reply its
            // room, or at least 1024 tokens where the limit is small; without one,
            // max_tokens grows to fit the budget.
            match service.max_output_tokens {
                Some(max) => tokens
                    .min(
                        max.saturating_sub(ANTHROPIC_REPLY_TOKENS)
                            .max(max.saturating_sub(1024).min(ANTHROPIC_REPLY_TOKENS)),
                    )
                    .max(1024),
                None => {
                    let most = service.most_output.unwrap_or(ANTHROPIC_MAX_TOKENS);
                    tokens
                        .min(most.saturating_sub(ANTHROPIC_REPLY_TOKENS))
                        .max(1024)
                }
            }
        } else {
            tokens
        }
    }

    pub(crate) fn native_field(
        &self,
        effort: ReasoningEffort,
        service: &ModelService,
    ) -> &'static str {
        use ReasoningKind::*;
        if effort == ReasoningEffort::Off {
            match self.kind {
                AnthropicAdaptive | AnthropicBudget | ThinkingEffort => return "thinking.type",
                QwenEffort | QwenBudget => return "enable_thinking",
                OpenRouterBudget => return "reasoning.enabled",
                _ => {}
            }
        }
        if effort == ReasoningEffort::On && self.kind == AnthropicAdaptive {
            return "thinking.type";
        }
        match self.kind {
            Extension => "reasoning",
            ThinkingEffort | EffortOnly if service.api() == Api::Anthropic => {
                "output_config.effort"
            }
            OpenAi | ThinkingEffort | EffortOnly | QwenEffort => "reasoning_effort",
            OpenRouter => "reasoning.effort",
            OpenRouterBudget => "reasoning.max_tokens",
            AnthropicAdaptive => "output_config.effort",
            AnthropicBudget => "thinking.budget_tokens",
            GeminiLevel => "thinkingLevel",
            GeminiBudget => "thinkingBudget",
            QwenBudget => "thinking_budget",
            ThinkingToggle => "thinking.type",
            QwenToggle => "enable_thinking",
            OllamaLevel | OllamaToggle => "think",
        }
    }

    pub(crate) fn native_value(&self, effort: ReasoningEffort, service: &ModelService) -> String {
        use ReasoningKind::*;
        if effort == ReasoningEffort::Off {
            match self.kind {
                AnthropicAdaptive | AnthropicBudget | ThinkingEffort => return "disabled".into(),
                QwenEffort | QwenBudget | OpenRouterBudget => return "false".into(),
                GeminiBudget => return "0".into(),
                _ => {}
            }
        }
        match self.kind {
            GeminiLevel => effort.value().to_ascii_uppercase(),
            AnthropicAdaptive if effort == ReasoningEffort::On => "adaptive".into(),
            AnthropicBudget | GeminiBudget | QwenBudget | OpenRouterBudget
                if effort != ReasoningEffort::Off =>
            {
                self.budget_tokens(effort, service).to_string()
            }
            OllamaToggle | QwenToggle => (effort != ReasoningEffort::Off).to_string(),
            EffortOnly if effort == ReasoningEffort::On => ReasoningEffort::Medium.value().into(),
            ThinkingToggle => if effort == ReasoningEffort::Off {
                "disabled"
            } else {
                "enabled"
            }
            .into(),
            _ => effort.value().into(),
        }
    }
}
