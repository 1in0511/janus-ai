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
            json!(4096),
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
            json!(8192),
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
    let settings = configured(Provider::Anthropic, "claude-sonnet-4-5", Effort::High);
    let body = request_body(&settings, &[], Api::Anthropic);
    assert_eq!(body["thinking"]["budget_tokens"], 8192);
    assert_eq!(body["max_tokens"], 8192 + 8192);
    // A limit the user set is kept, and the budget fits inside it.
    let mut limited = settings;
    limited.max_output_tokens = Some(6000);
    let body = request_body(&limited, &[], Api::Anthropic);
    assert_eq!(body["max_tokens"], 6000);
    assert_eq!(body["thinking"]["budget_tokens"], 6000 - 1024);
}

#[test]
fn adaptive_claude_thinking_has_room_beside_the_reply() {
    // Thinking counts toward max_tokens, so the default for no thinking would cut off
    // a reply after a long think.
    let settings = configured(Provider::Anthropic, "claude-opus-5", Effort::High);
    let body = request_body(&settings, &[], Api::Anthropic);
    assert_eq!(body["thinking"]["type"], "adaptive");
    assert_eq!(body["max_tokens"], 32_000);
    let mut limited = settings;
    limited.max_output_tokens = Some(6000);
    assert_eq!(
        request_body(&limited, &[], Api::Anthropic)["max_tokens"],
        6000
    );
    // With thinking off, where a model allows it, the plain default stays.
    let off = configured(Provider::Anthropic, "claude-opus-4-6", Effort::Off);
    assert_eq!(request_body(&off, &[], Api::Anthropic)["max_tokens"], 8192);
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
    // Claude without thinking writes as long as it may, instead of 8192 tokens.
    let claude = listed(
        Provider::Anthropic,
        "claude-opus-4-6",
        Effort::Off,
        200_000,
        128_000,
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
