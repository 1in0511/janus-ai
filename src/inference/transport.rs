use super::Result;
use crate::domain::{Settings, settings::ProxyMode};
use reqwest::{Client, Url};
use serde_json::Value;
use std::time::Duration;

/// Endpoints people paste as the base address, copied from a provider's example request:
/// requests go to the address before them.
const PASTED_ENDPOINTS: [&str; 4] = ["/chat/completions", "/responses", "/messages", "/models"];

/// `base` without a pasted endpoint at its end, or a trailing `/`.
pub(crate) fn base_address(base: &str) -> &str {
    let base = base.trim().trim_end_matches('/');
    PASTED_ENDPOINTS
        .iter()
        .find_map(|end| base.strip_suffix(end))
        .map_or(base, |base| base.trim_end_matches('/'))
}

pub(crate) fn endpoint(base: &str, path: &str) -> Result<Url> {
    let url = Url::parse(base.trim())
        .map_err(|_| t!("请输入完整的 API 根地址", "Enter the full API base URL").to_string())?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(t!(
            "API 根地址需为 HTTP(S) 地址，不包含账号、查询参数或片段",
            "The API URL must be an HTTP(S) URL without credentials, query or fragment"
        )
        .into());
    }
    Url::parse(&format!("{}/{}", base_address(base), path))
        .map_err(|_| t!("API 根地址不正确", "The API URL is not valid").into())
}

/// The header that lists the beta features a request uses.
pub(super) const BETA: &str = "anthropic-beta";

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
            return Err(t!(
                "协议请求头过长",
                "The protocol request headers are too long"
            )
            .into());
        }
        request = request.header(name, value);
    }
    let key = settings.key();
    if !key.is_empty() {
        let mut value = reqwest::header::HeaderValue::from_str(&format!("{}{}", auth.prefix, key))
            .map_err(|_| {
                t!(
                    "认证请求头的值无效",
                    "The authentication header value is not valid"
                )
                .to_string()
            })?;
        value.set_sensitive(true);
        request = request.header(&auth.header, value);
    }
    let mut headers = settings.request_headers().map_err(|error| {
        tf!(
            "{}（见“设置 → 模型服务 → 高级连接 → 请求头（JSON）”）",
            "{} (Settings → Model services → Advanced connection → Request headers (JSON))",
            error
        )
    })?;
    // The service's own headers replace the ones above, but features it lists are used
    // beside the one the request needs.
    if let Some(needed) = auth.headers.get(BETA)
        && let Some(own) = headers.get(BETA).and_then(|own| own.to_str().ok())
        && !own.is_empty()
        && let Ok(both) = format!("{own},{needed}").parse()
    {
        headers.insert(BETA, both);
    }
    Ok(request.headers(headers))
}

pub(super) fn client(settings: &Settings) -> Result<Client> {
    if !settings.service_available(&settings.connection) {
        return Err(t!(
            "这个模型服务未启用，或 API 根地址无效",
            "This model service is not enabled, or its API base URL is not valid"
        )
        .into());
    }
    client_for(settings, &settings.base_url)
}

/// Whether `target` is on this computer.
pub(super) fn loopback(target: &str) -> bool {
    Url::parse(target).ok().is_some_and(|url| {
        url.host_str().is_some_and(|host| {
            host.eq_ignore_ascii_case("localhost")
                || host
                    .trim_matches(['[', ']'])
                    .parse::<std::net::IpAddr>()
                    .is_ok_and(|ip| ip.is_loopback())
        })
    })
}

/// Whether `target` is a server of the user's own, on this computer or the local network,
/// such as vLLM, SGLang or llama.cpp: a server that renders the model's chat template.
pub(in crate::inference) fn self_hosted(target: &str) -> bool {
    loopback(target) || on_local_network(target)
}

