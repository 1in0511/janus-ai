use super::Result;
use crate::domain::{Settings, settings::ProxyMode};
use reqwest::{Client, Url};
use serde_json::Value;
use std::time::Duration;

pub(crate) fn endpoint(base: &str, path: &str) -> Result<Url> {
    let url = Url::parse(base.trim()).map_err(|_| "请输入完整的 API 根地址".to_string())?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err("API 地址需为 HTTP(S) 地址，不包含账号、查询参数或片段".into());
    }
    Url::parse(&format!("{}/{}", base.trim().trim_end_matches('/'), path))
        .map_err(|_| "API 地址不正确".into())
}

pub(super) fn authenticate(
    request: reqwest::RequestBuilder,
    auth: &super::wire_types::Auth,
    settings: &Settings,
) -> Result<reqwest::RequestBuilder> {
    validate_header(&auth.header)?;
    let mut request = request;
    for (name, value) in &auth.headers {
        validate_header(name)?;
        if value.len() > 8192 {
            return Err("协议请求头过长".into());
        }
        request = request.header(name, value);
    }
    if !settings.api_key.is_empty() {
        let mut value =
            reqwest::header::HeaderValue::from_str(&format!("{}{}", auth.prefix, settings.api_key))
                .map_err(|_| "认证请求头的值无效".to_string())?;
        value.set_sensitive(true);
        request = request.header(&auth.header, value);
    }
    Ok(request)
}

pub(super) fn client(settings: &Settings) -> Result<Client> {
    if !settings.service_available(&settings.connection) {
        return Err("提供商已停用或卸载，或连接地址无效".into());
    }
    client_for(settings, &settings.base_url)
}

pub(crate) fn client_for(settings: &Settings, target: &str) -> Result<Client> {
    let mut builder = Client::builder()
        .connect_timeout(Duration::from_secs(settings.requests.connect_seconds))
        .redirect(reqwest::redirect::Policy::none());
    let loopback = Url::parse(target).ok().is_some_and(|url| {
        url.host_str().is_some_and(|host| {
            host.eq_ignore_ascii_case("localhost")
                || host
                    .trim_matches(['[', ']'])
                    .parse::<std::net::IpAddr>()
                    .is_ok_and(|ip| ip.is_loopback())
        })
    });
    if loopback {
        builder = builder.no_proxy();
    } else {
        builder = match settings.network.for_model() {
            ProxyMode::Auto => builder,
            ProxyMode::Direct => builder.no_proxy(),
            ProxyMode::Custom => {
                settings.network.validate()?;
                builder.no_proxy().proxy(
                    reqwest::Proxy::all(settings.network.proxy_url.trim())
                        .map_err(|_| "代理地址无效")?,
                )
            }
        };
    }
    builder.build().map_err(|_| "无法初始化网络客户端".into())
}

pub(super) fn connection_error(error: reqwest::Error) -> String {
    if error.is_timeout() {
        "请求超时，可以重试或检查模型服务。".into()
    } else if error.is_body() || error.is_decode() {
        "与模型服务的连接中断，可以重试或检查网络和代理。".into()
    } else {
        "无法连接模型服务，请检查 API 地址、网络和代理。".into()
    }
}

/// Observe the same encoded request that the network client will send.
pub(super) async fn send(request: reqwest::RequestBuilder) -> reqwest::Result<reqwest::Response> {
    let (client, request) = request.build_split();
    let request = request?;
    crate::trace::record(&request);
    client.execute(request).await
}

pub(super) async fn send_chat_request(
    http: &Client,
    settings: &Settings,
    body: &Value,
) -> super::recovery::Result<(reqwest::Response, super::codec::Codec)> {
    let settings_for_codec = settings.clone();
    let body_for_codec = body.clone();
    let (codec, wire) = tokio::task::spawn_blocking(move || {
        let mut codec = super::codec::Codec::new(&settings_for_codec)?;
        let wire = codec.request(&settings_for_codec, &body_for_codec)?;
        Ok::<_, String>((codec, wire))
    })
    .await
    .map_err(|_| "模型协议执行线程中断")??;
    let response = send_wire(http, settings, &codec, wire).await?;
    Ok((response, codec))
}
pub(super) async fn send_wire(
    http: &Client,
    settings: &Settings,
    codec: &super::codec::Codec,
    wire: crate::inference::wire_types::WireRequest,
) -> super::recovery::Result<reqwest::Response> {
    let url = super::codec::endpoint(settings, &wire.path)?;
    let request = http.post(url).header(
        "Accept",
        match wire.framing {
            crate::inference::wire_types::Framing::Ndjson => "application/x-ndjson",
            crate::inference::wire_types::Framing::Json => "application/json",
            crate::inference::wire_types::Framing::Sse => "text/event-stream",
        },
    );
    // Gateways that front the Responses API route the prompt cache by this header
    // together with `prompt_cache_key`; with the body field alone nothing was cached.
    let request = match wire.body.get("prompt_cache_key").and_then(Value::as_str) {
        Some(key) => request.header("session-id", key),
        None => request,
    };
    let request = authenticate(request.json(&wire.body), &codec.auth(), settings)?;
    let response = tokio::time::timeout(
        Duration::from_secs(settings.requests.response_seconds),
        send(request),
    )
    .await
    .map_err(|_| super::recovery::Failure::transient("模型协议请求响应超时"))?
    .map_err(super::recovery::Failure::connection)?;
    if response.status().is_success() {
        codec.remember();
    }
    Ok(response)
}

pub(super) async fn read_json(mut response: reqwest::Response) -> Result<Value> {
    let mut bytes = Vec::new();
    while let Some(chunk) = next_chunk(&mut response).await? {
        if bytes.len() + chunk.len() > 1_048_576 {
            return Err("响应超过 1 MiB".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).map_err(|_| "服务返回了无法解析的 JSON".into())
}

pub(super) async fn next_chunk(
    response: &mut reqwest::Response,
) -> super::recovery::Result<Option<Vec<u8>>> {
    response
        .chunk()
        .await
        .map(|chunk| chunk.map(|bytes| bytes.to_vec()))
        .map_err(super::recovery::Failure::connection)
}

pub(super) fn validate_header(key: &str) -> Result<()> {
    let name =
        reqwest::header::HeaderName::from_bytes(key.as_bytes()).map_err(|_| "请求头名称无效")?;
    if [
        "host",
        "content-length",
        "transfer-encoding",
        "connection",
        "cookie",
    ]
    .contains(&name.as_str())
    {
        return Err("模型协议不能覆盖传输控制或 Cookie 请求头".into());
    }
    Ok(())
}
