use crate::inference::native::model::Api;
use crate::inference::native::{
    model::ModelService as Settings,
    reasoning::{ReasoningEffort, ReasoningKind},
};
use serde_json::{Value, json};

/// Whether the model may think for minutes with nothing streamed: OpenAI's reasoning
/// models send nothing until they answer unless a summary is asked for, which needs a
/// verified organization.
pub(crate) fn thinks_quietly(settings: &Settings, api: Api) -> bool {
    let Some(profile) = super::profile(settings) else {
        return false;
    };
    matches!(
        profile.kind,
        ReasoningKind::OpenAi | ReasoningKind::OpenRouter
    ) && matches!(api, Api::Chat | Api::Responses)
        && profile.select(settings.reasoning.get(&settings.model).copied()) != ReasoningEffort::Off
}

/// Whether to ask for thinking between tool calls, which Anthropic's models that take a
/// thinking budget do only then. Other services may refuse what they do not know.
pub(crate) fn interleaves(settings: &Settings) -> bool {
    reqwest::Url::parse(&settings.base_url)
        .is_ok_and(|url| url.host_str() == Some("api.anthropic.com"))
        && super::profile(settings).is_some_and(|profile| {
            profile.kind == ReasoningKind::AnthropicBudget
                && profile.select(settings.reasoning.get(&settings.model).copied())
                    != ReasoningEffort::Off
        })
}

/// Whether the round in progress began with an answer that calls a tool without
/// beginning with Claude's thinking. The round starts after the last message from the
/// user that is more than tool results, and is one turn to Claude, whose thinking has to be
/// at its start: later answers of the round may call tools without thinking first.
fn unsigned_tool_round(body: &Value) -> bool {
    let Some(messages) = body["messages"].as_array() else {
        return false;
    };
    let start = messages
        .iter()
        .rposition(|message| {
            message["role"] == "user"
                && message["content"]
                    .as_array()
                    .is_none_or(|blocks| blocks.iter().any(|block| block["type"] != "tool_result"))
        })
        .map_or(0, |index| index + 1);
    messages[start..]
        .iter()
        .find(|message| message["role"] == "assistant")
        .is_some_and(|message| {
            let blocks = message["content"].as_array();
            let calls = blocks.is_some_and(|blocks| blocks.iter().any(|b| b["type"] == "tool_use"));
            let thought = blocks
                .and_then(|blocks| blocks.first())
                .is_some_and(|block| {
                    matches!(
                        block["type"].as_str(),
                        Some("thinking" | "redacted_thinking")
                    )
                });
            calls && !thought
        })
}

/// The output limit asked of one of Anthropic's models that can write long replies, where
/// none is set: its thinking counts toward it, and a reply that reaches it is cut off.
pub(crate) fn claude_output(settings: &Settings) -> Option<u32> {
    use ReasoningEffort::{Max, Xhigh};
    let most = settings.most_output?;
    let effort = super::profile(settings)
        .map(|profile| profile.select(settings.reasoning.get(&settings.model).copied()));
    Some(most.min(if matches!(effort, Some(Xhigh | Max)) {
        128_000
    } else {
        64_000
    }))
}

/// The room of the window to keep free for the answer with no limit set: what a request
/// asks for, as a service refuses input and an output limit that together exceed the
/// window. Anthropic's newer models do not, and are asked for more than this, which few
/// replies need.
pub(crate) fn requested_output(settings: &Settings) -> Option<u32> {
    use ReasoningKind::*;
    if settings.max_output_tokens.is_some() {
        return None;
    }
    let api = settings.api();
    if api != Api::Anthropic {
        return crate::inference::native::wire::default_output(settings, api);
    }
    let usual = settings
        .default_output
        .map(|tokens| tokens.min(super::ANTHROPIC_MAX_TOKENS));
    let thinking = super::profile(settings).and_then(|profile| {
        let effort = profile.select(settings.reasoning.get(&settings.model).copied());
        if effort == ReasoningEffort::Off {
            return None;
        }
        match profile.kind {
            AnthropicAdaptive | ThinkingEffort | EffortOnly => Some(super::ANTHROPIC_MAX_TOKENS),
            AnthropicBudget => Some(
                (profile.budget_tokens(effort, settings) + super::ANTHROPIC_REPLY_TOKENS)
                    .min(super::ANTHROPIC_MAX_TOKENS),
            ),
            _ => None,
        }
    });
    thinking.or(usual)
}

