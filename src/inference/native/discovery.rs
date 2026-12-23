use crate::inference::native::{
    model::{Api, ModelService},
    reasoning, wire,
};
use serde_json::{Value, json};
pub(crate) fn path(service: &ModelService, api: Api, cursor: Option<&str>) -> String {
    let mut suffix = if api == Api::Ollama {
        "tags".to_owned()
    } else {
        "models".to_owned()
    };
    let mut query = url::form_urlencoded::Serializer::new(String::new());
    match api {
        Api::Anthropic => {
            query.append_pair("limit", "100");
            if let Some(c) = cursor {
                query.append_pair("after_id", c);
            }
        }
        Api::Gemini => {
            query.append_pair("pageSize", "1000");
            if let Some(c) = cursor {
                query.append_pair("pageToken", c);
            }
        }
        _ => {}
    }
    let query = query.finish();
    if !query.is_empty() {
        suffix.push('?');
        suffix.push_str(&query);
    }
    wire::path(service, api, &suffix)
}
/// The prices OpenRouter and gateways like it list in dollars per token, as text, in the
/// form of the models.dev catalog. A price for certain hours only is left out: what those
/// calls cost is known once they are made.
fn price(pricing: &Value) -> Value {
    let rates = |pricing: &Value| {
        let per_million = |key: &str| {
            let rate = &pricing[key];
            let text = rate.as_str().and_then(|text| text.parse::<f64>().ok());
            text.or(rate.as_f64()).map(|rate| rate * 1e6)
        };
        json!({"input":per_million("prompt"),"output":per_million("completion"),"cache_read":per_million("input_cache_read"),"cache_write":per_million("input_cache_write")})
    };
    let entries = pricing["overrides"].as_array().into_iter().flatten();
    let tiers = entries
        .filter(|entry| {
            ["utc_start", "utc_end", "utc_days"]
                .iter()
                .all(|key| entry[*key].is_null())
        })
        .filter_map(|entry| {
            // What an entry does not name costs what it does otherwise.
            let mut longer = pricing.as_object()?.clone();
            longer.extend(entry.as_object()?.clone());
            let mut tier = rates(&Value::Object(longer));
            tier["tier"] = json!({"size":entry["min_prompt_tokens"].as_f64()? as u64});
            Some(tier)
        })
        .collect::<Vec<_>>();
    let mut price = rates(pricing);
    price["tiers"] = json!(tiers);
    price
}
pub(crate) fn response(service: &ModelService, api: Api, value: Value) -> Result<Value, String> {
    // Together lists its models as a bare array.
    let list = value
        .as_array()
        .or_else(|| {
            value[if matches!(api, Api::Gemini | Api::Ollama) {
                "models"
            } else {
                "data"
            }]
            .as_array()
        })
        .ok_or(t!(
            "服务未返回有效的模型列表",
            "The service returned no valid model list"
        ))?;
    let mut models = Vec::new();
    for item in list {
        if api == Api::Gemini
            && !item["supportedGenerationMethods"]
                .as_array()
                .is_some_and(|m| m.iter().any(|m| m == "generateContent"))
        {
            continue;
        }
        let name = match api {
            Api::Gemini => item["name"]
                .as_str()
                .map(|s| s.trim_start_matches("models/")),
            Api::Ollama => item["name"].as_str().or_else(|| item["model"].as_str()),
            _ => item["id"].as_str(),
        };
        let Some(name) = name.map(str::trim).filter(|s| !s.is_empty()) else {
            continue;
        };
        let input = item
            .get("inputTokenLimit")
            .or_else(|| item.get("max_input_tokens"))
            .and_then(Value::as_u64);
        let window = [
            "context_length",
            "context_window",
            "max_model_len",
            "max_context_length",
        ]
        .iter()
        .find_map(|k| item.get(*k).and_then(Value::as_u64))
        .or_else(|| {
            item.pointer("/top_provider/context_length")
                .and_then(Value::as_u64)
        })
        .or(input);
        let mut connection = service.policy();
        connection.model = name.into();
        // What the names say now, not a profile saved from an earlier listing, which
        // would keep the selected model's from ever changing.
        connection.reasoning_profiles.clear();
        let profile =
            reasoning::discovery::profile(item, api).or_else(|| reasoning::profile(&connection));
        let price = price(&item["pricing"]);
        // OpenRouter and gateways like it list what a model takes in.
        let images = item
            .pointer("/architecture/input_modalities")
            .and_then(Value::as_array)
            .map(|kinds| kinds.iter().any(|kind| kind == "image"));
        // Google, Anthropic, OpenRouter and gateways like it list how long a reply may be.
        let output = item
            .get("outputTokenLimit")
            .or_else(|| item.get("max_output_tokens"))
            .or_else(|| item.pointer("/top_provider/max_completion_tokens"))
            // Elsewhere the name stands for the window.
            .or_else(|| item.get("max_tokens").filter(|_| api == Api::Anthropic))
            .and_then(Value::as_u64);
        // Who serves it, by which llama.cpp, vLLM and SGLang are known.
        let owner = item["owned_by"].as_str();
        models.push(json!({"id":name,"context_length":window,"max_input_tokens":input,"janus_output":output,"janus_price":price,"janus_images":images,"janus_reasoning_profile":profile.map(|p|reasoning::present(p,&connection)),"janus_owner":owner}));
    }
    let cursor = match api {
        Api::Anthropic if value["has_more"] == true => Some(
            value["last_id"]
                .as_str()
                .filter(|s| !s.is_empty())
                .ok_or(t!(
                    "模型列表缺少下一页游标",
                    "The model list is missing the next page cursor"
                ))?,
        ),
        Api::Gemini => value["nextPageToken"].as_str().filter(|s| !s.is_empty()),
        _ => None,
    };
    Ok(json!({"models":models,"cursor":cursor}))
}
