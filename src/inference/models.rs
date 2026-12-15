use super::{
    Result,
    errors::{http_error, service_message},
    protocol::request_body,
    transport::{client, read_json, send_chat_request},
};
use crate::domain::{
    Message, Role, Settings,
    model::{ContextSource, ModelContext, ModelContexts},
};
use serde_json::Value;
use std::time::Duration;

mod catalog;
pub(crate) use catalog::{CATALOG_URL, cached_contexts, enrich_models};

#[derive(Debug)]
pub(crate) struct Discovery {
    pub models: Vec<String>,
    pub contexts: ModelContexts,
    pub reasoning: std::collections::BTreeMap<String, crate::domain::settings::ReasoningProfile>,
    pub verified: bool,
    /// The `owned_by` every listed model names, by which a server of one's own is known
    /// for what it is, as llama.cpp's (`llamacpp`), vLLM or SGLang: the ports they
    /// listen on are taken by many other programs.
    pub owner: Option<String>,
}

#[cfg(test)]
thread_local! {
    /// A usual address and its other region's, in place of every provider's, for tests.
    pub(crate) static TEST_REGIONS: std::cell::RefCell<Option<(String, String)>> =
        const { std::cell::RefCell::new(None) };
}

/// The provider's usual address and the one in its other region.
fn regions(provider: crate::domain::settings::Provider) -> Option<(String, String)> {
    #[cfg(test)]
    if let Some(regions) = TEST_REGIONS.with(|regions| regions.borrow().clone()) {
        return Some(regions);
    }
    let other = provider.other_region()?;
    Some((provider.base_url().to_owned(), other.to_owned()))
}

/// Where else to look for the service when its address refuses the key or cannot be
/// reached: its provider's address in the other region, when it uses the preset's and
/// the provider keeps accounts apart by region; and, with `typed`, `/v1` on the same
/// server, when the address names a server alone, as people often give an OpenAI-style
/// service. That is only for a test the user asked for: models are loaded while the
/// address is being typed, and `/v1` added then would be typed a second time.
fn other_addresses(settings: &Settings, typed: bool) -> Vec<Settings> {
    let base = super::transport::base_address(&settings.base_url);
    let mut addresses = Vec::new();
    if let Some((usual, other)) = regions(settings.provider)
        && base == usual
    {
        addresses.push(other);
    }
    use crate::domain::settings::ApiProtocol;
    let protocol = match settings.connection.protocol {
        ApiProtocol::Auto => settings.provider.protocol(),
        pinned => pinned,
    };
    // Gemini's and Ollama's addresses end in their own paths, not `/v1`.
    let versioned = !matches!(protocol, ApiProtocol::Gemini | ApiProtocol::Ollama);
    if typed
        && versioned
        && reqwest::Url::parse(base).is_ok_and(|url| url.path() == "/" && url.host().is_some())
    {
        addresses.push(format!("{base}/v1"));
    }
    addresses
        .into_iter()
        .map(|address| {
            let mut moved = settings.clone();
            moved.connection.base_url = address;
            moved
        })
        .collect()
}

/// The models the service lists. One whose address refuses the key, or cannot be
/// reached, is looked for where `other_addresses` says: the address that worked comes
/// back with them.
pub(crate) async fn fetch_models(settings: &Settings) -> Result<(Discovery, Option<String>)> {
    let error = match discover(settings).await {
        Ok(discovery) => return Ok((discovery, None)),
        Err(error) => error,
    };
    for moved in other_addresses(settings, false) {
        if let Ok(discovery) = discover(&moved).await
            && discovery.verified
        {
            return Ok((discovery, Some(moved.connection.base_url)));
        }
    }
    Err(error)
}

/// Checks that the service answers with this key, at its other addresses too, as
/// `fetch_models` does: the address that worked there comes back.
pub(crate) async fn test_connection(settings: &Settings) -> Result<Option<String>> {
    let error = match probe(settings).await {
        Ok(()) => return Ok(None),
        Err(error) => error,
    };
    for moved in other_addresses(settings, true) {
        if probe(&moved).await.is_ok() {
            return Ok(Some(moved.connection.base_url));
        }
    }
    Err(error)
}

