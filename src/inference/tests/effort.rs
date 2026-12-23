use super::*;
use crate::domain::settings::{
    ModelService, Provider, ReasoningEffort as Effort, ReasoningKind, ReasoningProfile,
};
use crate::inference::Api;

fn configured(provider: Provider, model: &str, effort: Effort) -> Settings {
    let mut settings = Settings {
        connection: ModelService {
            provider,
            model: model.into(),
            ..Default::default()
        },
        ..Default::default()
    };
    settings.reasoning.insert(model.into(), effort);
    settings
}

#[test]
fn reasoning_parameters_follow_the_provider_and_model_not_a_universal_field() {
    let cases = [
        (
            Provider::OpenAi,
            "gpt-5.4",
            Effort::Xhigh,
            Api::Responses,
            "/reasoning/effort",
            json!("xhigh"),
        ),
        (
            Provider::OpenAi,
            "o3",
            Effort::Low,
            Api::Chat,
            "/reasoning_effort",
            json!("low"),
        ),
        (
            Provider::Anthropic,
            "claude-sonnet-4-6",
            Effort::High,
            Api::Anthropic,
            "/output_config/effort",
            json!("high"),
        ),
        (
            Provider::Anthropic,
            "claude-sonnet-4-5",
            Effort::Medium,
            Api::Anthropic,
            "/thinking/budget_tokens",
            json!(8192),
        ),
        (
            Provider::Gemini,
            "gemini-3-pro-preview",
            Effort::Low,
            Api::Gemini,
            "/generationConfig/thinkingConfig/thinkingLevel",
            json!("LOW"),
        ),
        (
            Provider::Gemini,
            "gemini-2.5-flash",
            Effort::Off,
            Api::Gemini,
            "/generationConfig/thinkingConfig/thinkingBudget",
            json!(0),
        ),
        (
            Provider::DeepSeek,
            "deepseek-v4.1-flash-1017",
            Effort::Max,
            Api::Chat,
            "/reasoning_effort",
            json!("max"),
        ),
        (
            Provider::Qwen,
            "deepseek-v4.1-flash-1017",
            Effort::High,
            Api::Chat,
            "/thinking_budget",
            json!(24_576),
        ),
        (
            Provider::Qwen,
            "qwen3.8-max",
            Effort::Off,
            Api::Chat,
            "/enable_thinking",
            json!(false),
        ),
        (
            Provider::Moonshot,
            "kimi-k3.1-pro",
            Effort::Max,
            Api::Chat,
            "/reasoning_effort",
            json!("max"),
        ),
        (
            Provider::MiniMax,
            "MiniMax-M3.1-Flash",
            Effort::Xhigh,
            Api::Anthropic,
            "/output_config/effort",
            json!("xhigh"),
        ),
        (
            Provider::Zai,
            "glm-5.3",
            Effort::Low,
            Api::Chat,
            "/reasoning_effort",
            json!("low"),
        ),
        (
            Provider::Ollama,
            "gpt-oss:20b",
            Effort::Medium,
            Api::Ollama,
            "/think",
            json!("medium"),
        ),
        (
            Provider::Ollama,
            "qwen3:8b",
            Effort::Off,
            Api::Ollama,
            "/think",
            json!(false),
        ),
    ];
    for (provider, model, effort, api, path, expected) in cases {
        let settings = configured(provider, model, effort);
        let body = request_body(&settings, &[], api);
        assert_eq!(body.pointer(path), Some(&expected), "{provider:?} {model}");
        if matches!(model, "kimi-k3.1-pro" | "glm-5.3") {
            assert!(body.get("thinking").is_none());
        }
    }
}

#[test]
fn other_vendors_models_are_told_how_to_think_in_claude_s_format_where_claude_is() {
    let body = |base_url: &str, model: &str, effort| {
        let mut settings = configured(Provider::OpenAi, model, effort);
        settings.base_url = base_url.into();
        assert_eq!(support::wire_api(&settings), Api::Anthropic, "{base_url}");
        let field = ReasoningProfile::for_service(&settings)
            .unwrap()
            .field(effort)
            .to_owned();
        (request_body(&settings, &[], Api::Anthropic), field)
    };
    for (base_url, model, effort, thinking, level) in [
        (
            "https://api.deepseek.com/anthropic",
            "deepseek-v4-pro",
            Effort::Max,
            Some("enabled"),
            Some("max"),
        ),
        (
            "https://api.deepseek.com/anthropic",
            "deepseek-v4-pro",
            Effort::Off,
            Some("disabled"),
            None,
        ),
        (
            "https://api.moonshot.ai/anthropic",
            "kimi-k3",
            Effort::Low,
            None,
            Some("low"),
        ),
        (
            "https://api.z.ai/api/anthropic",
            "glm-5.3",
            Effort::High,
            None,
            Some("high"),
        ),
    ] {
        let (body, field) = body(base_url, model, effort);
        assert_eq!(body["thinking"]["type"].as_str(), thinking, "{body}");
        assert_eq!(body["output_config"]["effort"].as_str(), level, "{body}");
        assert!(body.get("reasoning_effort").is_none(), "{body}");
        // The menu names the field that is sent.
        let named = if level.is_some() {
            "output_config.effort"
        } else {
            "thinking.type"
        };
        assert_eq!(field, named, "{model}");
        // Thinking counts toward the limit, which would cut the reply off at 8192.
        assert_eq!(body["max_tokens"] == 32_000, level.is_some(), "{body}");
    }
    // DashScope takes a budget there as Anthropic does, not its own fields.
    let dashscope = "https://dashscope.aliyuncs.com/apps/anthropic";
    for (effort, thinking) in [(Effort::Low, "enabled"), (Effort::Off, "disabled")] {
        let (body, _) = body(dashscope, "qwen3.7-plus", effort);
        assert_eq!(body["thinking"]["type"], thinking, "{body}");
        assert_eq!(
            body["thinking"]["budget_tokens"].as_u64(),
            (effort != Effort::Off).then_some(1024),
            "{body}"
        );
        for field in ["enable_thinking", "thinking_budget"] {
            assert!(body.get(field).is_none(), "{body}");
        }
    }
}

#[test]
fn openai_is_asked_for_a_summary_of_the_thinking_until_it_refuses_one() {
    let mut settings = configured(Provider::OpenAi, "gpt-5.4", Effort::High);
    settings.connection.base_url = Provider::OpenAi.base_url().into();
    // A key of its own: what a service refused is remembered by service, model and key.
    settings.connection.api_key = "summary-fixture-key".into();
    let body = crate::inference::protocol::request_body(&settings, &[]);
    let wire = |settings: &Settings| {
        let mut codec = crate::inference::codec::Codec::new(settings).unwrap();
        codec.use_test_api(Api::Responses);
        codec
    };
    let mut codec = wire(&settings);
    let asked = codec.request(&settings, &body).unwrap().body;
    assert_eq!(asked["reasoning"]["summary"], "auto", "{asked}");
    // Not on Chat Completions, which has no summaries, and not at another address,
    // which may refuse the field.
    assert!(
        request_body(&settings, &[], Api::Chat)["reasoning"]
            .get("summary")
            .is_none()
    );
    let mut gateway = settings.clone();
    gateway.connection.base_url = "https://gateway.example/v1".into();
    let elsewhere = request_body(&gateway, &[], Api::Responses);
    assert_eq!(elsewhere["reasoning"]["effort"], "high");
    assert!(
        elsewhere["reasoning"].get("summary").is_none(),
        "{elsewhere}"
    );
    // Refused for an organization that is not verified: resent without it, and not
    // asked for again with this model and key.
    let resent = codec
        .retry(
            &settings,
            &body,
            400,
            "Your organization must be verified to generate reasoning summaries. Please go to: https://platform.openai.com/settings/organization/general and click on Verify Organization.",
        )
        .unwrap()
        .expect("resent");
    assert!(
        resent.body["reasoning"].get("summary").is_none(),
        "{}",
        resent.body
    );
    assert_eq!(resent.body["reasoning"]["effort"], "high");
    // Kept once the request without it is answered.
    codec.remember();
    let later = wire(&settings).request(&settings, &body).unwrap().body;
    assert!(later["reasoning"].get("summary").is_none(), "{later}");
    assert_eq!(later["stream"], true);
}

