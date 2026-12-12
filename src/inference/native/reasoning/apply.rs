use crate::inference::native::model::Api;
use crate::inference::native::{
    model::ModelService as Settings,
    reasoning::{ReasoningEffort, ReasoningKind},
};
use serde_json::{Value, json};

pub(crate) fn apply(settings: &Settings, api: Api, body: &mut Value) {
    use ReasoningKind::*;
    let Some(profile) = super::profile(settings) else {
        return;
    };
    let effort = profile.select(settings.reasoning.get(&settings.model).copied());
    let off = effort == ReasoningEffort::Off;
    match profile.kind {
        OpenAi | OpenRouter => {
            if api == Api::Chat && profile.kind == OpenAi {
                body["reasoning_effort"] = json!(effort.value());
            } else {
                body["reasoning"] = json!({"effort":effort.value()});
            }
        }
        AnthropicAdaptive | AnthropicBudget if api == Api::Anthropic => {
            if off {
                body["thinking"] = json!({"type":"disabled"});
            } else if profile.kind == AnthropicAdaptive {
                body["thinking"] = json!({"type":"adaptive"});
                if effort != ReasoningEffort::On {
                    body["output_config"] = json!({"effort":effort.value()});
                }
                // Thinking counts toward max_tokens, and the model decides how much it
                // thinks; without a limit set, it gets the room a budget would.
                if settings.max_output_tokens.is_none() {
                    body["max_tokens"] = json!(super::ANTHROPIC_MAX_TOKENS);
                }
            } else {
                let budget = profile.budget_tokens(effort, settings);
                body["thinking"] = json!({"type":"enabled","budget_tokens":budget});
                // Thinking is part of max_tokens; without a limit set, leave the reply its
                // own room instead of what is left over from the budget.
                if settings.max_output_tokens.is_none() {
                    body["max_tokens"] = json!(
                        (budget + super::ANTHROPIC_REPLY_TOKENS).min(super::ANTHROPIC_MAX_TOKENS)
                    );
                }
            }
        }
        GeminiLevel | GeminiBudget if api == Api::Gemini => {
            if body.get("generationConfig").is_none() {
                body["generationConfig"] = json!({});
            }
            let mut config = json!({"includeThoughts":true});
            if profile.kind == GeminiBudget {
                config["thinkingBudget"] = json!(profile.budget_tokens(effort, settings));
            } else {
                config["thinkingLevel"] = json!(effort.value().to_ascii_uppercase());
            }
            body["generationConfig"]["thinkingConfig"] = config;
        }
        OpenRouterBudget => {
            body["reasoning"] = if off {
                json!({"enabled":false})
            } else {
                json!({"max_tokens":profile.budget_tokens(effort, settings)})
            }
        }
        EffortOnly => body["reasoning_effort"] = json!(effort.value()),
        ThinkingEffort | ThinkingToggle => {
            body["thinking"] = json!({"type":if off {"disabled"} else {"enabled"}});
            if profile.kind == ThinkingEffort && !off {
                body["reasoning_effort"] = json!(effort.value());
            }
        }
        QwenEffort => {
            body["enable_thinking"] = json!(!off);
            if !off {
                body["reasoning_effort"] = json!(effort.value());
            }
        }
        QwenToggle => body["enable_thinking"] = json!(!off),
        QwenBudget => {
            let model = settings.model.to_ascii_lowercase();
            if !model.contains("deepseek-r1")
                && !model.contains("glm-5.3")
                && !model.starts_with("kimi/")
                && !model.contains("-thinking")
                && !model.contains("-a95b")
                && !model.contains("qwen3.7-max-preview")
                && !model.contains("qwen3.7-max-2026-05-17")
            {
                body["enable_thinking"] = json!(!off);
            }
            if !off {
                body["thinking_budget"] = json!(profile.budget_tokens(effort, settings));
            }
        }
        OllamaLevel => body["think"] = json!(effort.value()),
        OllamaToggle => body["think"] = json!(!off),
        // A custom gateway may use OpenAI's wire format for a Claude/Gemini model.
        // Do not send a native-only control through an unrelated protocol.
        _ => {}
    }
}

pub(crate) fn validate(settings: &Settings) -> Result<(), String> {
    if let Some(profile) = super::profile(settings) {
        let effort = profile.select(settings.reasoning.get(&settings.model).copied());
        if profile.kind == ReasoningKind::AnthropicBudget
            && effort != ReasoningEffort::Off
            && settings
                .max_output_tokens
                .is_some_and(|tokens| tokens < 2048)
        {
            return Err(
                t!("此模型开启思考需要至少 2048 个输出 token，请调高输出上限或关闭思考", "Turning on thinking for this model needs at least 2048 output tokens; raise the output limit or turn thinking off").into(),
            );
        }
    }
    Ok(())
}
