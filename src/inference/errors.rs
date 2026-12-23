use serde_json::Value;
use std::borrow::Cow;

/// What an error the service reported says, with the reason of the service behind it
/// where a gateway passed that on.
pub(super) fn service_message(value: &Value) -> Option<Cow<'_, str>> {
    match (own_message(value), upstream(value)) {
        (Some(own), Some(behind)) => Some(format!("{own} ({behind})").into()),
        (own, behind) => own.map(Cow::Borrowed).or(behind.map(Cow::Owned)),
    }
}

/// What the service behind a gateway said: OpenRouter answers "Provider returned error"
/// and keeps the provider's own words in `metadata.raw`, as text or as JSON, which say
/// whether the request was too long or the account is out of credit.
pub(super) fn upstream(value: &Value) -> Option<String> {
    let metadata = value.pointer("/error/metadata")?;
    let raw = &metadata["raw"];
    let parsed = raw
        .as_str()
        .and_then(|text| serde_json::from_str::<Value>(text).ok());
    let reason = own_message(parsed.as_ref().unwrap_or(raw)).or_else(|| raw.as_str())?;
    let reason: String = reason.trim().chars().take(400).collect();
    if reason.is_empty() {
        return None;
    }
    Some(
        match metadata["provider_name"]
            .as_str()
            .filter(|name| !name.trim().is_empty())
        {
            Some(name) => format!("{name}: {reason}"),
            None => reason,
        },
    )
}

fn own_message(value: &Value) -> Option<&str> {
    [
        "/error/message",
        "/response/error/message",
        "/response/incomplete_details/reason",
        "/incomplete_details/reason",
        "/error",
        "/message",
        "/detail",
        "/error_description",
    ]
    .into_iter()
    .find_map(|path| {
        value
            .pointer(path)
            .and_then(Value::as_str)
            .filter(|text| !text.trim().is_empty())
    })
}

/// An error reported inside a response that says to try again later: overloaded, rate
/// limited or temporarily down, as a status would over HTTP.
pub(super) fn transient(value: &Value) -> bool {
    codes(value).iter().any(|word| {
        matches!(
            word.as_str(),
            "overloaded_error"
                | "api_error"
                | "server_error"
                | "internal_error"
                | "internal_server_error"
                | "rate_limit_error"
                | "rate_limit_exceeded"
                | "server_is_overloaded"
                | "slow_down"
                | "service_unavailable"
                | "unavailable"
                | "resource_exhausted"
                | "429"
                | "500"
                | "502"
                | "503"
                | "504"
                | "529"
        )
    })
}

/// The type, code and status of an error reported inside a response, in lowercase.
fn codes(value: &Value) -> Vec<String> {
    let Some(error) = value
        .get("error")
        .or_else(|| value.pointer("/response/error"))
        .filter(|error| !error.is_null())
    else {
        return Vec::new();
    };
    ["/type", "/code", "/status"]
        .into_iter()
        .filter_map(|path| error.pointer(path))
        .map(|value| match value {
            Value::String(text) => text.to_ascii_lowercase(),
            Value::Number(number) => number.to_string(),
            _ => String::new(),
        })
        .collect()
}

/// An error reported inside a response that says the request was too long for the
/// model, as OpenAI's `response.failed` with `context_length_exceeded` does.
pub(super) fn context_limit(value: &Value) -> bool {
    let text = format!(
        "{} {}",
        codes(value).join(" "),
        service_message(value).unwrap_or_default()
    );
    super::native::decode::mentions_context_limit(&text)
}

/// An error reported inside a response that says the model's answer was unusable, as
/// Gemini's malformed function call: worth asking again, though the service is fine.
pub(super) fn unusable(value: &Value) -> bool {
    codes(value).iter().any(|code| code == UNUSABLE)
}

/// The code Janus gives an answer the model got wrong in a way asking again may fix.
pub(crate) const UNUSABLE: &str = "malformed_function_call";

/// The number a service gave a request, by which its support finds it: from a header, or
/// from beside the error in the body.
pub(crate) fn request_id(headers: &reqwest::header::HeaderMap, body: &Value) -> Option<String> {
    ["request-id", "x-request-id"]
        .into_iter()
        .find_map(|name| headers.get(name)?.to_str().ok())
        .or_else(|| body["request_id"].as_str())
        .map(str::trim)
        .filter(|id| {
            (1..=128).contains(&id.len()) && id.bytes().all(|byte| byte.is_ascii_graphic())
        })
        .map(str::to_owned)
}