#[test]
fn unsupported_levels_and_custom_wire_formats_do_not_emit_invalid_controls() {
    let settings = configured(Provider::Gemini, "gemini-3-pro-preview", Effort::Medium);
    assert_eq!(
        request_body(&settings, &[], Api::Gemini)
            .pointer("/generationConfig/thinkingConfig/thinkingLevel"),
        Some(&json!("HIGH"))
    );
    // A compatible gateway serving a Claude model over Chat Completions.
    let mut settings = configured(Provider::OpenAi, "claude-sonnet-4-6", Effort::High);
    settings.base_url = "https://gateway.example/v1".into();
    set_protocol(&mut settings, Api::Chat);
    assert!(ReasoningProfile::for_service(&settings).is_none());
    assert!(
        request_body(&settings, &[], Api::Chat)
            .get("thinking")
            .is_none()
    );
    let mut settings = configured(Provider::Anthropic, "claude-sonnet-4-5", Effort::High);
    settings.max_output_tokens = Some(512);
    assert!(crate::inference::prepare_attachments(&settings, &mut []).is_err());
    // Ollama refuses `think` for Qwen3 models that do not think.
    for model in ["qwen3-coder:30b", "qwen3:30b-a3b-instruct-2507-q4_K_M"] {
        let settings = configured(Provider::Ollama, model, Effort::On);
        assert!(
            ReasoningProfile::for_service(&settings).is_none(),
            "{model}"
        );
        assert!(
            request_body(&settings, &[], Api::Ollama)
                .get("think")
                .is_none(),
            "{model}"
        );
    }
}

#[test]
fn an_ollama_model_is_told_to_think_as_ollama_says_it_does() {
    let profile = |kind, levels: &[Effort]| ReasoningProfile {
        kind,
        levels: levels.to_vec(),
        budget: None,
        controls: Default::default(),
        default: None,
    };
    // Ollama says this Qwen3 does not think, whatever its name suggests.
    let mut settings = configured(Provider::Ollama, "qwen3:8b-custom", Effort::On);
    let model = settings.model.clone();
    settings
        .reasoning_profiles
        .insert(model, profile(ReasoningKind::OllamaToggle, &[]));
    assert!(ReasoningProfile::for_service(&settings).is_none());
    assert!(
        request_body(&settings, &[], Api::Ollama)
            .get("think")
            .is_none()
    );
    // And that this model, which no name rule knows, does.
    let mut settings = configured(Provider::Ollama, "magistral:24b", Effort::Off);
    assert!(ReasoningProfile::for_service(&settings).is_none());
    let model = settings.model.clone();
    settings.reasoning_profiles.insert(
        model,
        profile(ReasoningKind::OllamaToggle, &[Effort::Off, Effort::On]),
    );
    assert_eq!(
        request_body(&settings, &[], Api::Ollama)["think"],
        json!(false)
    );
    let mut settings = configured(Provider::Ollama, "helper:20b", Effort::High);
    let model = settings.model.clone();
    settings.reasoning_profiles.insert(
        model,
        profile(
            ReasoningKind::OllamaLevel,
            &[Effort::Low, Effort::Medium, Effort::High],
        ),
    );
    assert_eq!(
        request_body(&settings, &[], Api::Ollama)["think"],
        json!("high")
    );
}

#[test]
fn a_server_of_ones_own_turns_thinking_on_or_off_through_the_chat_template() {
    // vLLM, SGLang and llama.cpp on the local network or this computer.
    for (address, model, effort, on) in [
        (
            "http://192.168.1.20:8000/v1",
            "Qwen/Qwen3-8B",
            Effort::Off,
            false,
        ),
        (
            "http://localhost:30000/v1",
            "Qwen/Qwen3-30B-A3B",
            Effort::On,
            true,
        ),
        (
            "http://gpu-box:8080/v1",
            "zai-org/GLM-4.5-Air",
            Effort::Off,
            false,
        ),
        ("http://192.168.1.5:3000/v1", "glm-4.6", Effort::On, true),
    ] {
        let mut settings = configured(Provider::OpenAi, model, effort);
        settings.base_url = address.into();
        let profile = ReasoningProfile::for_service(&settings).unwrap();
        assert_eq!(profile.levels, [Effort::Off, Effort::On], "{model}");
        let body = request_body(&settings, &[], Api::Chat);
        assert_eq!(
            body["chat_template_kwargs"]["enable_thinking"], on,
            "{model}: {body}"
        );
        if model.to_ascii_lowercase().contains("glm") {
            // A gateway on this network may pass the request on to Zhipu.
            assert_eq!(
                body["thinking"]["type"],
                if on { "enabled" } else { "disabled" },
                "{body}"
            );
        } else {
            // And one on this computer on to DashScope.
            assert_eq!(body["enable_thinking"], on, "{body}");
        }
    }
    // Other models switched by `thinking` on a gateway here are sent only that field,
    // which their own services read.
    for model in ["deepseek-chat", "doubao-seed-1.6", "kimi-k2.5"] {
        let mut settings = configured(Provider::OpenAi, model, Effort::Off);
        settings.base_url = "http://10.0.0.5:3000/v1".into();
        let body = request_body(&settings, &[], Api::Chat);
        assert_eq!(body["thinking"]["type"], "disabled", "{model}: {body}");
        assert!(
            body.get("chat_template_kwargs").is_none(),
            "{model}: {body}"
        );
    }
    // A server of one's own in Anthropic's format reads no chat template switch.
    let mut settings = configured(Provider::Anthropic, "glm-4.6", Effort::Off);
    settings.base_url = "http://localhost:4000/v1".into();
    let body = request_body(&settings, &[], Api::Anthropic);
    assert!(body.get("chat_template_kwargs").is_none(), "{body}");
    // Models that cannot be switched get no setting.
    for model in [
        "Qwen/Qwen3-30B-A3B-Instruct-2507",
        "Qwen/Qwen3-235B-A22B-Thinking-2507",
        "Qwen/Qwen3-Coder-30B-A3B-Instruct",
    ] {
        let mut settings = configured(Provider::OpenAi, model, Effort::On);
        settings.base_url = "http://127.0.0.1:8000/v1".into();
        assert!(
            ReasoningProfile::for_service(&settings).is_none(),
            "{model}"
        );
    }
    // A hosted service keeps its own controls.
    let mut settings = configured(Provider::OpenAi, "Qwen/Qwen3-8B", Effort::Off);
    settings.base_url = "https://api.siliconflow.cn/v1".into();
    let body = request_body(&settings, &[], Api::Chat);
    assert!(body.get("chat_template_kwargs").is_none(), "{body}");
    assert_eq!(body["enable_thinking"], false, "{body}");
}

