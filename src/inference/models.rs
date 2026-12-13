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

/// `settings` at its provider's address in the other region, when it uses the preset's
/// usual address and the provider keeps accounts apart by region.
fn other_region(settings: &Settings) -> Option<Settings> {
    let (usual, other) = regions(settings.provider)?;
    if settings.base_url.trim().trim_end_matches('/') != usual {
        return None;
    }
    let mut moved = settings.clone();
    moved.connection.base_url = other;
    Some(moved)
}

/// The models the service lists. One whose usual address refuses the key, or cannot be
/// reached, is tried in its other region: the address that worked comes back with them.
pub(crate) async fn fetch_models(settings: &Settings) -> Result<(Discovery, Option<String>)> {
    let error = match discover(settings).await {
        Ok(discovery) => return Ok((discovery, None)),
        Err(error) => error,
    };
    if let Some(moved) = other_region(settings)
        && let Ok(discovery) = discover(&moved).await
        && discovery.verified
    {
        return Ok((discovery, Some(moved.connection.base_url)));
    }
    Err(error)
}

/// Checks that the service answers with this key, in the other region too, as
/// `fetch_models` does: the address that worked there comes back.
pub(crate) async fn test_connection(settings: &Settings) -> Result<Option<String>> {
    let error = match probe(settings).await {
        Ok(()) => return Ok(None),
        Err(error) => error,
    };
    if let Some(moved) = other_region(settings)
        && probe(&moved).await.is_ok()
    {
        return Ok(Some(moved.connection.base_url));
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
        },
        Err(error) => return Err(error),
    };
    if discovery.verified {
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
            service_message(&value).unwrap_or(t!("连接测试失败", "The connection test failed")),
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
    Some(context)
}

pub(super) fn reasoning_profile(
    model: &Value,
) -> Option<crate::domain::settings::ReasoningProfile> {
    serde_json::from_value(model.get("janus_reasoning_profile")?.clone()).ok()
}