/// An error with the number of the request it is about, unless the service names it in its
/// own words.
pub(super) fn numbered(mut message: String, id: Option<&str>) -> String {
    if let Some(id) = id.filter(|id| !message.contains(*id)) {
        message.push_str(&tf!("（请求编号 {id}）", " (request ID {id})"));
    }
    message
}

/// What must not appear in an error shown to the user: the API key, and the values of
/// the service's own request headers, which may carry keys of their own.
#[derive(Default)]
pub(super) struct Secrets(Vec<String>);

impl Secrets {
    pub(super) fn of(service: &crate::domain::settings::ModelService) -> Self {
        let mut secrets = vec![service.key().trim().to_owned()];
        if let Ok(serde_json::Value::Object(fields)) =
            serde_json::from_str::<Value>(&service.headers)
        {
            for value in fields.values().filter_map(Value::as_str) {
                // The whole value, and each word of it, as "Bearer <token>" may be
                // quoted back with or without its scheme.
                secrets.push(value.trim().to_owned());
                secrets.extend(value.split_whitespace().map(str::to_owned));
            }
        }
        // Short values are names and regions, too common to hide.
        secrets.retain(|secret| secret.chars().count() >= 8);
        secrets.sort_by_key(|secret| std::cmp::Reverse(secret.len()));
        secrets.dedup();
        Self(secrets)
    }

    pub(super) fn hide(&self, text: &str) -> String {
        self.0.iter().fold(text.to_owned(), |text, secret| {
            text.replace(secret.as_str(), t!("[密钥已隐藏]", "[API key hidden]"))
        })
    }
}

pub(super) fn error_detail(message: &str, secrets: &Secrets) -> String {
    let message = secrets.hide(message);
    let message = message.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = message.chars();
    let mut detail: String = chars.by_ref().take(600).collect();
    if chars.next().is_some() {
        detail.push('…');
    }
    detail
}

/// Whether a response is a web page rather than anything a model API sends.
pub(super) fn is_web_page(headers: &reqwest::header::HeaderMap) -> bool {
    headers
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.to_ascii_lowercase().contains("text/html"))
}

/// What to say when the API address answered with a web page, naming the page.
pub(super) async fn web_page_error(response: reqwest::Response) -> String {
    let bytes = head(response).await;
    let page = String::from_utf8_lossy(&bytes);
    let title = page_title(&page)
        .map(|title| tf!("（“{title}”）", " (“{title}”)"))
        .unwrap_or_default();
    tf!(
        "API 根地址返回的是一个网页{title}，不是模型接口的响应。请检查 API 根地址：OpenAI 兼容的服务通常以 /v1 结尾；如果网络要先登录或经过代理，请先完成。",
        "The API base URL returned a web page{title}, not a response from a model API. Check the API base URL: OpenAI-compatible services usually end in /v1. If the network needs you to sign in or go through a proxy, do that first."
    )
}

/// The text of a page's `<title>`, tidied and cut short.
fn page_title(page: &str) -> Option<String> {
    let lower = page.to_ascii_lowercase();
    let start = lower.find("<title")?;
    let start = start + lower[start..].find('>')? + 1;
    let end = start + lower[start..].find("</title")?;
    let title = page[start..end]
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let mut chars = title.chars();
    let mut short: String = chars.by_ref().take(80).collect();
    if chars.next().is_some() {
        short.push('…');
    }
    (!short.is_empty()).then_some(short)
}

/// The first 16 KiB of a response body, or what arrived of it within 10 seconds.
async fn head(mut response: reqwest::Response) -> Vec<u8> {
    let mut bytes = Vec::new();
    let _ = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while let Ok(Some(chunk)) = response.chunk().await {
            let count = (16_384 - bytes.len()).min(chunk.len());
            bytes.extend_from_slice(&chunk[..count]);
            if bytes.len() == 16_384 {
                break;
            }
        }
    })
    .await;
    bytes
}

