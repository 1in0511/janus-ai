mod aliases;
mod matching;
mod reasoning;
#[cfg(test)]
mod tests;

use crate::{
    domain::{
        Settings,
        model::{ContextSource, ModelContext, ModelContexts, Price},
        now,
    },
    inference::{Result, transport::client_for},
};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    sync::{Arc, OnceLock},
    time::{Duration, Instant},
};
use tokio::sync::Mutex;

pub(crate) const CATALOG_URL: &str = "https://models.dev/api.json";
const TTL: Duration = Duration::from_secs(24 * 60 * 60);

struct ProviderCatalog {
    api: Option<String>,
    contexts: ModelContexts,
    reasoning: BTreeMap<String, Value>,
}

struct Catalog(BTreeMap<String, ProviderCatalog>);

impl Catalog {
    fn parse(value: &Value) -> Result<Self> {
        let providers = value.as_object().ok_or(t!(
            "模型信息目录格式无效",
            "The model information catalog is not in the expected format"
        ))?;
        let mut catalog = BTreeMap::new();
        for (provider, value) in providers {
            let Some(models) = value["models"].as_object() else {
                continue;
            };
            let contexts: ModelContexts = models
                .iter()
                .filter_map(|(name, value)| {
                    let limit = &value["limit"];
                    let mut context = ModelContext::new(
                        limit["context"].as_u64()?,
                        limit["input"].as_u64(),
                        ContextSource::ModelsDev,
                    )?;
                    context.price = Price::from_catalog(&value["cost"]);
                    context.output = ModelContext::output_limit(limit["output"].as_u64());
                    context.images = value["modalities"]["input"]
                        .as_array()
                        .map(|kinds| kinds.iter().any(|kind| kind == "image"));
                    Some((name.clone(), context))
                })
                .collect();
            if !contexts.is_empty() {
                catalog.insert(
                    provider.clone(),
                    ProviderCatalog {
                        api: value["api"].as_str().map(str::to_owned),
                        contexts,
                        reasoning: models
                            .iter()
                            .filter(|(_, value)| value.get("reasoning").is_some())
                            .map(|(id, value)| {
                                (
                                    id.clone(),
                                    serde_json::json!({
                                        "canonical_model_id": value["canonical_model_id"],
                                        "reasoning": value["reasoning"],
                                        "reasoning_options": value["reasoning_options"]
                                    }),
                                )
                            })
                            .collect(),
                    },
                );
            }
        }
        if catalog.is_empty() {
            return Err(t!("模型信息目录为空", "The model information catalog is empty").into());
        }
        Ok(Self(catalog))
    }
}

struct CachedCatalog {
    url: String,
    loaded: Instant,
    catalog: Arc<Catalog>,
}

async fn fetch(settings: &Settings, url: &str) -> Result<Arc<Catalog>> {
    static CACHE: OnceLock<Mutex<Option<CachedCatalog>>> = OnceLock::new();
    let mut cache = CACHE.get_or_init(|| Mutex::new(None)).lock().await;
    if let Some(entry) = cache
        .as_ref()
        .filter(|entry| entry.url == url && entry.loaded.elapsed() < TTL)
    {
        return Ok(entry.catalog.clone());
    }
    let result = async {
        // This public request deliberately has no model-service authentication.
        // Use the catalog's destination for proxy routing, even for local models.
        let request = client_for(settings, url)?
            .get(url)
            .timeout(Duration::from_secs(15));
        let mut response = crate::inference::transport::send(request)
            .await
            .map_err(|_| {
                t!(
                    "模型信息目录下载失败",
                    "Could not download the model information catalog"
                )
            })?
            .error_for_status()
            .map_err(|_| {
                t!(
                    "模型信息目录暂不可用",
                    "The model information catalog is unavailable for now"
                )
            })?;
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| {
            t!(
                "模型信息目录读取失败",
                "Could not read the model information catalog"
            )
        })? {
            if bytes.len() + chunk.len() > 16 * 1024 * 1024 {
                return Err(t!(
                    "模型信息目录过大",
                    "The model information catalog is too large"
                )
                .into());
            }
            bytes.extend_from_slice(&chunk);
        }
        let value: Value = serde_json::from_slice(&bytes).map_err(|_| {
            t!(
                "模型信息目录格式无效",
                "The model information catalog is not in the expected format"
            )
        })?;
        Catalog::parse(&value).map(Arc::new)
    }
    .await;
    match result {
        Ok(catalog) => {
            *cache = Some(CachedCatalog {
                url: url.into(),
                loaded: Instant::now(),
                catalog: catalog.clone(),
            });
            Ok(catalog)
        }
        Err(error) => Err(error),
    }
}

