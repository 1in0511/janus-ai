use super::{Codec, Result, endpoint, transport};
use crate::{
    domain::{Settings, model::ModelContexts, settings::ReasoningProfile},
    inference::{
        errors::{Secrets, http_error},
        models::{Discovery, native_context},
    },
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    time::Duration,
};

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
    let mut reasoning = BTreeMap::new();
    // The owner every model names, while they all name the same one.
    let mut owners = HashSet::new();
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
            owners.insert(model["janus_owner"].as_str().map(str::to_owned));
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
            let owner = match owners.into_iter().collect::<Vec<_>>().as_slice() {
                [Some(owner)] => Some(owner.clone()),
                _ => None,
            };
            // llama.cpp's server says what it runs at /props.
            let llama_cpp = owner.as_deref() == Some("llamacpp");
            let described = match codec.api {
                super::native::model::Api::Ollama => {
                    ollama_details(settings, &codec, &http, &models).await
                }
                _ if llama_cpp => llama_cpp_details(settings, &codec, &http, &models).await,
                super::native::model::Api::Chat if lm_studio_like(settings) => {
                    lm_studio_details(settings, &codec, &http).await
                }
                _ => HashMap::new(),
            };
            describe(
                described,
                settings.connection.fallback_window(),
                &mut models,
                &mut contexts,
                &mut reasoning,
            );
            return Ok(Discovery {
                models,
                contexts,
                reasoning,
                verified: true,
                owner,
            });
        }
    }
    Err(t!("模型列表分页过多", "The model list has too many pages").into())
}

/// What a local server tells of a model beyond its name.
#[derive(Default)]
struct Described {
    /// An embedding model, which cannot chat.
    embedding: bool,
    tools: bool,
    /// Whether the server takes tools with it at all, where it says so: Ollama refuses
    /// them for a model without the capability, while LM Studio prompts any model.
    calls: Option<bool>,
    images: Option<bool>,
    /// Its window as the server runs it, or as it was trained, within the fallback.
    window: Option<u64>,
    /// How it is told to think, where the server says whether it does: a model that
    /// does not think gets a profile with no levels, so it is offered none.
    reasoning: Option<ReasoningProfile>,
}

/// Uses what a local server described: embedding models are left out; models that call
/// tools come first, so the one picked by default works in a workspace; vision models
/// are known to take pictures; and a model is given the window the server runs it with,
/// or the one it was trained on where that is shorter than the fallback; a model is
/// told to think only where the server says it does. A model the server says nothing
/// about, as an older one does, is left as it was.
fn describe(
    described: HashMap<String, Described>,
    fallback: u32,
    models: &mut Vec<String>,
    contexts: &mut ModelContexts,
    reasoning: &mut BTreeMap<String, ReasoningProfile>,
) {
    use crate::domain::model::{ContextSource, ModelContext};
    for (id, model) in &described {
        if let Some(profile) = model.reasoning.as_ref().filter(|_| !model.embedding) {
            reasoning.insert(id.clone(), profile.clone());
        }
        if model.embedding
            || model.window.is_none() && model.images.is_none() && model.calls.is_none()
        {
            continue;
        }
        let window = model.window.unwrap_or(fallback as u64);
        if let Some(mut context) = ModelContext::new(window, None, ContextSource::Service) {
            context.images = model.images;
            context.tools = model.calls;
            contexts.insert(id.clone(), context);
        }
    }
    models.retain(|id| !described.get(id).is_some_and(|model| model.embedding));
    // Stable: each group keeps its order.
    models.sort_by_key(|id| !described.get(id).is_some_and(|model| model.tools));
}