#[test]
fn lm_studio_is_told_to_think_in_the_one_form_it_honours() {
    for (levels, effort, sent) in [
        (&[Effort::Off, Effort::On][..], Effort::On, "medium"),
        (&[Effort::Off, Effort::On], Effort::Off, "none"),
        (
            &[Effort::Low, Effort::Medium, Effort::High],
            Effort::High,
            "high",
        ),
    ] {
        let mut settings = configured(Provider::OpenAi, "google/gemma-4-26b-a4b", effort);
        settings.base_url = "http://127.0.0.1:1234/v1".into();
        let model = settings.model.clone();
        settings.reasoning_profiles.insert(
            model,
            ReasoningProfile {
                kind: ReasoningKind::EffortOnly,
                levels: levels.to_vec(),
                budget: None,
                controls: Default::default(),
                default: None,
            },
        );
        let body = request_body(&settings, &[], Api::Chat);
        assert_eq!(body["reasoning_effort"], sent, "{body}");
        assert!(body.get("enable_thinking").is_none(), "{body}");
    }
}

#[test]
fn discovered_levels_override_fallbacks_and_survive_service_switching_and_serialization() {
    let mut settings = configured(Provider::OpenRouter, "vendor/model", Effort::High);
    let model = settings.model.clone();
    settings.reasoning_profiles.insert(
        model,
        ReasoningProfile {
            kind: ReasoningKind::OpenRouter,
            levels: vec![Effort::Low, Effort::High],
            budget: None,
            controls: Default::default(),
            default: None,
        },
    );
    assert!(
        !ReasoningProfile::for_service(&settings)
            .unwrap()
            .levels
            .contains(&Effort::Off)
    );
    assert_eq!(
        request_body(&settings, &[], Api::Chat)["reasoning"]["effort"],
        "high"
    );
    settings.add_service();
    settings.switch_service(1);
    let restored: Settings =
        serde_json::from_value(serde_json::to_value(settings).unwrap()).unwrap();
    assert_eq!(
        ReasoningProfile::for_service(&restored)
            .unwrap()
            .selected(&restored),
        Effort::High
    );
}

#[test]
fn a_model_starts_at_the_level_its_vendor_recommends_for_agent_work() {
    use Effort::*;
    for (provider, model, level) in [
        (Provider::Anthropic, "claude-opus-5-6", Medium),
        (Provider::Anthropic, "claude-sonnet-5-6", Medium),
        (Provider::Anthropic, "claude-sonnet-5-5-20260915", Medium),
        (Provider::Anthropic, "claude-haiku-5-5", Medium),
        (Provider::Anthropic, "claude-fable-5-2", High),
        (Provider::Anthropic, "claude-opus-5-20260401", High),
        (Provider::Anthropic, "claude-opus-4-8", Xhigh),
        (Provider::Anthropic, "claude-opus-4-7", Xhigh),
        (Provider::Anthropic, "claude-opus-4-6", High),
        (Provider::Anthropic, "claude-sonnet-4-6", Medium),
        // A budget of 16,000 tokens or more for complex work.
        (Provider::Anthropic, "claude-haiku-4-5", High),
        (Provider::OpenAi, "gpt-5.5", Medium),
        (Provider::OpenAi, "gpt-6-luna", Medium),
        (Provider::OpenAi, "o4-mini", Medium),
        (Provider::OpenAi, "gpt-5-pro", High),
        (Provider::DeepSeek, "deepseek-v4-pro", High),
        (Provider::DeepSeek, "deepseek-chat", On),
        (Provider::Moonshot, "kimi-k3", High),
        (Provider::Zai, "glm-5.3", Max),
        (Provider::Zai, "glm-4.7", On),
        (Provider::MiniMax, "MiniMax-M3.1-Flash", Max),
        (Provider::Xai, "grok-4.7", High),
        (Provider::Mistral, "mistral-large-4", High),
        (Provider::Gemini, "gemini-3.1-pro-preview", High),
        (Provider::Gemini, "gemini-3.8-flash", Medium),
        (Provider::Gemini, "gemini-2.5-pro", High),
        (Provider::Qwen, "qwen-plus", High),
        (Provider::Ollama, "gpt-oss:20b", Medium),
        (Provider::Ollama, "qwen3:8b", On),
    ] {
        let mut settings = configured(provider, model, Low);
        settings.reasoning.clear();
        settings.base_url = provider.base_url().into();
        let profile = ReasoningProfile::for_service(&settings).unwrap();
        assert_eq!(profile.selected(&settings), level, "{model}");
        // Also where the service or a catalog listed the levels, whatever it is.
        let mut listed = profile.clone();
        listed.default = None;
        settings.reasoning_profiles.insert(model.into(), listed);
        let profile = ReasoningProfile::for_service(&settings).unwrap();
        assert_eq!(profile.selected(&settings), level, "{model}, listed");
    }
    // The level the user chose stays, also in settings saved before there was another
    // default.
    let chosen = configured(Provider::Anthropic, "claude-opus-4-8", Low);
    let restored: Settings =
        serde_json::from_value(serde_json::to_value(&chosen).unwrap()).unwrap();
    let body = request_body(&restored, &[], Api::Anthropic);
    assert_eq!(body["output_config"]["effort"], "low", "{body}");
}

#[test]
fn only_the_levels_a_model_takes_are_offered() {
    use Effort::*;
    for (provider, model, levels) in [
        (
            Provider::OpenAi,
            "gpt-5.5-pro",
            &[Medium, High, Xhigh] as &[_],
        ),
        (
            Provider::OpenAi,
            "gpt-5.4-pro-2026-03-05",
            &[Medium, High, Xhigh],
        ),
        (
            Provider::OpenAi,
            "gpt-5.6-terra",
            &[Off, Low, Medium, High, Xhigh, Max],
        ),
        (
            Provider::OpenAi,
            "gpt-6-sol",
            &[Off, Low, Medium, High, Xhigh, Max],
        ),
        (
            Provider::OpenAi,
            "gpt-6-astra",
            &[Low, Medium, High, Xhigh, Max],
        ),
        (
            Provider::OpenAi,
            "gpt-6.2-sol",
            &[Low, Medium, High, Xhigh, Max],
        ),
        (Provider::Zai, "glm-5.4", &[Low, High, Max]),
        (
            Provider::MiniMax,
            "MiniMax-M4",
            &[Low, Medium, High, Xhigh, Max],
        ),
    ] {
        let mut settings = configured(provider, model, Low);
        settings.base_url = provider.base_url().into();
        let profile = ReasoningProfile::for_service(&settings).unwrap();
        assert_eq!(profile.levels, levels, "{model}");
    }
}

