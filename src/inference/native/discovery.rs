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
pub(crate) fn response(service: &ModelService, api: Api, value: Value) -> Result<Value, String> {
    let list = value[if matches!(api, Api::Gemini | Api::Ollama) {
        "models"
    } else {
        "data"
    }]
    .as_array()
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
        let profile =
            reasoning::discovery::profile(item, api).or_else(|| reasoning::profile(&connection));
        models.push(json!({"id":name,"context_length":window,"max_input_tokens":input,"janus_reasoning_profile":profile.map(|p|reasoning::present(p,&connection))}));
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
