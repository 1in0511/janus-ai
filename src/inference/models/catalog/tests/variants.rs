use super::*;

fn configured(provider: Provider) -> Settings {
    Settings {
        connection: ModelService {
            provider,
            ..Default::default()
        },
        ..Default::default()
    }
}

fn variants() -> Catalog {
    Catalog::parse(&json!({
        "openai":{"models":{
            "gpt-5.4":{"limit":{"context":1050000,"input":922000}},
            "gpt-5.4-mini":{"limit":{"context":400000,"input":272000}},
            "gpt-5.4-2026-03-05":{"limit":{"context":128000,"input":96000}}
        }},
        "anthropic":{"models":{
            "claude-sonnet-4-5-20250929":{"limit":{"context":200000}},
            "claude-sonnet-4-6":{"limit":{"context":1000000}}
        }},
        "alibaba-cn":{"api":"https://dashscope.aliyuncs.com/compatible-mode/v1","models":{
            "deepseek-v4.1-flash":{"limit":{"context":1000000}}
        }},
        "mistral":{"models":{
            "deepseek-v4-1-flash-1017":{"limit":{"context":1048576}}
        }},
        "openrouter":{"api":"https://openrouter.ai/api/v1","models":{
            "anthropic/claude-sonnet-4.6":{"limit":{"context":200000}}
        }}
    }))
    .unwrap()
}

#[test]
fn dated_deepseek_variants_keep_their_version_and_use_conservative_limits() {
    let catalog = variants();
    for model in [
        "deepseek-v4.1-flash-1017",
        "DeepSeek-V4.1-Flash-1017-thinking",
        "deepseek-v4.1-flash-20261017",
        "deepseek-v4.1-flash-2026-10-17",
        "deepseek-v4.1-flash:1017",
    ] {
        let context = catalog
            .lookup(model)
            .unwrap_or_else(|| panic!("missing {model}"));
        assert_eq!(context.window, 1000000, "{model}");
        assert_eq!(context.source, ContextSource::ModelsDevAlias);
    }
    assert!(catalog.lookup("deepseek-v4-flash-1017").is_none());
    assert!(catalog.lookup("deepseek-v4.2-flash-1017").is_none());
}

#[test]
fn full_model_ids_and_exact_snapshots_win_over_aliases() {
    let catalog = variants();
    for (model, window, source) in [
        ("gpt-5.4", 1050000, ContextSource::ModelsDev),
        ("gpt-5.4-2026-03-05", 128000, ContextSource::ModelsDev),
        (
            "gpt-5.4-2026-03-05-high",
            128000,
            ContextSource::ModelsDevAlias,
        ),
        (
            "gpt-5.4-mini-20261017",
            400000,
            ContextSource::ModelsDevAlias,
        ),
        ("gpt-5.4-high", 1050000, ContextSource::ModelsDevAlias),
    ] {
        let context = catalog.lookup(model).unwrap();
        assert_eq!(context.window, window, "{model}");
        assert_eq!(context.source, source, "{model}");
    }
    assert_eq!(
        catalog
            .lookup("anthropic/claude-sonnet-4.6-thinking")
            .unwrap()
            .window,
        200000
    );
    assert_eq!(
        catalog.lookup("claude-sonnet-4-6-thinking").unwrap().window,
        200000
    );
}

#[test]
fn undated_aliases_can_match_dated_records_without_changing_capacity_variants() {
    let catalog = variants();
    for model in [
        "claude-sonnet-4-5",
        "claude-sonnet-4.5-latest",
        "claude-sonnet-4-5-thinking",
    ] {
        let context = catalog.lookup(model).unwrap();
        assert_eq!(context.window, 200000);
        assert_eq!(context.source, ContextSource::ModelsDevAlias);
    }
    for model in [
        "gpt-5.4-nano",
        "gpt-5.4-pro-1017",
        "gpt-5.4-spark",
        "gpt-5.4-128k",
        "gpt-5.4-1m",
        "gpt-5.4:extended",
        "gpt-5.4:free",
        "gpt-5.4-q4_K_M",
        "gpt-5.4-preview",
        "gpt-5.4-0231",
        "gpt-5.4-20260229",
        "gpt-5.4-2026-13-17",
        "unrelated-gpt-5.4-1017",
    ] {
        assert!(
            catalog.lookup(model).is_none(),
            "incorrectly matched {model}"
        );
    }
}

#[test]
fn alias_limits_are_serializable_and_take_the_tightest_known_input_limit() {
    let catalog = Catalog::parse(&json!({"openai":{"models":{
        "gpt-5.4-20261001":{"limit":{"context":1050000,"input":922000}},
        "gpt-5.4-20260901":{"limit":{"context":400000,"input":272000}}
    }}}))
    .unwrap();
    let mut settings = configured(Provider::OpenAi);
    let context = catalog.lookup("gpt-5.4").unwrap();
    assert_eq!(context.window, 400000);
    assert_eq!(context.input, Some(272000));
    assert_eq!(context.source, ContextSource::ModelsDevAlias);
    settings.model = "gpt-5.4".into();
    settings.model_contexts.insert("gpt-5.4".into(), context);
    let restored: Settings =
        serde_json::from_str(&serde_json::to_string(&settings).unwrap()).unwrap();
    assert_eq!(restored.context_window(), 400000);
}