/// A note for a refused request that carried pictures to a model not known to take
/// them, which is the most common reason; services seldom say so plainly, and
/// OpenRouter answers 404. For a model no catalog knows, the pictures must be in the
/// newest message or the service must speak of images, since an old picture in the
/// history says little about why this request failed.
pub(super) fn picture_hint(
    settings: &crate::domain::Settings,
    body: &Value,
    status: u16,
    error: &str,
) -> Option<String> {
    let refused = matches!(status, 400 | 404 | 415 | 422 | 500);
    let messages = body["messages"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let carries = |message: &Value| {
        message["content"]
            .as_array()
            .is_some_and(|parts| parts.iter().any(|part| part["type"] == "image_url"))
    };
    let newest = messages
        .iter()
        .rev()
        .find(|message| message["role"] == "user")
        .is_some_and(carries);
    let error = error.to_lowercase();
    let speaks_of_images = ["image", "vision", "modalit", "图片", "图像"]
        .iter()
        .any(|word| error.contains(word));
    let likely = match settings.model_images(&settings.model) {
        Some(true) => false,
        Some(false) => messages.iter().any(carries),
        None => newest || (speaks_of_images && messages.iter().any(carries)),
    };
    (refused && likely).then(|| {
        tf!(
            "这条请求带有图片，而 {} 可能不支持图片输入：可以换一个支持图片的模型，或移除图片后再发。",
            "This request includes images, and {} may not support image input: pick a model that does, or remove the images and send again.",
            settings.model
        )
    })
}

/// Whether a refusal says the request belongs to the other of OpenAI's formats, as for a
/// model that takes tools while it thinks only there.
pub(super) fn names_responses(status: u16, error: &str) -> bool {
    let error = error.to_ascii_lowercase();
    matches!(status, 400 | 404 | 405 | 422 | 501)
        && ["v1/responses", "responses api"]
            .iter()
            .any(|name| error.contains(name))
}

/// A note for a request that belongs to OpenAI's Responses API and did not get there: the
/// protocol set for the service keeps Janus from it, or the service does not have it.
pub(super) fn protocol_hint(
    settings: &crate::domain::Settings,
    status: u16,
    error: &str,
) -> Option<String> {
    use crate::domain::settings::ApiProtocol;
    names_responses(status, error).then(|| match settings.protocol {
        ApiProtocol::Auto => t!(
            "这个模型需要 Responses 接口，而此服务没有提供：请关闭思考，或换一个模型或服务后重试。",
            "This model needs the Responses API, which this service does not have: turn thinking off, or pick another model or service, then retry."
        ),
        _ => t!(
            "这个模型需要 Responses 接口：请在“设置 → 模型服务”中把“API 协议”改为“自动”或“Responses”后重试。",
            "This model needs the Responses API: set API protocol to Auto or Responses under Settings → Model services, then retry."
        ),
    }.into())
}

/// A hint for a 404 from an address with no version in its path, as when `/v1` was left
/// off an OpenAI-compatible base URL.
fn missing_version(url: &reqwest::Url) -> Option<&'static str> {
    let versioned = url.path_segments().into_iter().flatten().any(|segment| {
        segment == "api"
            || segment
                .strip_prefix('v')
                .is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_digit()))
    });
    (!versioned).then_some(t!(
        "地址里没有版本路径；OpenAI 兼容的服务通常以 /v1 结尾，例如 https://example.com/v1",
        "the API base URL has no version in its path; OpenAI-compatible services usually end in /v1, as in https://example.com/v1"
    ))
}

/// For a key refused at the usual address of a provider that keeps accounts in mainland
/// China and elsewhere apart, the address in its other region, where the key may belong.
pub(super) fn other_region_hint(url: &reqwest::Url) -> Option<String> {
    use crate::domain::settings::Provider;
    let url = url.as_str();
    let other = Provider::ALL.iter().find_map(|provider| {
        let there = provider.other_region()?;
        let here = provider.base_url();
        let starts = |base: &str| {
            url.strip_prefix(base)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
        };
        if starts(here) {
            Some(there)
        } else if starts(there) {
            Some(here)
        } else {
            None
        }
    })?;
    Some(tf!(
        "这家服务商国内站和国际站的 API Key 不通用；如果 API Key 来自另一个区域，地址应为 {other}，点“测试连接”也会自动识别",
        "this provider's keys for mainland China and elsewhere are not interchangeable; if the key is from the other region, the API base URL should be {other}, which Test connection also detects"
    ))
}

pub(super) async fn http_error(response: reqwest::Response, secrets: &Secrets) -> String {
    let refusal = refusal(response, secrets).await;
    numbered(refusal.message, refusal.request.as_deref())
}

/// What a service said when it refused a request.
pub(super) struct Refusal {
    pub message: String,
    /// The account is out of credit, or reached a limit on what it may spend or use:
    /// trying again soon will not help.
    pub quota: bool,
    pub advice: super::recovery::Advice,
    /// The number it has the request under.
    pub request: Option<String>,
}

