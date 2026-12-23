use super::*;
use crate::domain::settings::{ReasoningEffort::*, ReasoningKind::*, ReasoningProfile};

fn capabilities() -> Catalog {
    Catalog::parse(&json!({
        "deepseek": {"models": {
            "deepseek-v4-flash": {
                "canonical_model_id":"deepseek/deepseek-v4.1-flash-1017",
                "limit":{"context":1000000}, "reasoning":true,
                "reasoning_options":[{"type":"toggle"},{"type":"effort","values":["low","high","max"]}]
            }
        }},
        "alibaba-cn": {"api":"https://dashscope.aliyuncs.com/compatible-mode/v1", "models": {
            "deepseek-v4.1-flash": {
                "limit":{"context":1000000}, "reasoning":true,
                "reasoning_options":[{"type":"toggle"},{"type":"effort","values":["low","high"]}]
            },
            "qwen3-thinking": {
                "limit":{"context":128000}, "reasoning":true,
                "reasoning_options":[{"type":"budget_tokens","min":512,"max":6000}]
            }
        }},
        "openai": {"models": {
            "gpt-5.4": {
                "limit":{"context":1050000}, "reasoning":true,
                "reasoning_options":[{"type":"effort","values":["none","low","medium","high","xhigh", "default",null]}]
            },
            "gpt-5-chat": {"limit":{"context":128000},"reasoning":false}
        }}
    })).unwrap()
}

#[test]
fn canonical_dated_models_use_real_upstream_levels_and_start_at_the_recommended_one() {
    let catalog = capabilities();
    let mut settings = Settings {
        connection: ModelService {
            provider: Provider::DeepSeek,
            model: "deepseek-v4.1-flash-1017".into(),
            ..Default::default()
        },
        ..Default::default()
    };
    let profile = catalog.reasoning(&settings, &settings.model).unwrap();
    assert_eq!(profile.kind, ThinkingEffort);
    assert_eq!(profile.levels, [Off, Low, High, Max]);
    let mut listed = settings.clone();
    listed
        .reasoning_profiles
        .insert(settings.model.clone(), profile.clone());
    let used = ReasoningProfile::for_service(&listed).unwrap();
    assert_eq!(used.selected(&listed), High);
    assert_eq!(profile.value_label(High, &settings), "high");
    assert!(catalog.reasoning(&settings, "deepseek-v5-flash").is_none());
    settings.provider = Provider::Qwen;
    settings.base_url = Provider::Qwen.base_url().into();
    let profile = catalog.reasoning(&settings, &settings.model).unwrap();
    assert_eq!(profile.kind, QwenEffort);
    assert_eq!(profile.levels, [Off, Low, High]);
}

#[test]
fn metadata_filters_automatic_values_and_preserves_budget_ranges_and_disabled_models() {
    let catalog = capabilities();
    let mut settings = Settings {
        connection: ModelService {
            provider: Provider::OpenAi,
            ..Default::default()
        },
        ..Default::default()
    };
    let profile = catalog.reasoning(&settings, "gpt-5.4").unwrap();
    assert_eq!(profile.levels, [Off, Low, Medium, High, Xhigh]);
    assert!(
        catalog
            .reasoning(&settings, "gpt-5-chat")
            .unwrap()
            .levels
            .is_empty()
    );
    settings.provider = Provider::Qwen;
    let profile = catalog.reasoning(&settings, "qwen3-thinking").unwrap();
    assert_eq!(profile.kind, QwenBudget);
    assert_eq!(
        profile.value_label(Low, &settings).parse::<u32>().unwrap(),
        1024
    );
    assert_eq!(
        profile.value_label(High, &settings).parse::<u32>().unwrap(),
        6000
    );
    assert_eq!(profile.value_label(High, &settings), "6000");
}

#[test]
fn ambiguous_gateway_aliases_only_offer_common_levels() {
    let catalog = capabilities();
    let settings = Settings {
        connection: ModelService {
            ..Default::default()
        },
        ..Default::default()
    };
    let profile = catalog
        .reasoning(&settings, "deepseek-v4.1-flash-1017")
        .unwrap();
    assert_eq!(profile.levels, [Off, Low, High]);
}