/// Whether `target` is on a private or link-local network, a Tailscale address
/// (100.64.0.0/10), a `.local` name, or a name with no dots, as intranet names are.
fn on_local_network(target: &str) -> bool {
    Url::parse(target).ok().is_some_and(|url| match url.host() {
        Some(url::Host::Ipv4(ip)) => {
            let [first, second, ..] = ip.octets();
            ip.is_private() || ip.is_link_local() || first == 100 && second & 0xc0 == 64
        }
        Some(url::Host::Ipv6(ip)) => {
            let first = ip.segments()[0];
            first & 0xfe00 == 0xfc00 || first & 0xffc0 == 0xfe80
        }
        Some(url::Host::Domain(name)) => {
            let name = name.trim_end_matches('.').to_ascii_lowercase();
            name.ends_with(".local") || !name.contains('.')
        }
        None => false,
    })
}

/// How long to wait for a response to begin. A model run on the user's own computer or
/// local network, as Ollama's are, answers only once it has loaded and read the whole prompt, which on a
/// first request with a large model can take minutes; a service elsewhere answers at
/// once and streams the rest. A reply asked for `whole` begins only once it is written,
/// which a model that thinks first takes minutes for, wherever it runs.
fn response_wait(settings: &Settings, whole: bool) -> Duration {
    let local = settings.provider == crate::domain::settings::Provider::Ollama
        || loopback(&settings.base_url)
        || on_local_network(&settings.base_url);
    let seconds = settings.requests.response_seconds;
    Duration::from_secs(match local || whole {
        true => seconds.max(settings.requests.total_seconds),
        false => seconds,
    })
}

/// About how long sending `bytes` takes on a slow connection, of 64 KiB a second.
fn upload_time(bytes: usize) -> Duration {
    Duration::from_secs((bytes >> 16) as u64)
}

/// Whether `target` is reached without a proxy whatever is set for the internet. A model
/// server on the computer or the local network is, when the proxy is found on its own: one
/// from a shell profile or the system settings may not reach a server at home or in the
/// office.
pub(super) fn direct(settings: &Settings, target: &str) -> bool {
    let auto = settings.network.for_model() == ProxyMode::Auto;
    loopback(target) || auto && on_local_network(target)
}

/// The client for requests to `target`; see `connections`.
pub(crate) fn client_for(settings: &Settings, target: &str) -> Result<Client> {
    super::connections::client(settings, target, || new_client(settings, target))
}

fn new_client(settings: &Settings, target: &str) -> Result<Client> {
    let mut builder = Client::builder()
        .connect_timeout(Duration::from_secs(settings.requests.connect_seconds))
        .pool_idle_timeout(super::connections::IDLE)
        .redirect(reqwest::redirect::Policy::none());
    if direct(settings, target) {
        builder = builder.no_proxy();
    } else {
        builder = match settings.network.for_model() {
            ProxyMode::Auto => match crate::domain::settings::NetworkSettings::auto_proxies() {
                Some(proxies) => proxies
                    .into_iter()
                    .fold(builder.no_proxy(), |builder, proxy| builder.proxy(proxy)),
                None => builder,
            },
            ProxyMode::Direct => builder.no_proxy(),
            ProxyMode::Custom => {
                settings.network.validate()?;
                builder.no_proxy().proxy(
                    reqwest::Proxy::all(settings.network.proxy_url.trim())
                        .map_err(|_| t!("代理地址无效", "The proxy URL is not valid"))?,
                )
            }
        };
    }
    builder = settings.network.trust(builder)?;
    builder.build().map_err(|_| {
        t!(
            "无法初始化网络客户端",
            "Could not set up the network client"
        )
        .into()
    })
}

/// Why a request never got an answer, as far as the error chain tells.
#[derive(Debug, PartialEq)]
pub(super) enum Unreachable {
    TimedOut,
    Interrupted,
    Refused,
    UnknownHost,
    /// The service's certificate was not accepted; the detail says why.
    Certificate(String),
    /// Anything else, with the innermost error's own words when there are any.
    Other(Option<String>),
}