pub(super) async fn refusal(response: reqwest::Response, secrets: &Secrets) -> Refusal {
    let status = response.status();
    let unversioned = (status.as_u16() == 404)
        .then(|| missing_version(response.url()))
        .flatten();
    let region = matches!(status.as_u16(), 401 | 403)
        .then(|| other_region_hint(response.url()))
        .flatten();
    let mut advice = super::recovery::Advice::of(response.headers());
    let headers = response.headers().clone();
    let bytes = head(response).await;
    let body = String::from_utf8_lossy(&bytes);
    let raw = serde_json::from_slice::<Value>(&bytes).unwrap_or_else(|_| {
        if body.trim_start().starts_with('<') {
            Value::Null
        } else {
            Value::String(body.into_owned())
        }
    });
    let sanitized = redact(&raw, secrets);
    let value = super::native::decode::http_error(&serde_json::json!({
        "status":status.as_u16(),
        "body":sanitized,
        "wait":advice.wait.map(|wait| wait.as_secs_f64()),
    }));
    advice.wait = advice.wait.or_else(|| {
        let seconds = value["retry_seconds"].as_f64()?;
        std::time::Duration::try_from_secs_f64(seconds).ok()
    });
    let quota = value["quota"] == true;
    let hint = match status.as_u16() {
        _ if quota => t!(
            "额度或消费限额已用完",
            "The quota or spend limit is used up"
        ),
        402 => t!("余额不足", "The balance does not cover the request"),
        401 | 403 => t!(
            "认证失败或没有访问权限",
            "Authentication failed or access is denied"
        ),
        404 => t!("接口或模型不存在", "The endpoint or model does not exist"),
        400 | 422 => t!(
            "服务拒绝了请求参数",
            "The service rejected the request parameters"
        ),
        429 => t!(
            "请求受限或额度不足",
            "The request was rate limited or the quota is used up"
        ),
        500..=599 => t!(
            "模型服务或上游处理失败",
            "The model service or upstream failed"
        ),
        _ => t!("请求未成功", "The request did not succeed"),
    };
    let mut message = tf!(
        "模型服务返回 HTTP {}：{hint}",
        "The model service returned HTTP {}: {hint}",
        status.as_u16()
    );
    for note in unversioned.map(str::to_owned).into_iter().chain(region) {
        message.push_str(t!("（", " ("));
        message.push_str(&note);
        message.push_str(t!("）", ")"));
    }
    if value["context_limit"] == true {
        message.push(' ');
        message.push_str(CONTEXT_LIMIT_TAG);
    }
    let detail = value["message"].as_str().map(|s| error_detail(s, secrets));
    if let Some(detail) = detail.filter(|text| !text.is_empty()) {
        message.push('\n');
        message.push_str(&detail);
    }
    // Shown only when fitting the request again did not help, which is when the
    // service takes less than the window Janus knows for the model.
    if value["context_limit"] == true {
        message.push('\n');
        message.push_str(t!(
            "如果模型服务接受的上下文比 Janus 识别的窗口小，请在“设置 → 模型服务 → 高级连接 → 上下文窗口”选择“手动设置”并填写；LM Studio 和 llama.cpp 要用更长的上下文长度加载模型。",
            "If the service takes less than the window Janus detected, choose Set manually under Settings → Model services → Advanced connection → Context window and enter it; LM Studio and llama.cpp need the model loaded with a longer context length."
        ));
    }
    if quota || status.as_u16() == 402 {
        message.push('\n');
        if let Some(wait) = advice.wait {
            let wait = super::recovery::spoken(wait);
            message.push_str(&tf!(
                "服务要求等待 {wait} 后再试。",
                "The service asks to wait {wait} before trying again. "
            ));
        }
        message.push_str(t!(
            "请在服务商的控制台充值或调高限额，等额度恢复，或换一个模型服务，然后重试。",
            "Top up or raise the limit in the provider's console, wait until it renews, or pick another model service, then retry."
        ));
    }
    Refusal {
        message,
        quota,
        advice,
        request: request_id(&headers, &raw),
    }
}

/// Ends the message of an error the service gave because the request was too long for
/// the model.
pub(crate) const CONTEXT_LIMIT_TAG: &str = "[context_length_exceeded]";

fn redact(value: &Value, secrets: &Secrets) -> Value {
    match value {
        Value::String(s) => Value::String(secrets.hide(s)),
        Value::Array(a) => Value::Array(a.iter().map(|v| redact(v, secrets)).collect()),
        Value::Object(o) => Value::Object(
            o.iter()
                .map(|(k, v)| (secrets.hide(k), redact(v, secrets)))
                .collect(),
        ),
        _ => value.clone(),
    }
}