/// What Ollama's `show` tells of each model it lists, within 10 s in all.
async fn ollama_details(
    settings: &Settings,
    codec: &Codec,
    http: &reqwest::Client,
    models: &[String],
) -> HashMap<String, Described> {
    let fallback = settings.connection.fallback_window() as u64;
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    let mut described = HashMap::new();
    for id in models.iter().take(128) {
        let Some(left) = deadline.checked_duration_since(std::time::Instant::now()) else {
            break;
        };
        let path = super::native::wire::path(&codec.connection, codec.api, "show");
        let body = json!({"model":id});
        let Some(details) = local_json(settings, codec, http, &path, Some(body), left).await else {
            continue;
        };
        let capabilities: Option<Vec<&str>> = details["capabilities"]
            .as_array()
            .map(|list| list.iter().filter_map(Value::as_str).collect());
        let has = |name: &str| {
            capabilities
                .as_ref()
                .is_some_and(|list| list.contains(&name))
        };
        let architecture = details["model_info"]["general.architecture"].as_str();
        let trained = architecture.and_then(|architecture| {
            details["model_info"][format!("{architecture}.context_length")].as_u64()
        });
        // Ollama refuses `think` from a model that does not think; gpt-oss takes a level
        // where the others take true or false.
        let reasoning = capabilities.as_ref().map(|_| {
            use crate::domain::settings::{ReasoningEffort::*, ReasoningKind::*};
            let gpt_oss = architecture.is_some_and(|name| name.replace('-', "") == "gptoss")
                || id.to_ascii_lowercase().contains("gpt-oss");
            let (kind, levels) = if !has("thinking") {
                (OllamaToggle, Vec::new())
            } else if gpt_oss {
                (OllamaLevel, vec![Low, Medium, High])
            } else {
                (OllamaToggle, vec![Off, On])
            };
            ReasoningProfile {
                kind,
                levels,
                budget: None,
                controls: Default::default(),
                default: None,
            }
        });
        described.insert(
            id.clone(),
            Described {
                embedding: has("embedding") && !has("completion"),
                tools: has("tools"),
                calls: capabilities.as_ref().map(|_| has("tools")),
                images: capabilities.as_ref().map(|_| has("vision")),
                window: trained.map(|trained| trained.min(fallback)),
                reasoning,
            },
        );
    }
    described
}

/// What llama.cpp's server tells of the one model it runs: the context a request may
/// fill, as it was started with (`-c`), and whether it takes images (`--mmproj`). A
/// server started with a shorter context than the model was trained on would otherwise
/// refuse the first long request. A router serving several models is left as it is.
async fn llama_cpp_details(
    settings: &Settings,
    codec: &Codec,
    http: &reqwest::Client,
    models: &[String],
) -> HashMap<String, Described> {
    let [model] = models else {
        return HashMap::new();
    };
    let wait = Duration::from_secs(3);
    let Some(props) = local_json(settings, codec, http, "/props", None, wait).await else {
        return HashMap::new();
    };
    let described = Described {
        window: props
            .pointer("/default_generation_settings/n_ctx")
            .and_then(Value::as_u64)
            .filter(|window| *window > 0),
        images: props.pointer("/modalities/vision").and_then(Value::as_bool),
        ..Default::default()
    };
    HashMap::from([(model.clone(), described)])
}

/// Whether the service may be LM Studio, which describes its models through its own
/// API beside the OpenAI one: an OpenAI-compatible address on this computer, or at LM
/// Studio's usual port.
fn lm_studio_like(settings: &Settings) -> bool {
    let base = &settings.connection.base_url;
    settings.connection.provider == crate::domain::settings::Provider::OpenAi
        && (transport::loopback(base)
            || reqwest::Url::parse(base).is_ok_and(|url| url.port() == Some(1234)))
}