impl Unreachable {
    pub(super) fn of(error: &reqwest::Error) -> Self {
        if error.is_timeout() {
            return Self::TimedOut;
        }
        if error.is_body() || error.is_decode() {
            return Self::Interrupted;
        }
        Self::from_causes(std::error::Error::source(error))
    }

    /// Reads the chain of causes below the client's own error.
    pub(super) fn from_causes(mut source: Option<&(dyn std::error::Error + 'static)>) -> Self {
        let mut innermost = None;
        while let Some(cause) = source {
            if let Some(io) = cause.downcast_ref::<std::io::Error>() {
                use std::io::ErrorKind::*;
                match io.kind() {
                    ConnectionRefused => return Self::Refused,
                    ConnectionReset | ConnectionAborted | BrokenPipe | UnexpectedEof => {
                        return Self::Interrupted;
                    }
                    TimedOut => return Self::TimedOut,
                    _ => {}
                }
            }
            let text = cause.to_string();
            let lower = text.to_ascii_lowercase();
            if lower.contains("certificate") || lower.contains("unknownissuer") {
                return Self::Certificate(text);
            }
            // The service closed the connection instead of answering.
            if lower.contains("connection closed before message completed") {
                return Self::Interrupted;
            }
            if lower.contains("dns error")
                || lower.contains("failed to lookup address")
                || lower.contains("no such host")
                || lower.contains("name or service not known")
            {
                return Self::UnknownHost;
            }
            innermost = Some(text);
            source = cause.source();
        }
        Self::Other(innermost)
    }

    /// Another try cannot change the outcome of a rejected certificate.
    pub(super) fn retryable(&self) -> bool {
        !matches!(self, Self::Certificate(_))
    }

    fn message(&self, host: &str) -> String {
        match self {
            Self::TimedOut => t!(
                "请求超时，可以重试或检查模型服务。",
                "The request timed out; retry or check the model service."
            )
            .into(),
            Self::Interrupted => t!(
                "与模型服务的连接中断，可以重试或检查网络和代理。",
                "The connection to the model service was interrupted; retry or check the network and proxy."
            )
            .into(),
            Self::Refused => tf!(
                "连接 {host} 被拒绝。请检查 API 根地址和端口、服务是否在运行，以及代理设置。",
                "The connection to {host} was refused. Check the API URL and port, that the service is running, and the proxy."
            ),
            Self::UnknownHost => tf!(
                "找不到 {host}。请检查 API 根地址、网络和代理。",
                "Could not find {host}. Check the API URL, the network and the proxy."
            ),
            Self::Certificate(detail) => tf!(
                "{host} 的证书未通过验证（{detail}）。请检查 API 根地址；如果公司网络或代理会解密 HTTPS 流量，可以在“设置 → 模型服务 → 网络代理 → 额外信任的根证书”中选择它的根证书文件。",
                "The certificate of {host} was not accepted ({detail}). Check the API URL; if a company network or proxy inspects HTTPS traffic, choose its root certificate under Settings → Model services → Network proxy → Extra trusted root certificates."
            ),
            Self::Other(detail) => {
                let mut message: String = t!(
                    "无法连接模型服务，请检查 API 根地址、网络和代理。",
                    "Could not connect to the model service; check the API URL, network and proxy."
                )
                .into();
                if let Some(detail) = detail {
                    message.push_str(&tf!("（{detail}）", " ({detail})"));
                }
                message
            }
        }
    }
}

/// What a failed connection to the service adds when Auto found only a SOCKS proxy,
/// which Janus cannot use, so the request went direct.
pub(super) fn proxy_note(settings: &Settings) -> String {
    if loopback(&settings.base_url)
        || on_local_network(&settings.base_url)
        || settings.network.for_model() != ProxyMode::Auto
    {
        return String::new();
    }
    match crate::domain::settings::unusable_proxy() {
        Some(variable) => tf!(
            "找到的代理 {variable} 是 SOCKS 代理，Janus 只能使用 HTTP 代理：请在“设置 → 模型服务 → 网络代理”中选择“自定义”并填写 HTTP 代理地址，或设置 https_proxy=http://…（Clash 等工具的混合端口也接受 HTTP）。",
            " The proxy found, {variable}, is a SOCKS proxy, and Janus can use only HTTP proxies: choose Custom under Settings → Model services → Network proxy and enter an HTTP proxy address, or set https_proxy=http://… (the mixed port of tools such as Clash takes HTTP too)."
        ),
        None => String::new(),
    }
}

/// What the user is told when a request gets no answer. Only the host is named: the
/// full URL can carry a key in its query.
pub(super) fn connection_error(error: reqwest::Error) -> String {
    let host = error
        .url()
        .and_then(|url| url.host_str())
        .unwrap_or(t!("模型服务", "the service"))
        .to_owned();
    Unreachable::of(&error).message(&host)
}

/// Observe the same encoded request that the network client will send.
pub(super) async fn send(request: reqwest::RequestBuilder) -> reqwest::Result<reqwest::Response> {
    let (client, request) = request.build_split();
    let request = request?;
    crate::trace::record(&request);
    let response = client.execute(request).await?;
    crate::trace::answered(&response);
    super::connections::answered(&response);
    Ok(response)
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
    .map_err(|_| {
        t!(
            "模型协议执行线程中断",
            "The model protocol thread was interrupted"
        )
    })??;
    let response = send_wire(http, settings, &codec, wire).await?;
    Ok((response, codec))
}
pub(super) async fn send_wire(
    http: &Client,
    settings: &Settings,
    codec: &super::codec::Codec,
    mut wire: crate::inference::wire_types::WireRequest,
) -> super::recovery::Result<reqwest::Response> {
    let url = super::codec::endpoint(settings, &wire.path)?;
    let service = url.origin();
    if let Some(parameters) = settings.request_parameters().map_err(|error| {
        tf!(
            "{}（见“设置 → 模型服务 → 高级连接 → 请求参数（JSON）”）",
            "{} (Settings → Model services → Advanced connection → Request parameters (JSON))",
            error
        )
    })? {
        merge_parameters(&mut wire.body, parameters);
    }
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
    let body = serde_json::to_vec(&wire.body).map_err(|error| error.to_string())?;
    // The wait for a response covers sending the request, which with large attachments
    // over a slow connection takes a while of its own.
    let whole = wire.framing == crate::inference::wire_types::Framing::Json;
    let wait = response_wait(settings, whole) + upload_time(body.len());
    let request = request
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .body(body);
    let request = authenticate(request, &codec.auth(), settings)?;
    let again = request.try_clone();
    let mut answer = tokio::time::timeout(wait, send(request)).await;
    // Nothing is wrong when a connection kept from an earlier request turns out closed: the
    // request goes out again at once on a new one, which is no try that failed.
    if let Ok(Err(error)) = &answer
        && !error.is_connect()
        && matches!(
            Unreachable::of(error),
            Unreachable::Interrupted | Unreachable::TimedOut
        )
        && super::connections::stale(&service)
        && let Some(Ok(request)) = again.map(|request| request.build_split().1)
    {
        let request = reqwest::RequestBuilder::from_parts(client(settings)?, request);
        answer = tokio::time::timeout(wait, send(request)).await;
    }
    let response = answer
        .map_err(|_| {
            super::recovery::Failure::transient(t!(
                "模型协议请求响应超时",
                "The model protocol request timed out waiting for a response"
            ))
        })?
        .map_err(|error| {
            let mut failure = super::recovery::Failure::connection(error);
            failure.message.push_str(&proxy_note(settings));
            failure
        })?;
    if response.status().is_success() {
        codec.remember();
    }
    Ok(response)
}

/// Adds a service's own parameters to a request body: objects merge key by key, so
/// `{"generationConfig": {"temperature": 0.7}}` keeps the rest of Gemini's settings;
/// null removes a key; anything else replaces what Janus would have sent.
pub(super) fn merge_parameters(body: &mut Value, parameters: serde_json::Map<String, Value>) {
    let Some(body) = body.as_object_mut() else {
        return;
    };
    for (key, value) in parameters {
        match (body.get_mut(&key), value) {
            (_, Value::Null) => {
                body.remove(&key);
            }
            (Some(existing @ Value::Object(_)), Value::Object(inner)) => {
                merge_parameters(existing, inner);
            }
            (_, value) => {
                body.insert(key, value);
            }
        }
    }
}

pub(super) async fn read_json(response: reqwest::Response) -> Result<Value> {
    read_reply(response)
        .await
        .map_err(|failure| failure.message)
}

/// A whole reply read as JSON: one the connection cut off partway can be asked for
/// again.
pub(super) async fn read_reply(mut response: reqwest::Response) -> super::recovery::Result<Value> {
    let mut bytes = Vec::new();
    while let Some(chunk) = next_chunk(&mut response).await? {
        // A reply can carry the pictures a model drew.
        if bytes.len() + chunk.len() > 64 << 20 {
            return Err(t!("响应超过 64 MiB", "The response is over 64 MiB").into());
        }
        bytes.extend_from_slice(&chunk);
    }
    // Nothing at all is no reply cut off partway: asked for once more, as an empty
    // answer is.
    if bytes.iter().all(u8::is_ascii_whitespace) {
        return Err(super::recovery::Failure::unusable(t!(
            "服务返回了空的回复",
            "The service sent back an empty reply"
        )));
    }
    serde_json::from_slice(&bytes).map_err(|error| {
        if error.is_eof() {
            super::recovery::Failure::transient(t!(
                "服务的回复没有传完，连接提前结束了",
                "The service's reply stopped partway: the connection ended early"
            ))
        } else {
            t!(
                "服务返回了无法解析的 JSON",
                "The service returned JSON that could not be parsed"
            )
            .into()
        }
    })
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
    let name = reqwest::header::HeaderName::from_bytes(key.as_bytes())
        .map_err(|_| t!("请求头名称无效", "The request header name is not valid"))?;
    if [
        "host",
        "content-length",
        "transfer-encoding",
        "connection",
        "cookie",
    ]
    .contains(&name.as_str())
    {
        return Err(t!(
            "模型协议不能覆盖传输控制或 Cookie 请求头",
            "The model protocol cannot override transport control or Cookie headers"
        )
        .into());
    }
    Ok(())
}

#[cfg(test)]
mod key_tests {
    use super::*;
    use crate::domain::settings::{Provider, VARIABLES};
    use crate::inference::{errors::Secrets, wire_types::Auth};

