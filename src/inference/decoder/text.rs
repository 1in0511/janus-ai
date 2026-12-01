use serde_json::Value;
pub(in crate::inference) fn response_text(value: &Value) -> String {
    if let Some(text) = value
        .pointer("/choices/0/message/content")
        .or_else(|| value.pointer("/choices/0/message/refusal"))
        .or_else(|| value.get("output_text"))
        .and_then(Value::as_str)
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