#[test]
fn a_refused_level_is_replaced_by_the_nearest_the_service_takes() {
    use Effort::*;
    let chat = "/reasoning_effort";
    let responses = "/reasoning/effort";
    let claude = "/output_config/effort";
    let gemini = "/generationConfig/thinkingConfig/thinkingLevel";
    for (model, asked, api, refusal, path, sent) in [
        (
            "gpt-5.5",
            Low,
            Api::Chat,
            "Unsupported value: 'reasoning_effort' does not support 'low' with this model. Supported values are: 'medium'.",
            chat,
            Some("medium"),
        ),
        // Only the level is named.
        (
            "gpt-5.5",
            Low,
            Api::Responses,
            "Unsupported value: 'low' is not supported with the 'gpt-5.5' model. Supported values are: 'medium', 'high', and 'xhigh'.",
            responses,
            Some("medium"),
        ),
        (
            "gpt-5.5",
            Off,
            Api::Chat,
            "Invalid reasoning_effort: none. Valid values are: high, low, medium",
            chat,
            Some("low"),
        ),
        (
            "deepseek-v4-pro",
            Max,
            Api::Chat,
            "reasoning_effort: unknown variant `max`, expected one of `low`, `medium`, `high`",
            chat,
            Some("high"),
        ),
        (
            "gpt-5.5",
            Xhigh,
            Api::Chat,
            "Invalid effort: unexpected `xhigh`, expected one of `low`, `medium`, `high`",
            chat,
            Some("high"),
        ),
        (
            "claude-opus-5-5",
            Xhigh,
            Api::Anthropic,
            "output_config.effort: Input should be 'low', 'medium', 'high' or 'max'",
            claude,
            Some("max"),
        ),
        // Without a list, the nearest of the others the model is offered.
        (
            "gemini-3-flash-preview",
            Minimal,
            Api::Gemini,
            "Thinking level MINIMAL is not supported for this model. Please retry with other thinking level.",
            gemini,
            Some("LOW"),
        ),
        // A field the service does not know is no longer sent.
        (
            "gpt-5.5",
            Medium,
            Api::Chat,
            "Unrecognized request argument supplied: reasoning_effort",
            chat,
            None,
        ),
    ] {
        let provider = match api {
            Api::Anthropic => Provider::Anthropic,
            Api::Gemini => Provider::Gemini,
            _ => Provider::OpenAi,
        };
        let mut settings = configured(provider, model, asked);
        settings.base_url = "https://levels.example/v1".into();
        set_protocol(&mut settings, api);
        let body = crate::inference::protocol::request_body(&settings, &[]);
        let mut codec = crate::inference::codec::Codec::new(&settings).unwrap();
        let first = codec.request(&settings, &body).unwrap().body;
        assert!(first.pointer(path).is_some(), "{first}");
        let resent = codec
            .retry(&settings, &body, 400, refusal)
            .unwrap()
            .expect(refusal)
            .body;
        assert_eq!(
            resent.pointer(path).and_then(Value::as_str),
            sent,
            "{resent}"
        );
        // Refused again in the same words, there is nothing else to try.
        assert!(
            codec
                .retry(&settings, &body, 400, refusal)
                .unwrap()
                .is_none(),
            "{refusal}"
        );
    }
}