    fn sent_key(settings: &Settings) -> Option<String> {
        let request = Client::new().get("https://api.openai.com/v1/models");
        let request = authenticate(request, &Auth::default(), settings)
            .unwrap()
            .build()
            .unwrap();
        let value = request.headers().get("authorization")?;
        Some(value.to_str().unwrap().to_owned())
    }

    #[test]
    fn an_empty_key_comes_from_the_providers_variable_only_at_its_own_address() {
        VARIABLES.with_borrow_mut(|variables| {
            variables.insert("OPENAI_API_KEY".into(), " sk-environment-key\n".into());
            variables.insert("MOONSHOT_API_KEY".into(), "sk-moonshot-environment".into());
        });
        let mut settings = Settings::default();
        settings.connection.provider = Provider::OpenAi;
        settings.connection.base_url = "https://api.openai.com/v1/".into();
        assert_eq!(
            sent_key(&settings).as_deref(),
            Some("Bearer sk-environment-key")
        );
        // An error quoting it back hides it like a typed key.
        let hidden = Secrets::of(&settings.connection).hide("key sk-environment-key refused");
        assert!(!hidden.contains("sk-environment-key"), "{hidden}");
        // A typed key wins.
        settings.connection.api_key = "sk-typed-key".into();
        assert_eq!(sent_key(&settings).as_deref(), Some("Bearer sk-typed-key"));
        // A gateway or proxy at another address is never sent the environment's key.
        settings.connection.api_key.clear();
        settings.connection.base_url = "https://gateway.example.com/v1".into();
        assert_eq!(sent_key(&settings), None);
        settings.connection.provider = Provider::Ollama;
        settings.connection.base_url = Provider::Ollama.base_url().into();
        assert_eq!(sent_key(&settings), None);
        // The same provider's address in its other region is its own.
        settings.connection.provider = Provider::Moonshot;
        settings.connection.base_url = Provider::Moonshot.other_region().unwrap().into();
        assert_eq!(
            sent_key(&settings).as_deref(),
            Some("Bearer sk-moonshot-environment")
        );
        // A key set with another service's address beside it is that service's.
        settings.connection.provider = Provider::OpenAi;
        settings.connection.base_url = "https://api.openai.com/v1".into();
        VARIABLES.with_borrow_mut(|variables| {
            variables.insert(
                "OPENAI_BASE_URL".into(),
                "https://api.deepseek.com/v1".into(),
            )
        });
        assert_eq!(sent_key(&settings), None);
        VARIABLES.with_borrow_mut(|variables| {
            variables.insert(
                "OPENAI_BASE_URL".into(),
                "https://API.openai.com/v1/".into(),
            )
        });
        assert_eq!(
            sent_key(&settings).as_deref(),
            Some("Bearer sk-environment-key")
        );
        VARIABLES.with_borrow_mut(|variables| variables.clear());
        assert_eq!(sent_key(&settings), None);
    }
}

#[cfg(test)]
mod wait_tests {
    use super::*;

