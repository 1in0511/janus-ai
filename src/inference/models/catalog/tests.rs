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
