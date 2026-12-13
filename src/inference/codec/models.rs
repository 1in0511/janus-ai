use super::{Codec, Result, endpoint, transport};
use crate::{
    domain::{Settings, model::ModelContexts},
    inference::{
        errors::{Secrets, http_error},
        models::{Discovery, native_context},
    },
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::HashSet, time::Duration};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Page {
    models: Vec<Value>,
    #[serde(default)]
    cursor: Option<String>,
}

pub(in crate::inference) async fn discover(settings: &Settings) -> Result<Discovery> {
    let codec = Codec::new(settings)?;
    let http = transport::client(settings)?;
    let mut cursor = None;
    let mut seen = HashSet::new();
    let mut models = Vec::new();
    let mut contexts = ModelContexts::new();
    let mut reasoning = std::collections::BTreeMap::new();
    for _ in 0..20 {
        let path = super::native::discovery::path(&codec.connection, codec.api, cursor.as_deref());
        let request = transport::authenticate(
            http.get(endpoint(settings, &path)?),
            &codec.auth(),
            settings,
        )?
        .timeout(Duration::from_secs(settings.requests.response_seconds));
        let response = transport::send(request).await.map_err(|error| {
            transport::connection_error(error) + &transport::proxy_note(settings)
        })?;
        let page: Page = if !response.status().is_success() {
            let status = response.status();
            // No model list here: the provider's known models and those named by hand.
            if matches!(status.as_u16(), 404 | 405 | 501) {
                let custom = settings.custom_model_names();
                let page: Page = Page {
                    models: codec
                        .connection
                        .provider
                        .catalog()
                        .iter()
                        .copied()
                        .chain(custom.iter().map(String::as_str))
                        .map(|id| json!({"id":id}))
                        .collect(),
                    cursor: None,
                };
                if !page.models.is_empty() {
                    return parse_fallback(page);
                }
            }
            return Err(http_error(response, &Secrets::of(settings)).await);
        } else if crate::inference::errors::is_web_page(response.headers()) {
            return Err(crate::inference::errors::web_page_error(response).await);
        } else {
            super::decode(super::native::discovery::response(
                &codec.connection,
                codec.api,
                transport::read_json(response).await?,
            )?)?
        };
        if page.models.len() > 4096 {
            return Err(t!(
                "模型协议返回过多模型",
                "The model protocol returned too many models"
            )
            .into());
        }
        for model in page.models {
            let id = model["id"]
                .as_str()
                .filter(|id| !id.is_empty() && id.len() <= 256)
                .ok_or(t!(
                    "模型协议返回无效模型 ID",
                    "The model protocol returned an invalid model ID"
                ))?;
            models.push(id.to_owned());
            if let Some(profile) = crate::inference::models::reasoning_profile(&model) {
                reasoning.insert(id.to_owned(), profile);
            }
            if let Some(context) = native_context(&model) {
                contexts.insert(id.to_owned(), context);
            }
        }
        cursor = page.cursor.filter(|s| !s.is_empty());
        if let Some(cursor) = &cursor {
            if cursor.len() > 4096 || !seen.insert(cursor.clone()) {
                return Err(t!(
                    "模型协议分页游标无效或重复",
                    "The model protocol page cursor is not valid or repeats"
                )
                .into());
            }
        } else {
            models.sort();
            models.dedup();
            if codec.api == super::native::model::Api::Ollama {
                ollama_details(settings, &codec, &http, &mut models, &mut contexts).await;
            }
            return Ok(Discovery {
                models,
                contexts,
                reasoning,
                verified: true,
            });
        }
    }
    Err(t!("模型列表分页过多", "The model list has too many pages").into())
}

/// What Ollama's `show` tells of each model it lists: embedding models, which cannot
/// chat, are left out; models that call tools come first, so the one picked by default
/// works in a workspace; vision models are known to take pictures; and a model trained
/// on a shorter window than the service's fallback gets its own, as Ollama would
/// otherwise be asked for more context than the model was trained on. A model it says
/// nothing about, as an older Ollama does, is left as it was.
async fn ollama_details(
    settings: &Settings,
    codec: &Codec,
    http: &reqwest::Client,
    models: &mut Vec<String>,
    contexts: &mut ModelContexts,
) {
    let fallback = settings.connection.fallback_window();
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    let mut tools = HashSet::new();
    let mut embedding = HashSet::new();
    for id in models.iter().take(128) {
        let Some(left) = deadline.checked_duration_since(std::time::Instant::now()) else {
            break;
        };
        let Some(details) =
            ollama_show(settings, codec, http, id, left.min(Duration::from_secs(3))).await
        else {
            continue;
        };
        let capabilities = details["capabilities"]
            .as_array()
            .map(|list| list.iter().filter_map(Value::as_str).collect::<Vec<_>>());
        if let Some(capabilities) = &capabilities {
            if !capabilities.contains(&"completion") && capabilities.contains(&"embedding") {
                embedding.insert(id.clone());
                continue;
            }
            if capabilities.contains(&"tools") {
                tools.insert(id.clone());
            }
        }
        let trained = details["model_info"]["general.architecture"]
            .as_str()
            .and_then(|architecture| {
                details["model_info"][format!("{architecture}.context_length")].as_u64()
            });
        let images = capabilities.as_ref().map(|list| list.contains(&"vision"));
        if trained.is_none() && images.is_none() {
            continue;
        }
        let window = trained.map_or(fallback as u64, |trained| trained.min(fallback as u64));
        if let Some(mut context) = crate::domain::model::ModelContext::new(
            window,
            None,
            crate::domain::model::ContextSource::Service,
        ) {
            context.images = images;
            contexts.insert(id.clone(), context);
        }
    }
    models.retain(|id| !embedding.contains(id));
    // Stable: each group keeps its order.
    models.sort_by_key(|id| !tools.contains(id));
}

async fn ollama_show(
    settings: &Settings,
    codec: &Codec,
    http: &reqwest::Client,
    model: &str,
    timeout: Duration,
) -> Option<Value> {
    let path = super::native::wire::path(&codec.connection, codec.api, "show");
    let request = transport::authenticate(
        http.post(endpoint(settings, &path).ok()?)
            .json(&json!({"model":model})),
        &codec.auth(),
        settings,
    )
    .ok()?
    .timeout(timeout);
    let response = transport::send(request).await.ok()?;
    if !response.status().is_success() {
        return None;
    }
    transport::read_json(response).await.ok()
}

fn parse_fallback(page: Page) -> Result<Discovery> {
    let models = page
        .models
        .iter()
        .filter_map(|m| m["id"].as_str().map(str::to_owned))
        .fold(Vec::new(), |mut models: Vec<String>, id| {
            if !models.contains(&id) {
                models.push(id);
            }
            models
        });
    Ok(Discovery {
        models,
        contexts: Default::default(),
        reasoning: Default::default(),
        verified: false,
    })
}
