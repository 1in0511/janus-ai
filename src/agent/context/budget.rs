use super::refusal::Refusal;
use crate::domain::{Settings, context::learned};
use janus::core::Lock;
pub(super) use janus_context::text_tokens;
use serde_json::Value;
use std::{
    collections::HashMap,
    sync::{Mutex, MutexGuard, OnceLock},
};

/// What a picture is taken to cost, in every estimate of a request's size.
pub(in crate::agent) const IMAGE_TOKENS: usize = 4096;

/// Estimated over reported input tokens, per service and model, from the last request
/// whose usage was reported. The estimate counts a Chinese character as nearly two
/// tokens, where DeepSeek or Qwen count well under one, and code as less than some
/// tokenizers do; this brings it to what the model counts.
fn calibrations() -> MutexGuard<'static, HashMap<String, f64>> {
    static CALIBRATIONS: OnceLock<Mutex<HashMap<String, f64>>> = OnceLock::new();
    CALIBRATIONS
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn calibration_key(settings: &Settings) -> String {
    format!("{}\n{}", settings.base_url, settings.model)
}

/// How many estimated tokens make one the model counts: estimates are divided by it.
/// Where it counts more than estimated this is below one, and the budget shrinks to
/// match; where it counts fewer, the budget grows, though by a tenth less than seen, as
/// the next request may hold more code than the last.
pub(in crate::agent) fn calibration(settings: &Settings) -> f64 {
    calibrations()
        .get(&calibration_key(settings))
        .copied()
        .unwrap_or(1.0)
}

/// Remembers what a request of `estimate` tokens was counted as. Small requests say
/// little: the fixed part of a request weighs too much in them. Of two samples close to
/// each other the lower stays, the safe one: what is cut to fit would otherwise be cut
/// somewhere else each time, and nothing of it be found in the service's cache.
pub(in crate::agent) fn calibrate(settings: &Settings, estimate: usize, actual: usize) {
    let Some(scale) = janus_context::calibration_sample(estimate, actual) else {
        return;
    };
    let key = calibration_key(settings);
    let mut known = calibrations();
    if !known
        .get(&key)
        .is_some_and(|known| (known * 0.98..=known * 1.1).contains(&scale))
    {
        known.insert(key, scale);
    }
}

/// The service found a request of `estimate` tokens too long, though it was sized with
/// `scale` to fit. What it says in `error` of its window and of how much it was sent
/// tells how to size the next; where it says nothing, a quarter more is counted.
pub(in crate::agent) fn refused(settings: &Settings, estimate: usize, scale: f64, error: &str) {
    let said = Refusal::read(error);
    if let Some(window) = said.window {
        learned::learn(settings, window);
    }
    let limit = super::input_limit(settings);
    let counted = match said.input {
        // A little more than it counted, or what only just fits would be refused again.
        Some(input) if input > limit => input + input / 32,
        // Too long for the shorter window by our own count: that was right, then.
        _ if (estimate as f64 / scale) as usize > limit => return,
        _ => janus_context::refused_tokens(estimate, scale, limit),
    };
    calibrate(settings, estimate, counted);
}

pub(super) struct RequestSize {
    pub tokens: usize,
    pub bytes: usize,
}

impl RequestSize {
    pub(super) fn fits(&self, limit: usize, reserve: usize, scale: f64) -> bool {
        let counted = (self.tokens as f64 / scale) as usize;
        janus_context::fits(self.bytes, counted, reserve, limit)
    }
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
    let json = json.replace(&format!("\"{}\":true,", crate::inference::CACHE_POINT), "");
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
                if pdf { pdf_tokens(text) } else { IMAGE_TOKENS },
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
                            value.as_str().map_or(IMAGE_TOKENS, pdf_tokens)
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

/// What a PDF sent as base64, with or without a `data:` prefix, is taken to cost: by
/// its pages where they can be counted, by its size where they cannot. Counting reads
/// the file, so each is counted once.
fn pdf_tokens(encoded: &str) -> usize {
    use base64::Engine;
    use std::{
        collections::HashMap,
        hash::{Hash, Hasher},
        sync::{Mutex, OnceLock},
    };
    static PAGES: OnceLock<Mutex<HashMap<u64, Option<usize>>>> = OnceLock::new();
    let data = encoded
        .split_once(";base64,")
        .map_or(encoded, |(_, data)| data);
    // Its length and three samples tell one file from another well enough for this.
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    data.len().hash(&mut hasher);
    for at in [0, data.len() / 2, data.len().saturating_sub(4096)] {
        let start = janus_context::byte_floor(data, at);
        let end = janus_context::byte_floor(data, start + 4096);
        data[start..end].hash(&mut hasher);
    }
    let key = hasher.finish();
    let cache = PAGES.get_or_init(Default::default);
    let known = cache.locked().get(&key).copied();
    let pages = match known {
        Some(pages) => pages,
        None => {
            let pages = base64::engine::general_purpose::STANDARD
                .decode(data)
                .ok()
                .and_then(|bytes| crate::pdf::page_count(&bytes));
            let mut cache = cache.locked();
            if cache.len() >= 256 {
                cache.clear();
            }
            cache.insert(key, pages);
            pages
        }
    };
    match pages {
        Some(pages) => pages * crate::pdf::PAGE_TOKENS,
        None => (encoded.len() / 1024).max(IMAGE_TOKENS),
    }
}
