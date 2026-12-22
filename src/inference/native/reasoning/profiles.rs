use super::{ReasoningEffort, ReasoningKind, ReasoningProfile};
use crate::inference::native::model::{Api, ApiProtocol, ModelService, Provider};

/// GLM 4.5 to 4.7, whose chat templates read `enable_thinking`, as a server of one's own
/// is told it beside Zhipu's `thinking`. `model` is in lower case.
pub(super) fn templated_glm(model: &str) -> bool {
    ["glm-4.5", "glm-4.6", "glm-4.7"]
        .iter()
        .any(|name| model.contains(name))
}

/// The level a model's vendor starts agent work at, by the model's name: the one its
/// guides or its own agent use, or else what the service does unasked. `model` is in
/// lower case.
fn recommended(model: &str) -> Option<ReasoningEffort> {
    use ReasoningEffort::*;
    let name = model.replace('.', "-");
    let any = |parts: &[&str]| parts.iter().any(|part| name.contains(part));
    let effort = if any(&["claude-"]) {
        if any(&["opus-4-7", "opus-4-8"]) {
            Xhigh
        } else if any(&[
            "sonnet-4-6",
            "sonnet-5-5",
            "sonnet-5-6",
            "opus-5-5",
            "opus-5-6",
            "haiku-5-5",
        ]) {
            Medium
        } else {
            High
        }
    } else if any(&["gemini-"]) {
        if any(&["flash-lite", "-image"]) {
            return None;
        } else if any(&[
            "gemini-3-5",
            "gemini-3-6",
            "gemini-3-7",
            "gemini-3-8",
            "gemini-4-argon",
            "gemini-4-carbon",
        ]) {
            Medium
        } else {
            High
        }
    } else if any(&["glm-5-", "minimax-m3-1", "minimax-m4"]) {
        Max
    } else if model.contains("qwen3.8") {
        Xhigh
    } else if any(&[
        "deepseek",
        "kimi-k3",
        "qwen",
        "grok-4-5",
        "grok-4-6",
        "grok-4-7",
        "mistral-",
        "gpt-5-pro",
        "gpt-5-2-pro",
        "gpt-5-4-pro",
        "gpt-5-5-pro",
    ]) {
        High
    } else if any(&["gpt-5", "gpt-6", "gpt-oss", "o1", "o3", "o4"]) {
        Medium
    } else {
        return None;
    };
    Some(effort)
}

pub(super) fn for_model(service: &ModelService, name: &str) -> Option<ReasoningProfile> {
    let mut profile = offered(service, name)?;
    profile.default = recommended(&name.to_ascii_lowercase()).or(profile.default);
    // In Anthropic's format DashScope reads Anthropic's own fields, and says of its latest
    // models alone that they take a level there.
    if service.api() == Api::Anthropic {
        profile.kind = match profile.kind {
            ReasoningKind::QwenToggle => ReasoningKind::ThinkingToggle,
            ReasoningKind::QwenEffort if name.contains("qwen4") => ReasoningKind::ThinkingEffort,
            ReasoningKind::QwenEffort | ReasoningKind::QwenBudget => ReasoningKind::AnthropicBudget,
            kind => kind,
        };
    }
    Some(profile)
}