    #[test]
    fn a_model_on_this_computer_has_time_to_load_before_it_answers() {
        let mut settings = Settings::default();
        settings.connection.base_url = "https://api.example.com/v1".into();
        let remote = response_wait(&settings, false);
        assert_eq!(remote.as_secs(), settings.requests.response_seconds);
        // A reply asked for whole, as from a service that streams the model only to
        // verified accounts, starts once the model has thought it through.
        assert_eq!(
            response_wait(&settings, true).as_secs(),
            settings.requests.total_seconds
        );
        settings.connection.base_url = "http://127.0.0.1:11434".into();
        assert_eq!(
            response_wait(&settings, false).as_secs(),
            settings.requests.total_seconds
        );
        settings.connection.base_url = "http://192.168.1.20:11434".into();
        settings.connection.provider = crate::domain::settings::Provider::Ollama;
        assert!(response_wait(&settings, false) > remote);
    }

    #[test]
    fn a_large_request_has_time_to_be_sent() {
        assert_eq!(upload_time(20_000), Duration::ZERO);
        // About 27 MB of attachments, as base64 makes 20 MB: several minutes more.
        assert!(upload_time(27 << 20) >= Duration::from_secs(400));
    }

    #[test]
    fn model_servers_on_the_local_network_are_told_apart() {
        for local in [
            "http://192.168.1.5:11434",
            "http://10.0.0.2:8000/v1",
            "http://172.20.3.4:1234/v1",
            "http://169.254.10.1:11434",
            "http://100.101.102.103:11434",
            "http://[fd12:3456::1]:8000/v1",
            "http://[fe80::1]:8000/v1",
            "http://gpu-box.local:11434",
            "http://gpu-box:11434",
        ] {
            assert!(on_local_network(local), "{local}");
        }
        for remote in [
            "https://api.openai.com/v1",
            "http://8.8.8.8:8000",
            "http://172.32.0.1:8000",
            "http://100.128.0.1:8000",
            "http://[2001:db8::1]:8000",
            "not a url",
        ] {
            assert!(!on_local_network(remote), "{remote}");
        }
    }
}