pub(crate) fn cached_contexts(
    settings: &Settings,
    names: &[String],
    native: &ModelContexts,
) -> ModelContexts {
    names
        .iter()
        .filter_map(|name| {
            native
                .get(name)
                .or_else(|| settings.model_contexts.get(name))
                .filter(|context| context.valid())
                .map(|context| (name.clone(), context.clone()))
        })
        .collect()
}

async fn enrich_contexts(
    settings: &Settings,
    names: &[String],
    native: &ModelContexts,
    url: &str,
    downloaded: Option<Arc<Catalog>>,
) -> (ModelContexts, u64) {
    let mut contexts = cached_contexts(settings, names, native);
    // A service's own list rarely says whether a model takes images, how long a reply it
    // writes, or what it costs; the catalog does.
    if let Some(catalog) = &downloaded {
        for (name, context) in contexts.iter_mut() {
            if context.source != ContextSource::Service {
                continue;
            }
            if (context.images.is_none() || context.output.is_none())
                && let Some(found) = catalog.lookup(name)
            {
                context.images = context.images.or(found.images);
                context.output = context.output.or(found.output);
            }
            // Only what this service charges: one on this computer costs nothing.
            if context.price.is_none() {
                context.price = catalog.price(settings, name);
            }
        }
    }
    let updated = settings.model_contexts_updated_at;
    if names.is_empty() || names.iter().all(|name| native.contains_key(name)) {
        return (contexts, now());
    }
    // Local Ollama context is configured by num_ctx; cloud model specifications
    // do not describe the local runtime's actual allocation.
    if !settings.auto_context_window || !crate::inference::codec::catalog_policy(settings).0 {
        return (contexts, updated);
    }
    if updated > 0
        && updated <= now()
        && now() - updated < TTL.as_secs()
        && names
            .iter()
            .all(|name| settings.known_models.contains(name))
        && names.iter().all(|name| contexts.contains_key(name))
        // Contexts saved before prices and image support were kept are looked up again.
        && contexts.values().all(|context| {
            context.images.is_some()
                || !matches!(
                    context.source,
                    ContextSource::ModelsDev | ContextSource::ModelsDevAlias
                )
        })
    {
        return (contexts, updated);
    }
    let catalog = match downloaded {
        Some(catalog) => catalog,
        None => match fetch(settings, url).await {
            Ok(catalog) => catalog,
            Err(_) => return (contexts, updated),
        },
    };
    for name in names.iter().filter(|name| !native.contains_key(*name)) {
        if let Some(mut context) = catalog.lookup(name) {
            context.price = catalog.price(settings, name).or(context.price);
            contexts.insert(name.clone(), context);
        } else if contexts.get(name).is_some_and(|context| {
            matches!(
                context.source,
                ContextSource::ModelsDev | ContextSource::ModelsDevAlias
            )
        }) {
            contexts.remove(name);
        }
    }
    (contexts, now())
}

/// Enrich both capabilities from the same authenticated-free catalog download.
/// The service's native capabilities are merged afterwards by the caller.
pub(crate) async fn enrich_models(
    settings: &Settings,
    names: &[String],
    native: &ModelContexts,
    url: &str,
) -> (
    ModelContexts,
    BTreeMap<String, crate::domain::settings::ReasoningProfile>,
    u64,
) {
    let mut profiles: BTreeMap<_, _> = settings
        .reasoning_profiles
        .iter()
        .filter(|(name, _)| names.contains(name))
        .map(|(name, profile)| (name.clone(), profile.clone()))
        .collect();
    if names.is_empty() || !crate::inference::codec::catalog_policy(settings).0 {
        return (
            cached_contexts(settings, names, native),
            profiles,
            settings.model_contexts_updated_at,
        );
    }
    let Ok(catalog) = fetch(settings, url).await else {
        return (
            cached_contexts(settings, names, native),
            profiles,
            settings.model_contexts_updated_at,
        );
    };
    for name in names {
        if let Some(profile) = catalog.reasoning(settings, name) {
            profiles.insert(name.clone(), profile);
        }
    }
    // Keep this request's catalog for both passes: another service may replace
    // the shared cache between reasoning and context enrichment.
    let (contexts, updated) = enrich_contexts(settings, names, native, url, Some(catalog)).await;
    (contexts, profiles, updated)
}