fn offered(service: &ModelService, name: &str) -> Option<ReasoningProfile> {
    use ReasoningEffort::*;
    use ReasoningKind::*;
    let model = name.to_ascii_lowercase();
    let profile = |kind, levels: &[ReasoningEffort]| {
        Some(ReasoningProfile {
            kind,
            levels: levels.to_vec(),
            budget: None,
            controls: Default::default(),
            default: None,
        })
    };
    if let Some(profile) = service
        .reasoning_profiles
        .get(name)
        .filter(|profile| profile.kind != Extension)
    {
        let mut profile = profile.clone();
        let mut unique = Vec::new();
        profile.levels.retain(|level| {
            if unique.contains(level) {
                false
            } else {
                unique.push(*level);
                true
            }
        });
        return (!profile.levels.is_empty()).then_some(profile);
    }
    let protocol = service.protocol();
    let anthropic = protocol == ApiProtocol::Anthropic
        || protocol == ApiProtocol::Auto
            && (service.base_url.contains("api.anthropic.com")
                || crate::inference::native::model::anthropic_address(&service.base_url));
    let gemini = protocol == ApiProtocol::Gemini
        || protocol == ApiProtocol::Auto
            && service
                .base_url
                .contains("generativelanguage.googleapis.com");
    if service.provider == Provider::OpenRouter {
        return None;
    }
    if service.provider == Provider::Ollama || protocol == ApiProtocol::Ollama {
        return if model.contains("gpt-oss") {
            profile(OllamaLevel, &[Low, Medium, High])
        } else if ["qwen3", "deepseek-r1", "deepseek-v4"]
            .iter()
            .any(|name| model.contains(name))
            // Qwen3 Coder and the 2507 Instruct models do not think, and Ollama refuses
            // a request that asks them to either way.
            && !["coder", "instruct", "embedding"]
                .iter()
                .any(|name| model.contains(name))
        {
            profile(OllamaToggle, &[Off, On])
        } else {
            None
        };
    }
    // Hosted copies can expose different controls from the original vendor.
    // DashScope documents enable_thinking/thinking_budget for these models.
    let dashscope = service.dashscope();
    // A server of one's own, such as vLLM, SGLang or llama.cpp, turns the thinking of
    // Qwen3 and GLM 4.5 to 4.7 on or off through their chat templates' `enable_thinking`,
    // and takes no budget or level. Qwen3's 2507 Instruct models never think and its
    // Thinking models always do. GLM keeps Zhipu's `thinking` beside it, for a gateway
    // on this computer or network that passes requests on to Zhipu.
    if !dashscope
        && matches!(service.api(), Api::Chat | Api::Responses)
        && crate::inference::transport::self_hosted(&service.base_url)
    {
        if model.contains("qwen3") || model.contains("qwen4") {
            let fixed = [
                "instruct",
                "thinking",
                "coder",
                "embedding",
                "reranker",
                "omni",
            ]
            .iter()
            .any(|name| model.contains(name));
            return if fixed {
                None
            } else {
                profile(QwenToggle, &[Off, On])
            };
        }
        if templated_glm(&model) {
            return profile(ThinkingToggle, &[Off, On]);
        }
    }
    if dashscope {
        if model.contains("kimi-k3") {
            return if model.starts_with("kimi/") {
                None
            } else {
                profile(QwenToggle, &[Off, On])
            };
        }
        if model.contains("deepseek-v4")
            || model.starts_with("qwen-plus")
            || model.starts_with("qwen-flash")
        {
            return profile(QwenBudget, &[Off, Low, Medium, High]);
        }
        if model.contains("deepseek-r1") {
            return profile(QwenBudget, &[Low, Medium, High]);
        }
        if model.contains("glm-5.3") || model.contains("glm-5.4") {
            return profile(EffortOnly, &[Low, High, Max]);
        }
        if model.contains("kimi-k2.5") || model.contains("kimi-k2.6") || model.contains("glm-5") {
            return profile(QwenToggle, &[Off, On]);
        }
        // These take a level, and refuse a budget beside it. A level left out here counts
        // as another: high as xhigh for 3.8, and medium as high for 4.
        if !model.contains("omni") && !model.contains("-a95b") {
            if model.contains("qwen3.8") {
                return profile(QwenEffort, &[Off, Low, Medium, Xhigh]);
            }
            if model.contains("qwen4") {
                return profile(QwenEffort, &[Off, Low, High, Xhigh]);
            }
        }
    }
    if model.contains("gemini-") {
        if !gemini {
            return None;
        }
        return if model.contains("gemini-2.5") {
            // 2.5's drawing model does not think, so it gets no thinking settings.
            if model.contains("-image") {
                None
            } else if model.contains("-pro") {
                profile(GeminiBudget, &[Low, Medium, High])
            } else {
                profile(GeminiBudget, &[Off, Low, Medium, High])
            }
        } else if model.contains("gemini-3-pro") {
            profile(GeminiLevel, &[Low, High])
        } else if model.contains("gemini-4-hydrogen") {
            profile(GeminiLevel, &[Low, Medium, High, Xhigh])
        } else if model.contains("3.1-flash-lite-image") {
            profile(GeminiLevel, &[Minimal, High])
        } else if model.contains("gemini-3-flash")
            || model.contains("gemini-3.1-flash")
            || model.contains("gemini-3.5-flash")
            || model.contains("gemini-3.6-flash")
        {
            profile(GeminiLevel, &[Minimal, Low, Medium, High])
        } else if model.contains("gemini-3.1-pro")
            || model.contains("gemini-3.8-flash")
            || model.contains("gemini-4-carbon")
            || model.contains("gemini-4-argon")
        {
            profile(GeminiLevel, &[Low, Medium, High])
        } else {
            None
        };
    }
    if model.contains("claude-") {
        if !anthropic {
            return None;
        }
        return if model.contains("opus-4-6") || model.contains("sonnet-4-6") {
            profile(AnthropicAdaptive, &[Off, Low, Medium, High, Max])
        } else if [
            "opus-4-7",
            "opus-4-8",
            "opus-5",
            "sonnet-5",
            "haiku-5-5",
            "fable-5",
            "mythos-5",
        ]
        .iter()
        .any(|name| model.contains(name))
        {
            profile(AnthropicAdaptive, &[Low, Medium, High, Xhigh, Max])
        } else if ["3-7", "3.7", "-4", "4-"]
            .iter()
            .any(|name| model.contains(name))
        {
            profile(AnthropicBudget, &[Off, Low, Medium, High])
        } else {
            None
        };
    }
    if model.contains("minimax-m3.1") || model.contains("minimax-m4") {
        return profile(
            if anthropic {
                AnthropicAdaptive
            } else {
                EffortOnly
            },
            &[Low, Medium, High, Xhigh, Max],
        );
    }
    if model.contains("minimax-m3") && anthropic {
        return profile(AnthropicAdaptive, &[Off, On]);
    }
    if model.contains("deepseek-v4") || model == "deepseek-flash" || model == "deepseek-pro" {
        return profile(ThinkingEffort, &[Off, Low, High, Max]);
    }
    if model.contains("deepseek-v3.2") || model == "deepseek-chat" {
        return profile(ThinkingToggle, &[Off, On]);
    }
    if model.contains("kimi-k3") {
        return profile(EffortOnly, &[Low, High, Max]);
    }
    if model.contains("kimi-k2.5") || model.contains("kimi-k2.6") {
        return profile(ThinkingToggle, &[Off, On]);
    }
    // It always thinks, and refuses to be asked not to.
    if model.contains("kimi-k2.7") && service.moonshot() {
        return profile(ThinkingToggle, &[On]);
    }
    if model.contains("glm-5.3") || model.contains("glm-5.4") {
        return profile(EffortOnly, &[Low, High, Max]);
    }
    if model.contains("glm-5.2") {
        return profile(ThinkingEffort, &[Off, High, Max]);
    }
    if ["glm-5", "glm-4.7", "glm-4.6", "doubao-seed"]
        .iter()
        .any(|name| model.contains(name))
    {
        return profile(ThinkingToggle, &[Off, On]);
    }
    if model.contains("qwen3") || model.contains("qwen4") {
        if model.contains("-instruct") || model.contains("qwen3.8-omni") {
            return None;
        }
        return if model.contains("-thinking")
            || model.contains("-a95b")
            || model.contains("qwen3.7-max-preview")
            || model.contains("qwen3.7-max-2026-05-17")
        {
            profile(QwenBudget, &[Low, Medium, High])
        } else if model.contains("omni") || model.contains("vl") {
            profile(QwenToggle, &[Off, On])
        } else {
            profile(QwenBudget, &[Off, Low, Medium, High])
        };
    }
    if model.contains("grok-4.7") || model.contains("grok-4.6") {
        return profile(OpenAi, &[Low, Medium, High, Xhigh]);
    }
    if model.contains("grok-4.5") {
        return profile(OpenAi, &[Low, Medium, High]);
    }
    if model.contains("mistral-small-2603") || model.contains("mistral-medium-3-5") {
        return profile(EffortOnly, &[Off, High]);
    }
    if model.contains("mistral-large-4") {
        return profile(EffortOnly, &[Low, Medium, High]);
    }
    if model.contains("gpt-5-chat") || model.contains("o1-mini") || model.contains("o1-preview") {
        return None;
    }
    if model.contains("gpt-5-pro") {
        return profile(OpenAi, &[High]);
    }
    if ["gpt-5.2-pro", "gpt-5.4-pro", "gpt-5.5-pro"]
        .iter()
        .any(|name| model.contains(name))
    {
        return profile(OpenAi, &[Medium, High, Xhigh]);
    }
    if model.contains("gpt-5")
        || model.contains("gpt-6")
        || model.contains("gpt-oss")
        || model.contains("o3")
        || model.contains("o4")
        || model.contains("o1")
    {
        return if ["gpt-5.6", "gpt-6-sol", "gpt-6-luna", "gpt-6.1-terra"]
            .iter()
            .any(|name| model.contains(name))
        {
            profile(OpenAi, &[Off, Low, Medium, High, Xhigh, Max])
        } else if model.contains("gpt-6") {
            profile(OpenAi, &[Low, Medium, High, Xhigh, Max])
        } else if model.contains("gpt-5.2")
            || model.contains("gpt-5.3")
            || model.contains("gpt-5.4")
            || model.contains("gpt-5.5")
        {
            profile(OpenAi, &[Off, Low, Medium, High, Xhigh])
        } else if model.contains("gpt-5.1") {
            profile(OpenAi, &[Off, Low, Medium, High])
        } else if model.contains("gpt-5") {
            profile(OpenAi, &[Minimal, Low, Medium, High])
        } else {
            profile(OpenAi, &[Low, Medium, High])
        };
    }
    None
}
