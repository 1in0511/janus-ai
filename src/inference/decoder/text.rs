use serde_json::Value;
fn non_empty(value: Option<&Value>) -> Option<&str> {
    value.and_then(Value::as_str).filter(|s| !s.is_empty())
}

pub(in crate::inference) fn response_text(value: &Value) -> String {
    // A refusal may come beside empty content.
    if let Some(text) = non_empty(value.pointer("/choices/0/message/content"))
        .or_else(|| non_empty(value.pointer("/choices/0/message/refusal")))
        .or_else(|| non_empty(value.get("output_text")))
    {
        return text.to_owned();
    }
    if let Some(parts) = value
        .pointer("/choices/0/message/content")
        .and_then(Value::as_array)
    {
        return parts
            .iter()
            .filter(|part| part["type"] == "text")
            .filter_map(|part| part["text"].as_str())
            .collect();
    }
    String::new()
}