#[test]
fn a_service_that_names_no_level_it_takes_is_asked_for_each_that_is_left() {
    for (model, first, then) in [
        // From the highest down, and at last without the field.
        (
            "gpt-6-sol",
            "max",
            &["xhigh", "high", "medium", "low", ""][..],
        ),
        ("minimax-m4", "max", &["xhigh", "high", "medium", "low", ""]),
        // The nearest first, the higher of two; never off, which is another choice.
        ("gpt-5.5", "medium", &["high", "xhigh", "low", ""]),
    ] {
        let mut settings = configured(Provider::OpenAi, model, Effort::named(first).unwrap());
        settings.base_url = "https://levels.example/v1".into();
        set_protocol(&mut settings, Api::Chat);
        let body = crate::inference::protocol::request_body(&settings, &[]);
        let mut codec = crate::inference::codec::Codec::new(&settings).unwrap();
        let mut wire = codec.request(&settings, &body).unwrap().body;
        let mut asked = first;
        for next in then {
            assert_eq!(wire["reasoning_effort"], asked, "{model}");
            let refusal = format!(
                "litellm.UnsupportedParamsError: reasoning_effort='{asked}' is not supported by this model"
            );
            let again = codec.retry(&settings, &body, 400, &refusal).unwrap();
            wire = again.expect(&refusal).body;
            asked = next;
        }
        assert!(wire.get("reasoning_effort").is_none(), "{model} {wire}");
    }
    // As a whole request, whose answer is what the next one goes by.
    let refusals: Vec<_> = ["max", "xhigh", "high", "medium"]
        .iter()
        .map(|level| format!(r#"{{"error":{{"message":"effort='{level}' is not supported by this model. Got model: fixture"}}}}"#))
        .collect();
    let answer =
        r#"{"choices":[{"message":{"role":"assistant","content":"done"},"finish_reason":"stop"}]}"#;
    let replies = refusals
        .iter()
        .map(|refusal| ("400 Bad Request", "application/json", refusal.as_str()))
        .chain([("200 OK", "application/json", answer); 2])
        .collect();
    let (mut settings, server) = scripted_service(replies);
    settings.model = "gpt-6-sol".into();
    settings.reasoning.insert("gpt-6-sol".into(), Effort::Max);
    set_protocol(&mut settings, Api::Chat);
    let question = [Message::text(Role::User, "question")];
    for _ in 0..2 {
        run_request(stream_chat(&settings, &question, |_| {}, |_| {})).unwrap();
    }
    let levels: Vec<String> = server
        .join()
        .unwrap()
        .iter()
        .map(|request| {
            let body: Value =
                serde_json::from_str(request.split_once("\r\n\r\n").unwrap().1).unwrap();
            body["reasoning_effort"].as_str().unwrap().to_owned()
        })
        .collect();
    assert_eq!(levels, ["max", "xhigh", "high", "medium", "low", "low"]);
}

#[test]
fn a_refused_level_takes_no_other_out_of_the_menu() {
    let refusal = r#"{"error":{"message":"Unsupported value: 'low' is not supported with the 'gpt-5.5' model. Supported values are: 'medium', 'high', and 'xhigh'.","param":"reasoning_effort"}}"#;
    let answer =
        r#"{"choices":[{"message":{"role":"assistant","content":"done"},"finish_reason":"stop"}]}"#;
    let (mut settings, server) = scripted_service(vec![
        ("400 Bad Request", "application/json", refusal),
        ("200 OK", "application/json", answer),
        ("200 OK", "application/json", answer),
    ]);
    settings.model = "gpt-5.5".into();
    settings.known_models = vec!["gpt-5.5".into()];
    settings.reasoning.insert("gpt-5.5".into(), Effort::Low);
    set_protocol(&mut settings, Api::Chat);
    let offered = |settings: &Settings| {
        let menu = settings.model_reasoning("gpt-5.5").unwrap().levels;
        // Short side requests, as for a title, choose from the same.
        let side = ReasoningProfile::for_service(settings).unwrap().levels;
        assert_eq!(menu, side);
        menu
    };
    let before = offered(&settings);
    assert!(
        before.contains(&Effort::Off) && before.contains(&Effort::High),
        "{before:?}"
    );
    let question = [Message::text(Role::User, "question")];
    run_request(stream_chat(&settings, &question, |_| {}, |_| {})).unwrap();
    assert_eq!(offered(&settings), before);
    // Another is sent as it is chosen.
    settings.reasoning.insert("gpt-5.5".into(), Effort::High);
    run_request(stream_chat(&settings, &question, |_| {}, |_| {})).unwrap();
    let requests = server.join().unwrap();
    for (request, level) in requests.iter().zip(["low", "medium", "high"]) {
        let level = format!(r#""reasoning_effort":"{level}""#);
        assert!(request.contains(&level), "{request}");
    }
}

#[test]
fn a_level_the_service_takes_is_not_given_up_for_a_complaint_about_something_else() {
    let settings = {
        let mut settings = configured(Provider::OpenAi, "gpt-5.5", Effort::High);
        settings.base_url = "https://levels.example/v1".into();
        settings
    };
    let body = crate::inference::protocol::request_body(&settings, &[]);
    for refusal in [
        "The request is too large for the high load at the moment",
        "tools[3].parameters: 'high' is not one of the allowed keywords",
        "reasoning_effort must be one of 'low', 'medium', 'high' when set",
        "Reasoning effort high used up the output, raise the limit",
    ] {
        let mut codec = crate::inference::codec::Codec::new(&settings).unwrap();
        codec.request(&settings, &body).unwrap();
        assert!(
            codec
                .retry(&settings, &body, 400, refusal)
                .unwrap()
                .is_none(),
            "{refusal}"
        );
    }
}

#[test]
fn the_level_a_service_takes_is_remembered_for_the_next_requests() {
    let refusal = r#"{"error":{"message":"Unsupported value: 'reasoning_effort' does not support 'low' with this model. Supported values are: 'high'.","type":"invalid_request_error","param":"reasoning_effort","code":"unsupported_value"}}"#;
    let answer =
        r#"{"choices":[{"message":{"role":"assistant","content":"done"},"finish_reason":"stop"}]}"#;
    let (mut settings, server) = scripted_service(vec![
        ("400 Bad Request", "application/json", refusal),
        ("200 OK", "application/json", answer),
        ("200 OK", "application/json", answer),
    ]);
    settings.model = "gpt-5.5".into();
    settings.reasoning.insert("gpt-5.5".into(), Effort::Low);
    set_protocol(&mut settings, Api::Chat);
    for _ in 0..2 {
        run_request(stream_chat(
            &settings,
            &[Message::text(Role::User, "question")],
            |_| {},
            |_| {},
        ))
        .unwrap();
    }
    let levels: Vec<String> = server
        .join()
        .unwrap()
        .iter()
        .map(|request| {
            let body: Value =
                serde_json::from_str(request.split_once("\r\n\r\n").unwrap().1).unwrap();
            body["reasoning_effort"].as_str().unwrap().to_owned()
        })
        .collect();
    assert_eq!(levels, ["low", "high", "high"]);
}

#[test]
fn a_level_that_is_not_offered_becomes_the_nearest_that_is() {
    use Effort::*;
    let selected = |levels: &[Effort], default, chosen: Option<Effort>| {
        let mut profile = ReasoningProfile::empty(ReasoningKind::OpenAi);
        profile.levels = levels.to_vec();
        profile.default = default;
        profile.select(chosen)
    };
    let all = [Off, Low, Medium, High, Xhigh, Max];
    assert_eq!(selected(&all, Some(High), Some(Off)), Off);
    assert_eq!(selected(&all, Some(High), None), High);
    assert_eq!(selected(&all, None, None), Low);
    // The higher of two as near, and the highest for one above all.
    assert_eq!(selected(&[Low, High, Max], Some(Max), Some(Medium)), High);
    assert_eq!(selected(&[Off, Low, High], Some(Low), Some(Max)), High);
    // Thinking is turned off only for who chose that.
    assert_eq!(selected(&[Off, High], None, Some(Minimal)), High);
    assert_eq!(selected(&[Low, High], Some(High), Some(Off)), Low);
    assert_eq!(selected(&[Off, On], None, Some(Low)), On);
    // "On" says nothing about how much.
    assert_eq!(selected(&all, Some(Medium), Some(On)), Medium);
    assert_eq!(selected(&[Off, On], Some(High), None), On);
}

#[test]
fn missing_choices_use_the_recommended_level_while_internal_requests_can_omit_controls() {
    let mut settings = configured(Provider::DeepSeek, "deepseek-v4.1-flash-1017", Effort::Low);
    settings.reasoning.clear();
    assert_eq!(
        request_body(&settings, &[], Api::Chat)["reasoning_effort"],
        "high"
    );
    let model = settings.model.clone();
    settings.reasoning_profiles.insert(
        model,
        ReasoningProfile::empty(ReasoningKind::ThinkingEffort),
    );
    let body = request_body(&settings, &[], Api::Chat);
    assert!(body.get("reasoning_effort").is_none());
    assert!(body.get("thinking").is_none());
}

#[test]
fn a_claude_thinking_budget_leaves_the_reply_its_own_room() {
    // Without a limit set, max_tokens holds the budget plus room for the reply, so a
    // high budget no longer squeezes the answer and its tool calls into 1024 tokens.
    let older = "claude-sonnet-4-20250514";
    let settings = configured(Provider::Anthropic, older, Effort::Medium);
    let body = request_body(&settings, &[], Api::Anthropic);
    assert_eq!(body["thinking"]["budget_tokens"], 8192);
    assert_eq!(body["max_tokens"], 8192 + 8192);
    // Enough for complex work at the highest level, within what every model takes, and
    // all of it where the model is known to write more.
    let newer = configured(Provider::Anthropic, "claude-sonnet-4-5", Effort::High);
    let body = request_body(&newer, &[], Api::Anthropic);
    assert_eq!(body["thinking"]["budget_tokens"], 24_576);
    assert_eq!(body["max_tokens"], 64_000);
    let mut settings = configured(Provider::Anthropic, older, Effort::High);
    let body = request_body(&settings, &[], Api::Anthropic);
    assert_eq!(body["thinking"]["budget_tokens"], 32_000 - 8192);
    assert_eq!(body["max_tokens"], 32_000);
    // A limit the user set is kept, and the budget fits inside it: beside the room of a
    // reply, or half of a limit too small for both.
    for (limit, budget) in [(20_000, 20_000 - 8192), (10_000, 5000), (6000, 3000)] {
        settings.max_output_tokens = Some(limit);
        let body = request_body(&settings, &[], Api::Anthropic);
        assert_eq!(body["max_tokens"], limit);
        assert_eq!(body["thinking"]["budget_tokens"], budget, "{limit}");
    }
}

#[test]
fn a_thinking_budget_leaves_the_reply_half_of_a_short_limit_the_user_set() {
    let router = "anthropic/claude-opus-4.1";
    let services = [
        (
            Provider::Anthropic,
            "claude-haiku-4-5",
            Api::Anthropic,
            r#"{"max_tokens": LIMIT}"#,
            "/thinking/budget_tokens",
        ),
        (
            Provider::Gemini,
            "gemini-2.5-pro",
            Api::Gemini,
            r#"{"generationConfig": {"maxOutputTokens": LIMIT}}"#,
            "/generationConfig/thinkingConfig/thinkingBudget",
        ),
        (
            Provider::OpenRouter,
            router,
            Api::Chat,
            r#"{"max_completion_tokens": LIMIT}"#,
            "/reasoning/max_tokens",
        ),
    ];
    for (provider, model, api, parameters, field) in services {
        let mut settings = configured(provider, model, Effort::High);
        settings.base_url = provider.base_url().into();
        set_protocol(&mut settings, api);
        if model == router {
            let mut profile = ReasoningProfile::empty(ReasoningKind::OpenRouterBudget);
            profile.levels = vec![Effort::Low, Effort::Medium, Effort::High];
            settings.reasoning_profiles.insert(model.into(), profile);
        }
        for (limit, budget) in [(8192, 4096), (16_000, 8000), (64_000, 24_576)] {
            settings.max_output_tokens = Some(limit);
            settings.parameters.clear();
            let body = request_body(&settings, &[], api);
            assert_eq!(body.pointer(field), Some(&json!(budget)), "{model} {body}");
            // One among the request parameters takes the place of any other later on.
            settings.max_output_tokens = None;
            settings.parameters = parameters.replace("LIMIT", &limit.to_string());
            let body = request_body(&settings, &[], api);
            assert_eq!(body.pointer(field), Some(&json!(budget)), "{model} {body}");
        }
    }
    // As much of the window is kept free as such a limit asks for.
    let mut chat = configured(Provider::DeepSeek, "deepseek-chat", Effort::Off);
    chat.context_window_tokens = 131_072;
    chat.parameters = r#"{"max_tokens": 20000}"#.into();
    let kept = crate::inference::requested_output(&chat.connection);
    assert_eq!(kept, Some(20_000));
    // Too small a one leaves no room to think and to answer.
    let mut claude = configured(Provider::Anthropic, "claude-haiku-4-5", Effort::High);
    claude.parameters = r#"{"max_tokens": 1500}"#.into();
    let body = crate::inference::protocol::request_body(&claude, &[]);
    let mut codec = crate::inference::codec::Codec::new(&claude).unwrap();
    let error = codec.request(&claude, &body).err().unwrap();
    assert!(error.contains("2048"), "{error}");
}

#[test]
fn claude_with_a_thinking_budget_is_asked_to_think_between_tool_calls_too() {
    let beta = |base_url: &str, model: &str, effort| {
        let mut settings = configured(Provider::Anthropic, model, effort);
        settings.base_url = base_url.into();
        let codec = crate::inference::codec::Codec::new(&settings).unwrap();
        codec.describe()["auth"]["headers"]["anthropic-beta"].clone()
    };
    let claude = Provider::Anthropic.base_url();
    assert_eq!(
        beta(claude, "claude-haiku-4-5", Effort::High),
        "interleaved-thinking-2025-05-14"
    );
    // Not where it does not think, does so unasked, or the service may not know it.
    for (base_url, model, effort) in [
        (claude, "claude-haiku-4-5", Effort::Off),
        (claude, "claude-opus-5-6", Effort::High),
        (
            "https://gateway.example/v1",
            "claude-haiku-4-5",
            Effort::High,
        ),
    ] {
        assert!(
            beta(base_url, model, effort).is_null(),
            "{base_url} {model} {effort:?}"
        );
    }
}

#[test]
fn kimi_and_qwen_are_asked_to_keep_what_they_thought_earlier() {
    let body = |provider: Provider, base_url: &str, model: &str, effort| {
        let mut settings = configured(provider, model, effort);
        settings.base_url = base_url.into();
        request_body(&settings, &[], Api::Chat)
    };
    let kimi = Provider::Moonshot.base_url();
    for (base_url, model, effort, thinking) in [
        (
            kimi,
            "kimi-k2.6",
            Effort::On,
            json!({"type":"enabled","keep":"all"}),
        ),
        (kimi, "kimi-k2.6", Effort::Off, json!({"type":"disabled"})),
        // It cannot be told not to think.
        (
            kimi,
            "kimi-k2.7-code",
            Effort::Off,
            json!({"type":"enabled","keep":"all"}),
        ),
        // Another host may not know the field.
        (
            "https://gateway.example/v1",
            "kimi-k2.6",
            Effort::On,
            json!({"type":"enabled"}),
        ),
    ] {
        let body = body(Provider::OpenAi, base_url, model, effort);
        assert_eq!(body["thinking"], thinking, "{base_url} {model}");
    }
    let qwen = |model: &str, effort| body(Provider::Qwen, Provider::Qwen.base_url(), model, effort);
    let kept = qwen("qwen3.7-plus", Effort::High);
    assert_eq!(kept["preserve_thinking"], true, "{kept}");
    assert_eq!(kept["thinking_budget"], 24_576, "{kept}");
    let off = qwen("qwen3.7-plus", Effort::Off);
    assert!(off.get("preserve_thinking").is_none(), "{off}");
}

#[test]
fn models_at_dashscope_that_take_a_level_are_sent_one_and_no_budget() {
    for (model, effort, enabled, level) in [
        ("qwen3.8-max", Effort::Xhigh, Some(true), "xhigh"),
        ("qwen3.8-flash", Effort::Low, Some(true), "low"),
        ("qwen4-max", Effort::High, Some(true), "high"),
        ("glm-5.4", Effort::Max, None, "max"),
    ] {
        let settings = configured(Provider::Qwen, model, effort);
        let body = request_body(&settings, &[], Api::Chat);
        assert_eq!(body["reasoning_effort"], level, "{model}: {body}");
        assert_eq!(
            body["enable_thinking"].as_bool(),
            enabled,
            "{model}: {body}"
        );
        assert!(body.get("thinking_budget").is_none(), "{model}: {body}");
    }
    // In Anthropic's format only the latest is said to take one.
    let mut settings = configured(Provider::Qwen, "qwen4-max", Effort::Xhigh);
    settings.base_url = "https://dashscope-intl.aliyuncs.com/apps/anthropic".into();
    set_protocol(&mut settings, Api::Anthropic);
    let body = request_body(&settings, &[], Api::Anthropic);
    assert_eq!(body["output_config"]["effort"], "xhigh", "{body}");
    settings.model = "qwen3.8-max".into();
    let body = request_body(&settings, &[], Api::Anthropic);
    assert!(body["thinking"]["budget_tokens"].is_number(), "{body}");
    assert!(body.get("output_config").is_none(), "{body}");
}

#[test]
fn adaptive_claude_thinking_has_room_beside_the_reply() {
    // Thinking counts toward max_tokens, so a short limit would cut off a reply after a
    // long think.
    for (provider, model, tokens) in [
        (Provider::Anthropic, "claude-opus-5", 64_000),
        // Not known to write that much.
        (Provider::MiniMax, "minimax-m3.1", 32_000),
    ] {
        let mut settings = configured(provider, model, Effort::High);
        set_protocol(&mut settings, Api::Anthropic);
        let body = request_body(&settings, &[], Api::Anthropic);
        assert_eq!(body["thinking"]["type"], "adaptive", "{body}");
        assert_eq!(body["max_tokens"], tokens, "{body}");
    }
    let mut limited = configured(Provider::Anthropic, "claude-opus-5", Effort::High);
    limited.max_output_tokens = Some(6000);
    assert_eq!(
        request_body(&limited, &[], Api::Anthropic)["max_tokens"],
        6000
    );
}

#[test]
fn claude_is_asked_for_long_replies_within_what_the_model_writes() {
    use crate::domain::model::{ContextSource, ModelContext};
    let asked =
        |settings: &Settings| request_body(settings, &[], Api::Anthropic)["max_tokens"].clone();
    for (model, effort, tokens) in [
        ("claude-opus-5-5", Effort::High, 64_000),
        ("claude-opus-5-5", Effort::Xhigh, 128_000),
        ("claude-sonnet-4-6", Effort::Max, 128_000),
        // Without thinking a file can be as long.
        ("claude-opus-4-6", Effort::Off, 64_000),
        ("claude-haiku-4-5-20251001", Effort::Off, 64_000),
        ("anthropic/claude-opus-4.5", Effort::High, 64_000),
        (
            "anthropic.claude-sonnet-4-5-20250929-v1:0",
            Effort::High,
            64_000,
        ),
        // Before version 4.5 a limit that with the request exceeds the window is refused.
        ("claude-opus-4-1-20250805", Effort::High, 32_000),
        ("claude-sonnet-4-20250514", Effort::High, 32_000),
        ("claude-3-7-sonnet-20250219", Effort::Off, 8192),
    ] {
        let settings = configured(Provider::Anthropic, model, effort);
        assert_eq!(asked(&settings), tokens, "{model} {effort:?}");
        // The room kept for the answer when a request is put together does not grow.
        let kept = crate::inference::requested_output(&settings.connection);
        assert!(
            kept.is_none_or(|tokens| tokens <= 32_000),
            "{model} {kept:?}"
        );
    }
    // A service that lists less is asked for no more than that.
    let mut listed = configured(Provider::Anthropic, "claude-opus-5-5", Effort::Max);
    let mut context = ModelContext::new(200_000, None, ContextSource::Service).unwrap();
    context.output = Some(100_000);
    listed
        .model_contexts
        .insert("claude-opus-5-5".into(), context);
    assert_eq!(asked(&listed), 100_000);
    // One that refuses the limit is asked for less, down to what a reply needs.
    let body = crate::inference::protocol::request_body(&listed, &[]);
    let mut codec = crate::inference::codec::Codec::new(&listed).unwrap();
    codec.request(&listed, &body).unwrap();
    let refusal = "max_tokens: 100000 > 8192, which is the maximum allowed number of output tokens";
    let mut resent = || codec.retry(&listed, &body, 400, refusal).unwrap();
    assert_eq!(resent().unwrap().body["max_tokens"], 32_000);
    assert_eq!(resent().unwrap().body["max_tokens"], 8192);
    assert!(resent().is_none());
    listed.max_output_tokens = Some(6000);
    assert_eq!(asked(&listed), 6000);
}

/// A model at an address for Claude's clients, with what is known of its window and of the
/// longest reply it writes.
fn in_claude_s_format(
    base_url: &str,
    model: &str,
    effort: Option<Effort>,
    window: Option<u64>,
    writes: Option<u32>,
) -> Settings {
    use crate::domain::model::{ContextSource, ModelContext};
    let mut settings = Settings {
        connection: ModelService {
            base_url: base_url.into(),
            model: model.into(),
            ..Default::default()
        },
        ..Default::default()
    };
    if let Some(effort) = effort {
        settings.reasoning.insert(model.into(), effort);
    }
    if let Some(window) = window {
        let mut context = ModelContext::new(window, None, ContextSource::ModelsDev).unwrap();
        context.output = writes;
        settings.model_contexts.insert(model.into(), context);
    }
    settings
}

#[test]
fn a_short_or_unknown_window_is_not_all_kept_for_the_reply_in_claude_s_format() {
    let gateway = "https://gateway.example/anthropic";
    for model in [
        // One each that takes a switch and a level, a level alone, a budget and neither.
        "deepseek-v4-pro",
        "kimi-k3",
        "qwen3.7-plus",
        "some-other-model",
        "claude-haiku-4-5",
        "claude-opus-5-5",
    ] {
        let kept = |window| {
            let settings = in_claude_s_format(gateway, model, None, window, None);
            let asked = request_body(&settings, &[], Api::Anthropic)["max_tokens"].clone();
            let kept = crate::inference::requested_output(&settings.connection);
            (kept.unwrap(), asked.as_u64().unwrap())
        };
        // With nothing known, 32K is assumed, of which most is left for the request. The
        // window may well be longer, so that thinking is not held to that.
        let (free, asked) = kept(None);
        assert_eq!(free, 8192, "{model}");
        let thinks = model != "some-other-model";
        assert_eq!(asked >= 32_000, thinks, "{model} {asked}");
        // A known one is not asked to hold more than it does: some services refuse what
        // together with the request exceeds it.
        for (window, room) in [(32_768, 8192), (16_384, 4096)] {
            let (free, asked) = kept(Some(window));
            assert_eq!(free, room, "{model}");
            // Anthropic's own newer ones stop once it is full.
            assert!(
                asked == u64::from(room) || model.starts_with("claude"),
                "{model} {asked}"
            );
        }
        let (free, asked) = kept(Some(200_000));
        assert_eq!(free, if thinks { 32_000 } else { 8192 }, "{model}");
        assert!(asked >= u64::from(free), "{model} {asked}");
    }
}

#[test]
fn a_model_in_claude_s_format_is_asked_for_no_more_than_it_writes() {
    let dashscope = "https://dashscope.aliyuncs.com/apps/anthropic";
    let asked = |settings: &Settings| {
        let body = request_body(settings, &[], Api::Anthropic);
        let budget = body["thinking"]["budget_tokens"].as_u64();
        (body["max_tokens"].as_u64().unwrap(), budget)
    };
    for (model, effort, writes, limit, budget) in [
        // The budget leaves the reply its half of a short limit.
        ("qwen3-32b", Effort::High, 16_384, 16_384, Some(8192)),
        ("glm-5.3", Effort::High, 16_384, 16_384, None),
        // As much as a model may write that is known to write more, also at a low level.
        ("qwen3.7-plus", Effort::Low, 131_072, 32_000, Some(1024)),
    ] {
        let settings = in_claude_s_format(
            dashscope,
            model,
            Some(effort),
            Some(1_000_000),
            Some(writes),
        );
        assert_eq!(asked(&settings), (limit, budget), "{model}");
    }
    // A limit Janus chose is lowered once the service refuses it, whether one is known.
    let refusal =
        "<400> InternalError.Algo.InvalidParameter: Range of max_tokens should be [1, 8192]";
    for writes in [None, Some(65_536)] {
        let settings = in_claude_s_format(
            dashscope,
            "qwen3-32b",
            Some(Effort::High),
            Some(131_072),
            writes,
        );
        let body = crate::inference::protocol::request_body(&settings, &[]);
        let mut codec = crate::inference::codec::Codec::new(&settings).unwrap();
        codec.request(&settings, &body).unwrap();
        let again = codec.retry(&settings, &body, 400, refusal).unwrap();
        let again = again.expect("another request").body;
        assert_eq!(again["max_tokens"], 8192, "{again}");
        assert_eq!(again["thinking"]["budget_tokens"], 4096, "{again}");
        // There is nothing less to ask for.
        assert!(
            codec
                .retry(&settings, &body, 400, refusal)
                .unwrap()
                .is_none()
        );
    }
}

#[test]
fn newer_claude_is_asked_for_a_summary_of_its_thinking() {
    // From Opus 4.7 on, thinking streams empty unless a summary is asked for: nothing
    // would show for minutes and the stream would be taken for stalled.
    for model in ["claude-opus-5-5", "claude-sonnet-5-5", "claude-fable-5-2"] {
        let settings = configured(Provider::Anthropic, model, Effort::High);
        let body = request_body(&settings, &[], Api::Anthropic);
        assert_eq!(body["thinking"]["display"], "summarized", "{model}");
    }
    // Opus 4.6 shows its summary unasked, and another model in Claude's format is not
    // sent a field it may not know.
    for model in ["claude-opus-4-6", "minimax-m3.1"] {
        let settings = configured(Provider::Anthropic, model, Effort::High);
        let body = request_body(&settings, &[], Api::Anthropic);
        assert_eq!(body["thinking"]["type"], "adaptive", "{model}");
        assert!(body["thinking"].get("display").is_none(), "{model}");
    }
    // A gateway that does not know the field is asked again without it.
    let settings = configured(Provider::Anthropic, "claude-opus-5-5", Effort::High);
    let body = crate::inference::protocol::request_body(&settings, &[]);
    let mut codec = crate::inference::codec::Codec::new(&settings).unwrap();
    codec.request(&settings, &body).unwrap();
    let refusal = "thinking.display: Extra inputs are not permitted";
    let resent = codec
        .retry(&settings, &body, 400, refusal)
        .unwrap()
        .unwrap();
    assert_eq!(resent.body["thinking"]["type"], "adaptive");
    assert!(resent.body["thinking"].get("display").is_none());
}

#[test]
fn a_reply_may_be_as_long_as_the_model_writes_where_the_service_would_stop_it_short() {
    use crate::domain::model::{ContextSource, ModelContext};
    let listed = |provider: Provider, model: &str, effort: Effort, window: u64, output: u32| {
        let mut settings = configured(provider, model, effort);
        let mut context = ModelContext::new(window, None, ContextSource::ModelsDev).unwrap();
        context.output = Some(output);
        settings.model_contexts.insert(model.into(), context);
        settings
    };
    // A service default of a few thousand tokens, or 1024, would cut off a file
    // written in one tool call.
    let mut deepseek = listed(
        Provider::DeepSeek,
        "deepseek-chat",
        Effort::Off,
        131_072,
        8192,
    );
    set_protocol(&mut deepseek, Api::Chat);
    assert_eq!(request_body(&deepseek, &[], Api::Chat)["max_tokens"], 8192);
    // The context check leaves the window that much room.
    assert_eq!(
        crate::inference::requested_output(&deepseek.connection),
        Some(8192)
    );
    // Within a quarter of the window, and 64K.
    for (window, output, asked) in [
        (131_072, 65_536, 32_768),
        (16_384, 16_384, 4096),
        (1_048_576, 393_216, 64_000),
    ] {
        let mut kimi = listed(
            Provider::Moonshot,
            "kimi-fixture",
            Effort::Off,
            window,
            output,
        );
        set_protocol(&mut kimi, Api::Chat);
        assert_eq!(request_body(&kimi, &[], Api::Chat)["max_tokens"], asked);
    }
    // A limit the user set is kept.
    deepseek.max_output_tokens = Some(2000);
    assert_eq!(request_body(&deepseek, &[], Api::Chat)["max_tokens"], 2000);
    // A model the service and catalog say nothing about is left to the service.
    let unknown = configured(Provider::DeepSeek, "deepseek-unlisted", Effort::Off);
    let body = request_body(&unknown, &[], Api::Chat);
    assert!(body.get("max_tokens").is_none(), "{body}");
    // OpenAI's own API needs none: its default is the model's limit.
    let mut openai = listed(Provider::OpenAi, "gpt-4.1", Effort::Off, 1_047_576, 32_768);
    openai.base_url = Provider::OpenAi.base_url().into();
    for api in [Api::Chat, Api::Responses] {
        let body = request_body(&openai, &[], api);
        for field in ["max_tokens", "max_completion_tokens", "max_output_tokens"] {
            assert!(body.get(field).is_none(), "{body}");
        }
    }
    // An older model of Anthropic's writes as long as it may, instead of 8192 tokens.
    let claude = listed(
        Provider::Anthropic,
        "claude-sonnet-4-20250514",
        Effort::Off,
        200_000,
        64_000,
    );
    assert_eq!(
        request_body(&claude, &[], Api::Anthropic)["max_tokens"],
        32_000
    );
    let haiku = listed(
        Provider::Anthropic,
        "claude-3-haiku-20240307",
        Effort::Off,
        200_000,
        4096,
    );
    assert_eq!(
        request_body(&haiku, &[], Api::Anthropic)["max_tokens"],
        4096
    );
}

#[test]
fn openai_reasoning_models_get_their_output_limit_field_at_any_address() {
    let field = |provider: Provider, model: &str| {
        let mut settings = configured(provider, model, Effort::Low);
        settings.max_output_tokens = Some(256);
        settings.base_url = "https://gateway.example/v1".into();
        set_protocol(&mut settings, Api::Chat);
        let body = request_body(&settings, &[], Api::Chat);
        ["max_completion_tokens", "max_tokens"]
            .into_iter()
            .find(|key| body.get(*key).is_some())
    };
    for model in ["gpt-5.1", "o4-mini", "openai/gpt-5-mini", "o3"] {
        assert_eq!(
            field(Provider::OpenAi, model),
            Some("max_completion_tokens"),
            "{model}"
        );
    }
    for model in ["llama-3.3-70b", "gpt-4o", "gpt-oss-120b", "omni-moderation"] {
        assert_eq!(
            field(Provider::OpenAi, model),
            Some("max_tokens"),
            "{model}"
        );
    }
    assert_eq!(
        field(Provider::OpenRouter, "openai/gpt-5"),
        Some("max_tokens")
    );
}

#[test]
fn thinking_another_model_wrote_is_not_sent_to_services_that_refuse_unknown_fields() {
    use crate::domain::{Message, Role};
    let messages = [
        Message {
            replay: None,
            role: Role::User,
            content: "Plan it".into(),
            reasoning_content: None,
            attachments: Vec::new(),
        },
        Message {
            replay: None,
            role: Role::Assistant,
            content: "Here is the plan.".into(),
            reasoning_content: Some("Thinking it through.".into()),
            attachments: Vec::new(),
        },
        Message {
            replay: None,
            role: Role::User,
            content: "Go on".into(),
            reasoning_content: None,
            attachments: Vec::new(),
        },
    ];
    let sent = |provider: Provider, model: &str| {
        let settings = configured(provider, model, Effort::Low);
        request_body(&settings, &messages, Api::Chat)["messages"][1]
            .get("reasoning_content")
            .is_some()
    };
    assert!(!sent(Provider::Mistral, "mistral-large-latest"));
    assert!(!sent(Provider::Groq, "llama-3.3-70b-versatile"));
    assert!(sent(Provider::DeepSeek, "deepseek-chat"));
}