/// How LM Studio takes a model's reasoning options, sent as `reasoning_effort`, the
/// only form its Chat Completions honour: "off" as "none" and "on" as any level, which
/// it takes as on. A model with one option, such as DeepSeek R1, which always thinks,
/// or none is offered no setting.
fn lm_studio_reasoning(reasoning: &Value) -> ReasoningProfile {
    use crate::domain::settings::{ReasoningEffort::*, ReasoningKind::EffortOnly};
    let allowed: Vec<&str> = reasoning["allowed_options"]
        .as_array()
        .map(|list| list.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let mut levels: Vec<_> = [Off, Minimal, Low, Medium, High, Xhigh]
        .into_iter()
        .filter(|level| allowed.contains(&if *level == Off { "off" } else { level.value() }))
        .collect();
    if allowed.contains(&"on") && levels.iter().all(|level| *level == Off) {
        levels.push(On);
    }
    if levels.len() < 2 {
        levels.clear();
    }
    let default = levels
        .iter()
        .copied()
        .find(|level| *level > On && reasoning["default"] == level.value());
    ReasoningProfile {
        kind: EffortOnly,
        levels,
        budget: None,
        controls: Default::default(),
        default,
    }
}

/// What LM Studio's own API tells of its models: version 1 (LM Studio 0.4) names the
/// context each loaded model runs with, version 0 only the longest it takes. From 0.4.8
/// version 1 also names how each model can be told to think.
async fn lm_studio_details(
    settings: &Settings,
    codec: &Codec,
    http: &reqwest::Client,
) -> HashMap<String, Described> {
    let fallback = settings.connection.fallback_window() as u64;
    let wait = Duration::from_secs(3);
    let mut described = HashMap::new();
    if let Some(list) = local_json(settings, codec, http, "/api/v1/models", None, wait).await
        && let Some(models) = list["models"].as_array()
    {
        // A server that names the reasoning options of any model names them for all that
        // have some; an older one names none.
        let named = models
            .iter()
            .any(|model| model.pointer("/capabilities/reasoning").is_some());
        for model in models {
            let Some(key) = model["key"].as_str() else {
                continue;
            };
            let loaded = model.pointer("/loaded_instances/0/config/context_length");
            let longest = model["max_context_length"].as_u64();
            described.insert(
                key.to_owned(),
                Described {
                    embedding: model["type"] == "embedding",
                    tools: model["capabilities"]["trained_for_tool_use"] == true,
                    images: model["capabilities"]["vision"].as_bool(),
                    window: loaded
                        .and_then(Value::as_u64)
                        .or(longest.map(|longest| longest.min(fallback))),
                    reasoning: named
                        .then(|| lm_studio_reasoning(&model["capabilities"]["reasoning"])),
                    ..Default::default()
                },
            );
        }
        return described;
    }
    if let Some(list) = local_json(settings, codec, http, "/api/v0/models", None, wait).await
        && let Some(models) = list["data"].as_array()
    {
        for model in models {
            let Some(id) = model["id"].as_str() else {
                continue;
            };
            let kind = model["type"].as_str().unwrap_or_default();
            let loaded = model["loaded_context_length"].as_u64();
            let longest = model["max_context_length"].as_u64();
            described.insert(
                id.to_owned(),
                Described {
                    embedding: kind == "embeddings",
                    tools: false,
                    images: matches!(kind, "llm" | "vlm").then_some(kind == "vlm"),
                    window: loaded.or(longest.map(|longest| longest.min(fallback))),
                    ..Default::default()
                },
            );
        }
    }
    described
}

/// A JSON answer from the service at `path`, posting `body` if given; nothing when it
/// fails or does not answer within `wait`. A path starting with `/` is taken from the
/// server's root, past the base address's own path.
async fn local_json(
    settings: &Settings,
    codec: &Codec,
    http: &reqwest::Client,
    path: &str,
    body: Option<Value>,
    wait: Duration,
) -> Option<Value> {
    let url = match path.strip_prefix('/') {
        Some(_) => reqwest::Url::parse(&settings.connection.base_url)
            .ok()?
            .join(path)
            .ok()?,
        None => endpoint(settings, path).ok()?,
    };
    let request = match body {
        Some(body) => http.post(url).json(&body),
        None => http.get(url),
    };
    let request = transport::authenticate(request, &codec.auth(), settings)
        .ok()?
        .timeout(wait.min(Duration::from_secs(3)));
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
        owner: None,
    })
}