async fn probe(settings: &Settings) -> Result<()> {
    let discovery = match discover(settings).await {
        Ok(discovery) => discovery,
        // A service that lists no models is tried with one named by hand.
        Err(_) if !settings.custom_model_names().is_empty() => Discovery {
            models: settings.custom_model_names(),
            contexts: Default::default(),
            reasoning: Default::default(),
            verified: false,
            owner: None,
        },
        Err(error) => return Err(error),
    };
    if discovery.verified {
        // A server with nothing to chat with, as Ollama before a model is pulled, says
        // what to do instead of passing and leaving an empty model menu.
        if discovery.models.is_empty() && settings.custom_model_names().is_empty() {
            return Err(t!(
                "已连接，但这个服务还没有模型。Ollama 先运行 ollama pull qwen3；LM Studio 先下载并加载一个模型；也可以在“高级连接 → 自定义模型”里填写模型名。",
                "Connected, but this service has no models yet. For Ollama, run ollama pull qwen3 first; in LM Studio, download and load a model; or name one under Advanced connection → Custom models."
            )
            .into());
        }
        return Ok(());
    }
    // A public catalog cannot verify credentials. Services without /models
    // need a small authenticated request when the user explicitly tests them.
    let mut probe = settings.clone();
    if probe.model.is_empty() {
        // A model named by hand is one the user knows to work.
        probe.model = settings
            .custom_model_names()
            .into_iter()
            .chain(discovery.models)
            .next()
            .ok_or(t!("请先选择模型", "Select a model first"))?;
    }
    probe.max_output_tokens = Some(32);
    let model = probe.model.clone();
    probe.reasoning_profiles.insert(
        model,
        crate::domain::settings::ReasoningProfile::empty(
            crate::domain::settings::ReasoningKind::OpenAi,
        ),
    );
    let mut body = request_body(
        &probe,
        &[Message {
            replay: None,
            attachments: Vec::new(),
            role: Role::User,
            content: "Hi".into(),
            reasoning_content: None,
        }],
    );
    body["stream"] = Value::Bool(false);
    body.as_object_mut().unwrap().remove("stream_options");
    let (mut value, mut codec) = tokio::time::timeout(
        Duration::from_secs(settings.requests.response_seconds),
        async {
            let (response, codec) = send_chat_request(&client(&probe)?, &probe, &body).await?;
            if !response.status().is_success() {
                return Err(http_error(response, &super::errors::Secrets::of(&probe)).await);
            }
            read_json(response).await.map(|value| (value, codec))
        },
    )
    .await
    .map_err(|_| {
        t!(
            "连接测试超时，请检查模型服务",
            "The connection test timed out; check the model service"
        )
        .to_owned()
    })??;
    value = codec.complete(value)?;
    if value.get("error").is_some_and(|error| !error.is_null()) {
        return Err(super::errors::error_detail(
            &service_message(&value)
                .unwrap_or(t!("连接测试失败", "The connection test failed").into()),
            &super::errors::Secrets::of(&probe),
        ));
    }
    let valid = codec.complete_done == Some(true)
        && value
            .pointer("/choices/0/message")
            .is_some_and(Value::is_object);
    if !valid {
        return Err(t!(
            "服务未返回有效的模型响应，无法确认连接成功",
            "The service returned no valid model response, so the connection could not be confirmed"
        )
        .into());
    }
    Ok(())
}

async fn discover(settings: &Settings) -> Result<Discovery> {
    super::codec::discover(settings).await
}

pub(super) fn native_context(model: &Value) -> Option<ModelContext> {
    let input = model["max_input_tokens"].as_u64();
    let window = model["context_length"].as_u64()?;
    let mut context = ModelContext::new(window, input, ContextSource::Service)?;
    context.price = crate::domain::model::Price::from_catalog(&model["janus_price"]);
    context.images = model["janus_images"].as_bool();
    context.output = ModelContext::output_limit(model["janus_output"].as_u64());
    Some(context)
}

pub(super) fn reasoning_profile(
    model: &Value,
) -> Option<crate::domain::settings::ReasoningProfile> {
    serde_json::from_value(model.get("janus_reasoning_profile")?.clone()).ok()
}
