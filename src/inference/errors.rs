use serde_json::Value;

pub(super) fn service_message(value: &Value) -> Option<&str> {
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
    let Some(error) = value
        .get("error")
        .or_else(|| value.pointer("/response/error"))
        .filter(|error| !error.is_null())
    else {
        return false;
    };
    ["/type", "/code", "/status"]
        .into_iter()
        .filter_map(|path| error.pointer(path))
        .map(|value| match value {
            Value::String(text) => text.to_ascii_lowercase(),
            Value::Number(number) => number.to_string(),
            _ => String::new(),
        })
        .any(|word| {
            matches!(
                word.as_str(),
                "overloaded_error"
                    | "api_error"
                    | "server_error"
                    | "internal_error"
                    | "internal_server_error"
                    | "rate_limit_error"
                    | "rate_limit_exceeded"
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

pub(super) fn error_detail(message: &str, key: &str) -> String {
    let message = if key.is_empty() {
        message.to_owned()
    } else {
        message.replace(key, t!("[密钥已隐藏]", "[API key hidden]"))
    };
    let message = message.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = message.chars();
    let mut detail: String = chars.by_ref().take(600).collect();
    if chars.next().is_some() {
        detail.push('…');
    }
    detail
}

pub(super) async fn http_error(mut response: reqwest::Response, key: &str) -> String {
    let status = response.status();
    let hint = match status.as_u16() {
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
    let body = String::from_utf8_lossy(&bytes);
    let raw = serde_json::from_slice::<Value>(&bytes).unwrap_or_else(|_| {
        if body.trim_start().starts_with('<') {
            Value::Null
        } else {
            Value::String(body.into_owned())
        }
    });
    let detail = {
        let sanitized = redact(&raw, key);
        let value = super::native::decode::http_error(
            &serde_json::json!({"status":status.as_u16(),"body":sanitized}),
        );
        if value["context_limit"] == true {
            message.push_str(" [context_length_exceeded]");
        }
        value["message"].as_str().map(|s| error_detail(s, key))
    };
    if let Some(detail) = detail.filter(|text| !text.is_empty()) {
        message.push('\n');
        message.push_str(&detail);
    }
    message
}

fn redact(value: &Value, key: &str) -> Value {
    if key.is_empty() {
        return value.clone();
    }
    match value {
        Value::String(s) => Value::String(s.replace(key, t!("[密钥已隐藏]", "[API key hidden]"))),
        Value::Array(a) => Value::Array(a.iter().map(|v| redact(v, key)).collect()),
        Value::Object(o) => Value::Object(
            o.iter()
                .map(|(k, v)| {
                    (
                        k.replace(key, t!("[密钥已隐藏]", "[API key hidden]")),
                        redact(v, key),
                    )
                })
                .collect(),
        ),
        _ => value.clone(),
    }
}
