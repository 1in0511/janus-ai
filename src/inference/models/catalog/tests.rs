use super::*;
use crate::{
    agent::run_request,
    domain::settings::{ModelService, Provider},
};
use serde_json::json;

mod reasoning;
mod variants;

fn catalog() -> Catalog {
    Catalog::parse(&json!({
        "openai":{"models":{"gpt-fixture":{"limit":{"context":400000,"input":272000}},"broken":{"limit":{"context":0}}}},
        "openrouter":{"api":"https://openrouter.ai/api/v1","models":{"openai/gpt-fixture":{"limit":{"context":128000}}}},
        "alibaba":{"models":{"gpt-fixture":{"limit":{"context":64000}}}},
        "alibaba-cn":{"api":"https://dashscope.aliyuncs.com/compatible-mode/v1","models":{"regional":{"limit":{"context":256000}}}},
        "hosted-example":{"models":{"rare-model-1":{"limit":{"context":96000}}}}
    })).unwrap()
}

#[test]
fn matching_uses_model_ids_across_all_catalog_categories() {
    let catalog = catalog();
    let context = catalog.lookup("gpt-fixture").unwrap();
    assert_eq!(context.window, 64000);
    assert_eq!(context.input, Some(64000));
    assert_eq!(context.source, ContextSource::ModelsDevAlias);
    assert_eq!(catalog.lookup("openai/gpt-fixture").unwrap().window, 128000);
    assert_eq!(catalog.lookup("route/gpt-fixture").unwrap().window, 64000);
    assert!(catalog.lookup("gpt-fixture-latest").is_none());
    assert!(catalog.lookup("broken").is_none());
    assert_eq!(catalog.lookup("regional").unwrap().window, 256000);
    assert_eq!(catalog.lookup("rare-model-1").unwrap().window, 96000);
}

#[test]
fn prices_come_from_the_catalog_and_aliases_keep_only_one_they_agree_on() {
    let catalog = Catalog::parse(&json!({
        "anthropic":{"models":{"claude-fixture":{"limit":{"context":200000,"output":64000},"cost":{"input":3,"output":15,"cache_read":0.3}}}},
        "bedrock":{"models":{"claude-fixture":{"limit":{"context":200000,"output":32000},"cost":{"input":3,"output":15,"cache_read":0.3}}}},
        "openai":{"models":{"gpt-fixture":{"limit":{"context":400000},"cost":{"input":1.25,"output":10}}}},
        "azure":{"models":{"gpt-fixture":{"limit":{"context":400000},"cost":{"input":2.5,"output":10}}}},
        "free":{"models":{"free-fixture":{"limit":{"context":32000},"cost":{"input":0,"output":0}}}}
    }))
    .unwrap();
    let price = catalog.lookup("claude-fixture").unwrap().price.unwrap();
    // How long a reply may be: the shorter where listings differ.
    assert_eq!(
        catalog.lookup("claude-fixture").unwrap().output,
        Some(32000)
    );
    assert_eq!(catalog.lookup("gpt-fixture").unwrap().output, None);
    assert_eq!(
        (price.input, price.output, price.cache_read),
        (3., 15., Some(0.3))
    );
    let usage = crate::domain::execution::Usage {
        input: 1_000_000,
        cached: 500_000,
        output: 100_000,
    };
    // 0.5M uncached at $3, 0.5M cached at $0.30 and 0.1M out at $15.
    assert!((price.cost(&usage) - (1.5 + 0.15 + 1.5)).abs() < 1e-9);
    assert!(catalog.lookup("gpt-fixture").unwrap().price.is_none());
    assert!(catalog.lookup("free-fixture").unwrap().price.is_none());
    // Without a cache rate, cached input costs as much as the rest.
    let flat = crate::domain::model::Price {
        input: 2.,
        output: 0.,
        cache_read: None,
    };
    assert!((flat.cost(&usage) - 2.).abs() < 1e-9);
}

#[test]
fn context_enrichment_is_independent_of_the_protocol_and_endpoint() {
    let catalog = Arc::new(catalog());
    for provider in [Provider::DeepSeek, Provider::OpenAi, Provider::Qwen] {
        let settings = Settings {
            connection: ModelService {
                provider,

                base_url: Provider::Qwen.base_url().into(),
                ..Default::default()
            },
            ..Default::default()
        };
        let (contexts, _) = run_request(async {
            Ok(enrich_contexts(
                &settings,
                &["rare-model-1".into(), "gpt-fixture".into()],
                &ModelContexts::new(),
                "unused-catalog-url",
                Some(catalog.clone()),
            )
            .await)
        })
        .unwrap();
        assert_eq!(contexts["rare-model-1"].window, 96000);
        assert_eq!(contexts["gpt-fixture"].window, 64000);
    }
}

#[test]
fn failed_catalog_refresh_keeps_saved_limits_and_native_limits_win() {
    let mut settings = Settings {
        connection: ModelService {
            model: "gpt-fixture".into(),
            ..Default::default()
        },
        ..Default::default()
    };
    settings.model_contexts.insert(
        "gpt-fixture".into(),
        ModelContext::new(128000, None, ContextSource::ModelsDev).unwrap(),
    );
    let names = vec!["gpt-fixture".into(), "unknown".into()];
    let native = [(
        "gpt-fixture".into(),
        ModelContext::new(64000, None, ContextSource::Service).unwrap(),
    )]
    .into();
    let (contexts, updated) = run_request(async {
        Ok(enrich_contexts(&settings, &names, &native, "invalid-catalog-url", None).await)
    })
    .unwrap();
    assert_eq!(updated, 0);
    assert_eq!(contexts["gpt-fixture"].window, 64000);
    assert_eq!(contexts["gpt-fixture"].source, ContextSource::Service);
    assert!(!contexts.contains_key("unknown"));
    let (contexts, _) = run_request(async {
        Ok(enrich_contexts(
            &settings,
            &names,
            &ModelContexts::new(),
            "invalid-catalog-url",
            None,
        )
        .await)
    })
    .unwrap();
    assert_eq!(contexts["gpt-fixture"].window, 128000);
}

#[test]
fn image_support_comes_from_the_catalog_and_aliases_need_every_match_to_agree() {
    let catalog = Catalog::parse(&json!({
        "a":{"models":{"seeing":{"limit":{"context":200000},"modalities":{"input":["text","image"]}}}},
        "b":{"models":{"seeing":{"limit":{"context":200000},"modalities":{"input":["text","image","pdf"]}}}},
        "c":{"models":{"mixed":{"limit":{"context":64000},"modalities":{"input":["text","image"]}}}},
        "d":{"models":{"mixed":{"limit":{"context":64000},"modalities":{"input":["text"]}}}},
        "e":{"models":{"unlisted":{"limit":{"context":32000}}}}
    }))
    .unwrap();
    assert_eq!(catalog.lookup("seeing").unwrap().images, Some(true));
    assert_eq!(catalog.lookup("mixed").unwrap().images, Some(false));
    assert_eq!(catalog.lookup("unlisted").unwrap().images, None);
}