pub(crate) fn apply(settings: &Settings, api: Api, body: &mut Value) {
    use ReasoningKind::*;
    let Some(profile) = super::profile(settings) else {
        return;
    };
    let effort = profile.select(settings.reasoning.get(&settings.model).copied());
    // Claude with a thinking budget refuses a tool round whose answer does not begin
    // with its signed thinking, which a round written at another service lost.
    let off = effort == ReasoningEffort::Off
        || profile.kind == AnthropicBudget && api == Api::Anthropic && unsigned_tool_round(body);
    match profile.kind {
        OpenAi | OpenRouter => {
            if api == Api::Chat && profile.kind == OpenAi {
                body["reasoning_effort"] = json!(effort.value());
            } else {
                body["reasoning"] = json!({"effort":effort.value()});
                // OpenAI's reasoning models stream nothing while they think unless asked
                // for a summary of it. Only OpenAI's own address is asked, whose refusal
                // for an unverified organization Janus knows and resends without it; a
                // gateway may refuse the field in words of its own.
                if api == Api::Responses
                    && profile.kind == OpenAi
                    && settings.official_openai()
                    && effort != ReasoningEffort::Off
                {
                    body["reasoning"]["summary"] = json!("auto");
                }
            }
        }
        AnthropicAdaptive | AnthropicBudget if api == Api::Anthropic => {
            if off {
                body["thinking"] = json!({"type":"disabled"});
            } else if profile.kind == AnthropicAdaptive {
                body["thinking"] = json!({"type":"adaptive"});
                // From Claude Opus 4.7 on, thinking streams empty unless a summary of it
                // is asked for: nothing would show for minutes, and the stream would look
                // stalled.
                let model = settings.model.to_ascii_lowercase();
                if model.contains("claude-")
                    && !model.contains("opus-4-6")
                    && !model.contains("sonnet-4-6")
                {
                    body["thinking"]["display"] = json!("summarized");
                }
                if effort != ReasoningEffort::On {
                    body["output_config"] = json!({"effort":effort.value()});
                }
                // Thinking counts toward max_tokens, and the model decides how much it
                // thinks; without a limit set, it gets the room a budget would.
                make_room(settings, body, super::ANTHROPIC_MAX_TOKENS);
            } else {
                let budget = profile.budget_tokens(effort, settings);
                body["thinking"] = json!({"type":"enabled","budget_tokens":budget});
                // Thinking is part of max_tokens; without a limit set, leave the reply its
                // own room instead of what is left over from the budget.
                make_room(settings, body, budget + super::ANTHROPIC_REPLY_TOKENS);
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
        // In Anthropic's format other vendors read the level where Anthropic does, and
        // their thinking counts toward `max_tokens` too.
        EffortOnly | ThinkingEffort if api == Api::Anthropic => {
            if off || profile.kind == ThinkingEffort {
                body["thinking"] = json!({"type":if off {"disabled"} else {"enabled"}});
            }
            if !off {
                body["output_config"] = json!({"effort":graded(effort)});
                make_room(settings, body, super::ANTHROPIC_MAX_TOKENS);
            }
        }
        EffortOnly => body["reasoning_effort"] = json!(graded(effort)),
        ThinkingEffort | ThinkingToggle => {
            body["thinking"] = json!({"type":if off {"disabled"} else {"enabled"}});
            if profile.kind == ThinkingEffort && !off {
                body["reasoning_effort"] = json!(effort.value());
            }
            // GLM 4.5 to 4.7 on a server of one's own reads the switch in its chat
            // template; other models switched this way are sent only the field they read.
            if profile.kind == ThinkingToggle
                && template_kwargs(settings, api)
                && super::profiles::templated_glm(&settings.model.to_ascii_lowercase())
            {
                body["chat_template_kwargs"] = json!({"enable_thinking": !off});
            }
        }
        QwenEffort => {
            body["enable_thinking"] = json!(!off);
            if !off {
                body["reasoning_effort"] = json!(effort.value());
            }
        }
        QwenToggle => {
            body["enable_thinking"] = json!(!off);
            // A server of one's own takes it for the chat template, as vLLM, SGLang and
            // llama.cpp do; the field beside the messages is DashScope's, which a gateway
            // run on this computer may pass on to it.
            if template_kwargs(settings, api) {
                body["chat_template_kwargs"] = json!({"enable_thinking": !off});
            }
        }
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
    // Unless asked to keep it, these are not shown what they thought before the last
    // message from the user, and what the service has cached of the prompt is lost.
    if !off && api == Api::Chat {
        if settings.moonshot() && settings.names(&["kimi-k2.6", "kimi-k2.7"]) {
            if let Some(thinking) = body.get_mut("thinking") {
                thinking["keep"] = json!("all");
            }
        } else if settings.dashscope() && settings.names(&["qwen3.6", "qwen3.7", "kimi-k2.6"]) {
            body["preserve_thinking"] = json!(true);
        }
    }
}

/// Raises a request's output limit to `tokens` for the thinking that counts toward it,
/// unless it is the user's own or already what the model writes at most.
fn make_room(settings: &Settings, body: &mut Value, tokens: u32) {
    if settings.max_output_tokens.is_none() && settings.most_output.is_none() {
        body["max_tokens"] = json!(tokens.min(super::ANTHROPIC_MAX_TOKENS));
    }
}

/// The level as a word for a model that takes no "on": one stands for it, as LM Studio
/// takes any.
fn graded(effort: ReasoningEffort) -> &'static str {
    if effort == ReasoningEffort::On {
        ReasoningEffort::Medium.value()
    } else {
        effort.value()
    }
}

/// Whether the request goes to a server of one's own in OpenAI's format, as vLLM, SGLang
/// and llama.cpp take it, whose chat templates read `chat_template_kwargs`.
fn template_kwargs(settings: &Settings, api: Api) -> bool {
    matches!(api, Api::Chat | Api::Responses)
        && crate::inference::transport::self_hosted(&settings.base_url)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inference::native::model::{ApiProtocol, Provider};

    #[test]
    fn claude_thinks_on_only_where_its_signed_thinking_came_along() {
        let settings = Settings {
            provider: Provider::Anthropic,
            protocol: ApiProtocol::Anthropic,
            model: "claude-sonnet-4-5".into(),
            ..Default::default()
        };
        let round = |first: Value| {
            json!({"messages":[
                {"role":"user","content":[{"type":"text","text":"Fix it"}]},
                {"role":"assistant","content":[first,{"type":"tool_use","id":"t1","name":"read_file","input":{}}]},
                {"role":"user","content":[{"type":"tool_result","tool_use_id":"t1","content":"ok"}]}
            ]})
        };
        let mut signed =
            round(json!({"type":"thinking","thinking":"Look first.","signature":"sig"}));
        apply(&settings, Api::Anthropic, &mut signed);
        assert_eq!(signed["thinking"]["type"], "enabled");
        // Written at another service, the round lost its thinking.
        let mut stripped = round(json!({"type":"text","text":"Reading it."}));
        apply(&settings, Api::Anthropic, &mut stripped);
        assert_eq!(stripped["thinking"]["type"], "disabled");
        // Claude thinks only at the start of a round: its later calls come without.
        let mut later =
            round(json!({"type":"thinking","thinking":"Look first.","signature":"sig"}));
        later["messages"].as_array_mut().unwrap().extend([
            json!({"role":"assistant","content":[{"type":"tool_use","id":"t2","name":"read_file","input":{}}]}),
            json!({"role":"user","content":[{"type":"tool_result","tool_use_id":"t2","content":"ok"}]}),
        ]);
        apply(&settings, Api::Anthropic, &mut later);
        assert_eq!(later["thinking"]["type"], "enabled");
        // A new request from the user starts a round of its own.
        stripped["messages"]
            .as_array_mut()
            .unwrap()
            .push(json!({"role":"user","content":[{"type":"text","text":"Thanks"}]}));
        stripped.as_object_mut().unwrap().remove("thinking");
        apply(&settings, Api::Anthropic, &mut stripped);
        assert_eq!(stripped["thinking"]["type"], "enabled");
    }
}
