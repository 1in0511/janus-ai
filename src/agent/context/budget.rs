use serde_json::Value;

pub(super) const MAX_REQUEST_BYTES: usize = 33_554_432;
/// What a picture is taken to cost, in every estimate of a request's size.
pub(in crate::agent) const IMAGE_TOKENS: usize = 4096;

/// Approximation, not a tokenizer. Non-ASCII text receives extra headroom;
/// server-reported input usage calibrates subsequent requests in the same run.
pub(super) fn text_tokens(text: &str) -> usize {
    text.len().div_ceil(4) + text.chars().filter(|c| !c.is_ascii()).count()
}

pub(super) struct RequestSize {
    pub tokens: usize,
    pub bytes: usize,
}

pub(super) fn request_size(body: &Value) -> RequestSize {
    // `_janus_history` carries provider blocks for the codec, which takes it off the
    // body before encoding; it is never sent as is.
    let json = match body.get("_janus_history") {
        Some(_) => {
            let mut sent = body.clone();
            sent.as_object_mut().map(|o| o.remove("_janus_history"));
            sent.to_string()
        }
        None => body.to_string(),
    };
    let (binary_characters, binary_tokens) = binary_size(body, None);
    RequestSize {
        tokens: text_tokens(&json).saturating_sub(binary_characters / 4) + binary_tokens,
        bytes: json.len(),
    }
}

fn binary_size(value: &Value, key: Option<&str>) -> (usize, usize) {
    match value {
        Value::String(text)
            if matches!(key, Some("data" | "file_data" | "images"))
                || matches!(key, Some("url" | "image_url")) && text.starts_with("data:") =>
        {
            let pdf = text.starts_with("data:application/pdf");
            (
                text.len(),
                if pdf {
                    (text.len() / 1024).max(IMAGE_TOKENS)
                } else {
                    IMAGE_TOKENS
                },
            )
        }
        Value::Object(map) => {
            let pdf = map
                .get("media_type")
                .or_else(|| map.get("mimeType"))
                .and_then(Value::as_str)
                == Some("application/pdf");
            map.iter()
                .map(|(key, value)| {
                    let (chars, tokens) = binary_size(value, Some(key));
                    (
                        chars,
                        if pdf && key == "data" {
                            (chars / 1024).max(IMAGE_TOKENS)
                        } else {
                            tokens
                        },
                    )
                })
                .fold((0, 0), |(ac, at), (bc, bt)| (ac + bc, at + bt))
        }
        Value::Array(values) => values
            .iter()
            .map(|v| binary_size(v, key))
            .fold((0, 0), |(ac, at), (bc, bt)| (ac + bc, at + bt)),
        _ => (0, 0),
    }
}
