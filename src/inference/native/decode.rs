use crate::inference::{endings, images, native::model::Api};
use serde_json::{Value, json};
/// A Responses reply stopped by its output limit, which goes on like any other reply cut
/// off at that limit rather than failing.
fn out_of_tokens(response: &Value) -> bool {
    response.pointer("/incomplete_details/reason") == Some(&json!("max_output_tokens"))
}
/// A Responses reply the service's content filter stopped.
fn filtered(response: &Value) -> bool {
    response.pointer("/incomplete_details/reason") == Some(&json!("content_filter"))
}
fn error(value: &Value) -> Option<Value> {
    if value["type"] == "response.incomplete" && out_of_tokens(&value["response"]) {
        return None;
    }
    // The Responses stream's own error event carries its code and message at the top.
    if value["type"] == "error" && value.get("error").is_none_or(Value::is_null) {
        return Some(json!({
            "message": value["message"].as_str().unwrap_or(t!("模型服务返回错误", "The model service returned an error")),
            "code": value["code"],
        }));
    }
    if let Some(error) = value.get("error").filter(|e| !e.is_null()) {
        return Some(error.clone());
    }
    if !matches!(
        value["type"].as_str(),
        Some("response.failed" | "response.incomplete")
    ) {
        return None;
    }
    // The code and type come along, so a server error or rate limit is tried again.
    let failure = &value["response"]["error"];
    if filtered(&value["response"]) {
        return Some(json!({"message": endings::filtered("content_filter")}));
    }
    let message = failure["message"]
        .as_str()
        .or_else(|| value["response"]["incomplete_details"]["reason"].as_str())
        .unwrap_or(t!("模型响应未完成", "The model response is incomplete"));
    Some(json!({"message": message, "code": failure["code"], "type": failure["type"]}))
}
/// An id for a tool call its service gave none: unique across rounds and runs, as a
/// conversation later replayed to Claude must not repeat one.
fn call_id(service: &str) -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    static RUN: std::sync::OnceLock<u128> = std::sync::OnceLock::new();
    let run = RUN.get_or_init(|| {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    });
    format!("{service}_{run:x}_{}", NEXT.fetch_add(1, Ordering::Relaxed))
}

fn usage(api: Api, value: &Value) -> Value {
    match api {
        Api::Ollama => {
            // Since Ollama 0.33.3 the prompt's count names the part its cache held.
            json!({"prompt_tokens":value["prompt_eval_count"],"prompt_tokens_details":{"cached_tokens":value["prompt_eval_cached_count"]},"completion_tokens":value["eval_count"]})
        }
        Api::Gemini => {
            let u = &value["usageMetadata"];
            let thought = u["thoughtsTokenCount"].as_u64();
            json!({"prompt_tokens":u["promptTokenCount"],"prompt_tokens_details":{"cached_tokens":u["cachedContentTokenCount"]},"completion_tokens":u["candidatesTokenCount"],"reasoning_separate":true,"completion_tokens_details":{"reasoning_tokens":thought},"total_tokens":u["totalTokenCount"]})
        }
        Api::Anthropic => {
            let u = if value["type"] == "message_start" {
                &value["message"]["usage"]
            } else {
                &value["usage"]
            };
            let (read, written) = (
                &u["cache_read_input_tokens"],
                &u["cache_creation_input_tokens"],
            );
            json!({"prompt_tokens":u["input_tokens"].as_u64().map(|n|n.saturating_add(written.as_u64().unwrap_or(0)).saturating_add(read.as_u64().unwrap_or(0))),"completion_tokens":u["output_tokens"],"prompt_tokens_details":{"cached_tokens":read,"cache_write_tokens":written},"cost":u["cost"],"is_byok":u["is_byok"],"cost_details":u["cost_details"]})
        }
        Api::Responses => {
            let u = &value["usage"];
            json!({"prompt_tokens":u["input_tokens"],"completion_tokens":u["output_tokens"],"total_tokens":u["total_tokens"],"prompt_tokens_details":u["input_tokens_details"],"completion_tokens_details":u["output_tokens_details"],"cost":u["cost"],"is_byok":u["is_byok"],"cost_details":u["cost_details"]})
        }
        // Groq reports it in an extension of its own, and Kimi in the last choice.
        Api::Chat => value
            .get("usage")
            .filter(|usage| !usage.is_null())
            .or_else(|| value.pointer("/x_groq/usage"))
            .or_else(|| value.pointer("/choices/0/usage"))
            .cloned()
            .unwrap_or(Value::Null),
    }
}
fn reason(api: Api, reason: &str) -> &str {
    match (api, reason) {
        // Google's service may write a long reply in parts, and says so where one ends.
        (Api::Anthropic, "max_tokens") | (Api::Gemini, "MAX_TOKENS" | "CONTINUATION") => "length",
        (Api::Anthropic, "model_context_window_exceeded") => "context_window_exceeded",
        (Api::Anthropic, "tool_use") => "tool_calls",
        (Api::Anthropic, "refusal") => "content_filter",
        (Api::Gemini, "STOP") => "stop",
        (_, r) => r,
    }
}
fn tool(index: u64, id: Value, name: Value, args: Value, replace: bool) -> Value {
    json!({"index":index,"id":id,"type":"function","replace":replace,"function":{"name":name,"arguments":args}})
}
fn patch(patches: &mut Vec<Value>, path: String, value: Value, append: bool) {
    patches.push(json!({"path":path,"value":value,"append":append}));
}
fn text(value: &Value) -> String {
    if let Some(t) = value.as_str() {
        return t.into();
    }
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| {
            p.get("text")
                .or_else(|| p.get("refusal"))
                .and_then(Value::as_str)
        })
        .collect()
}
/// Moves the pictures an OpenRouter-style reply lists under `images` into its text.
fn chat_images(message: &mut Value) {
    let Some(images) = message.as_object_mut().and_then(|m| m.remove("images")) else {
        return;
    };
    let pictures = images::listed(&images);
    if pictures.is_empty() || !(message["content"].is_string() || message["content"].is_null()) {
        return;
    }
    let text = message["content"].as_str().unwrap_or_default();
    message["content"] = json!(format!("{text}{pictures}"));
}

fn chat_reasoning(message: &mut Value) {
    if message["reasoning_content"].is_string() {
        return;
    }
    let direct = ["reasoning", "thinking"]
        .iter()
        .find_map(|k| message[*k].as_str().map(str::to_owned));
    let nested = || {
        message["content"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|p| p["type"] == "thinking")
            .filter_map(|p| p["thinking"].as_array())
            .flatten()
            .filter_map(|p| p["text"].as_str())
            .collect::<String>()
    };
    let details = || {
        message["reasoning_details"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|d| match d["type"].as_str() {
                Some("reasoning.text") => d["text"].as_str(),
                Some("reasoning.summary") => d["summary"].as_str(),
                _ => None,
            })
            .collect::<String>()
    };
    let reasoning = direct.unwrap_or_else(|| {
        let n = nested();
        if n.is_empty() { details() } else { n }
    });
    if !reasoning.is_empty() {
        message["reasoning_text"] = json!(reasoning);
    }
}
fn reasoning_parts(index: u64, item: &Value) -> Vec<Value> {
    if item["type"] != "reasoning" {
        return vec![];
    }
    let mut segments = Vec::new();
    for (field, kind) in [("summary", "summary"), ("content", "content")] {
        if let Some(parts) = item[field].as_array() {
            for (part, p) in parts.iter().enumerate() {
                if let Some(text) = p["text"].as_str() {
                    segments.push(
                        json!({"item":index,"part":part,"kind":kind,"text":text,"replace":true}),
                    );
                }
            }
        }
    }
    segments
}
pub(crate) fn complete(api: Api, value: Value) -> Result<Value, String> {
    if let Some(e) = error(&value) {
        return Ok(json!({"response":{"error":e},"opaque":null}));
    }
    if api == Api::Chat {
        let mut value = value;
        let done = value
            .pointer("/choices/0/message")
            .is_some_and(Value::is_object);
        if done {
            chat_reasoning(&mut value["choices"][0]["message"]);
            chat_images(&mut value["choices"][0]["message"]);
        }
        // Sent back as it came, less the thinking read out of it under a name of Janus's
        // own, which a strict service refuses, failing every later request of the chat.
        let opaque = value.pointer("/choices/0/message").cloned().map(|mut m| {
            if let Some(fields) = m.as_object_mut() {
                fields.remove("reasoning_text");
            }
            json!([m])
        });
        return Ok(json!({"response":value,"opaque":opaque,"done":done}));
    }
    let mut message = json!({"role":"assistant","content":""});
    let mut calls = Vec::new();
    let mut thinking = String::new();
    let mut content = String::new();
    let mut segments = Vec::new();
    let (opaque, finish) = match api {
        Api::Responses => {
            let items = value["output"].as_array().cloned().unwrap_or_default();
            for (i, item) in items.iter().enumerate() {
                match item["type"].as_str() {
                    Some("message") | None => {
                        let t = text(&item["content"]);
                        if !content.is_empty() && !t.is_empty() {
                            content.push_str("\n\n");
                        }
                        content.push_str(&t);
                    }
                    Some("function_call") => calls.push(tool(
                        i as u64,
                        item["call_id"].clone(),
                        item["name"].clone(),
                        item["arguments"].clone(),
                        false,
                    )),
                    Some("reasoning") => segments.extend(reasoning_parts(i as u64, item)),
                    _ => {}
                }
            }
            let finish = match value["status"].as_str() {
                Some("completed") => "completed",
                Some("incomplete") if out_of_tokens(&value) => "length",
                Some("incomplete") if filtered(&value) => "content_filter",
                Some(s) => s,
                None => "",
            };
            (json!(items), finish.to_owned())
        }
        Api::Anthropic => {
            let blocks = value["content"].as_array().cloned().unwrap_or_default();
            for (i, b) in blocks.iter().enumerate() {
                match b["type"].as_str() {
                    Some("text") => content.push_str(b["text"].as_str().unwrap_or_default()),
                    Some("thinking") => {
                        let text = b["thinking"].as_str().unwrap_or_default();
                        if !thinking.is_empty() && !text.is_empty() {
                            thinking.push_str("\n\n");
                        }
                        thinking.push_str(text);
                    }
                    Some("tool_use") => calls.push(tool(
                        i as u64,
                        b["id"].clone(),
                        b["name"].clone(),
                        json!(b["input"].to_string()),
                        false,
                    )),
                    _ => {}
                }
            }
            (
                json!(blocks),
                reason(api, value["stop_reason"].as_str().unwrap_or_default()).into(),
            )
        }
        Api::Gemini => {
            let candidate = &value["candidates"][0];
            if let Some(r) = value
                .pointer("/promptFeedback/blockReason")
                .and_then(Value::as_str)
            {
                return Err(endings::blocked_by_gemini(r));
            }
            let blocks = candidate["content"]["parts"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            for (i, p) in blocks.iter().enumerate() {
                if p["thought"] == true {
                    thinking.push_str(p["text"].as_str().unwrap_or_default());
                } else {
                    content.push_str(p["text"].as_str().unwrap_or_default());
                }
                if let Some((mime, data)) = images::gemini_part(p) {
                    content.push_str(&images::markdown(mime, data));
                }
                if let Some(f) = p.get("functionCall") {
                    calls.push(tool(
                        i as u64,
                        f["id"]
                            .as_str()
                            .map(|s| json!(s))
                            .unwrap_or_else(|| json!(call_id("gemini"))),
                        f["name"].clone(),
                        json!(
                            f.get("args")
                                .cloned()
                                .unwrap_or_else(|| json!({}))
                                .to_string()
                        ),
                        false,
                    ));
                }
            }
            // Pictures are kept as files; replaying them is not worth megabytes a round.
            let blocks: Vec<_> = blocks
                .into_iter()
                .filter(|p| !images::is_gemini_picture(p))
                .collect();
            (
                json!(blocks),
                reason(api, candidate["finishReason"].as_str().unwrap_or_default()).into(),
            )
        }
        Api::Ollama => {
            let m = &value["message"];
            content = text(&m["content"]);
            thinking = text(&m["thinking"]);
            if let Some(cs) = m["tool_calls"].as_array() {
                for (i, c) in cs.iter().enumerate() {
                    calls.push(tool(
                        i as u64,
                        c["id"]
                            .as_str()
                            .map(|s| json!(s))
                            .unwrap_or_else(|| json!(call_id("ollama"))),
                        c["function"]["name"].clone(),
                        json!(
                            c["function"]
                                .get("arguments")
                                .cloned()
                                .unwrap_or_else(|| json!({}))
                                .to_string()
                        ),
                        false,
                    ));
                }
            }
            (
                value["message"].clone(),
                if value["done"] == true {
                    value["done_reason"].as_str().unwrap_or("stop").into()
                } else {
                    String::new()
                },
            )
        }
        Api::Chat => unreachable!(),
    };
    if !segments.is_empty() {
        message["reasoning_segments"] = json!(segments);
    }
    message["content"] = json!(content);
    if !thinking.is_empty() {
        message["reasoning_content"] = json!(thinking);
    }
    if !calls.is_empty() {
        message["tool_calls"] = json!(calls);
    }
    let mut response = json!({"choices":[{"message":message,"finish_reason":if finish.is_empty(){Value::Null}else{json!(finish)}}],"usage":usage(api,&value)});
    let failure = match api {
        Api::Anthropic => refusal(&value),
        Api::Gemini => gemini_failure(&value["candidates"][0]["finishReason"]),
        _ => None,
    };
    if let Some(failure) = failure {
        response["error"] = failure;
    }
    Ok(
        json!({"response":response,"done":!finish.is_empty() || api==Api::Responses && value["status"].is_null() && value["output"].is_array(),"opaque":opaque}),
    )
}

/// Thinking to show: a paragraph of its own where a block brings the first of its text
/// after that of another.
fn thought(state: &mut Value, text: &Value) -> Value {
    let Some(shown) = text.as_str().filter(|text| !text.is_empty()) else {
        return text.clone();
    };
    let apart = state["apart"] == true;
    state["apart"] = json!(false);
    state["thought"] = json!(true);
    json!(if apart {
        format!("\n\n{shown}")
    } else {
        shown.to_owned()
    })
}

pub(crate) fn event(api: Api, value: Value, state: &mut Value) -> Result<Value, String> {
    if let Some(e) = error(&value) {
        return Ok(json!({"events":[{"error":e}]}));
    }
    let mut delta = json!({});
    let mut patches = Vec::new();
    let mut segments = Vec::new();
    let mut done = false;
    let mut finished = false;
    let mut finish = Value::Null;
    let mut metrics = usage(api, &value);
    let mut failure = None;
    if api == Api::Chat {
        if value["janus_stream_done"] == true || value["janus_stream_eof"] == true {
            done = value["janus_stream_done"] == true || state["finish"].is_string();
            return Ok(json!({"events":[],"done":done,"reasoning_finished":done}));
        }
        // Some services send an empty reason with every part: only a real one ends it.
        if let Some(r) = value
            .pointer("/choices/0/finish_reason")
            .filter(|v| v.as_str().is_some_and(|reason| !reason.is_empty()))
        {
            state["finish"] = r.clone();
        }
        if value.pointer("/choices/0/delta/tool_calls").is_some() {
            state["tools"] = json!(true);
        }
        let mut value = value;
        value["usage"] = metrics;
        if value
            .pointer("/choices/0/delta")
            .is_some_and(Value::is_object)
        {
            chat_reasoning(&mut value["choices"][0]["delta"]);
            chat_images(&mut value["choices"][0]["delta"]);
        }
        if let Some(delta) = value.pointer("/choices/0/delta").filter(|v| v.is_object()) {
            patch(&mut patches, "/0/role".into(), json!("assistant"), false);
            // Gemini 3 signs its calls (`extra_content.google.thought_signature`) and
            // refuses a next request whose calls come back unsigned; the signature is
            // kept by the call's id, which only a call's first part may carry.
            for call in delta["tool_calls"].as_array().into_iter().flatten() {
                let index = call["index"].as_u64().unwrap_or(0).to_string();
                if let Some(id) = call["id"].as_str().filter(|id| !id.is_empty()) {
                    state["call_ids"][&index] = json!(id);
                }
                if call["extra_content"].is_object()
                    && let Some(id) = state["call_ids"][&index].as_str()
                {
                    patch(
                        &mut patches,
                        format!(
                            "/0/call_extras/{}",
                            id.replace('~', "~0").replace('/', "~1")
                        ),
                        call["extra_content"].clone(),
                        false,
                    );
                }
            }
            if let Some(s) = delta["encrypted_content"].as_str() {
                patch(&mut patches, "/0/encrypted_content".into(), json!(s), true);
            }
            // The name vLLM, Groq, Together and Cerebras give thinking, and take it back
            // under.
            if let Some(s) = delta["reasoning"].as_str().filter(|s| !s.is_empty())
                && !delta["reasoning_content"].is_string()
            {
                patch(&mut patches, "/0/reasoning".into(), json!(s), true);
            }
            if let Some(blocks) = delta["content"].as_array() {
                let mut n = state["blocks"].as_u64().unwrap_or(0);
                for block in blocks {
                    patch(
                        &mut patches,
                        format!("/0/content/{n}"),
                        block.clone(),
                        false,
                    );
                    n += 1;
                }
                state["blocks"] = json!(n);
            }
            if let Some(details) = delta["reasoning_details"].as_array() {
                for detail in details {
                    let key = if let Some(index) = detail["index"].as_u64() {
                        format!("index:{index}")
                    } else {
                        format!("id:{}:{}", detail["id"], detail["type"])
                    };
                    if state.get("details").is_none() {
                        state["details"] = json!({});
                    }
                    let index = state["details"]
                        .get(&key)
                        .and_then(Value::as_u64)
                        .unwrap_or_else(|| state["details"].as_object().unwrap().len() as u64);
                    state["details"][&key] = json!(index);
                    if let Some(fields) = detail.as_object() {
                        for (key, value) in fields {
                            if value.is_null() {
                                continue;
                            }
                            patch(
                                &mut patches,
                                format!(
                                    "/0/reasoning_details/{index}/{}",
                                    key.replace('~', "~0").replace('/', "~1")
                                ),
                                value.clone(),
                                matches!(key.as_str(), "text" | "summary" | "data" | "signature")
                                    && value.is_string(),
                            );
                        }
                    }
                }
            }
        }
        return Ok(json!({"events":[value],"opaque_patches":patches}));
    }
    let index = value["index"].as_u64().unwrap_or(0);
    let was_thinking = state["thinking"] == true;
    match api {
        Api::Anthropic => match value["type"].as_str().unwrap_or_default() {
            "content_block_start" => {
                let b = &value["content_block"];
                state["thinking"] = json!(matches!(
                    b["type"].as_str(),
                    Some("thinking" | "redacted_thinking")
                ));
                patch(&mut patches, format!("/{index}"), b.clone(), false);
                match b["type"].as_str() {
                    Some("thinking") => {
                        state["apart"] = state["thought"].clone();
                        delta["reasoning_content"] = thought(state, &b["thinking"]);
                    }
                    Some("text") => delta["content"] = b["text"].clone(),
                    Some("tool_use") => {
                        let has_args = b["input"].as_object().is_some_and(|a| !a.is_empty());
                        if state.get("tools").is_none() {
                            state["tools"] = json!({});
                        }
                        state["tools"][index.to_string()] = json!({"has_args":has_args});
                        delta["tool_calls"] = json!([tool(
                            index,
                            b["id"].clone(),
                            b["name"].clone(),
                            json!(if has_args {
                                b["input"].to_string()
                            } else {
                                String::new()
                            }),
                            false
                        )]);
                    }
                    _ => {}
                }
            }
            "content_block_delta" => {
                let d = &value["delta"];
                match d["type"].as_str() {
                    Some("text_delta") => {
                        delta["content"] = d["text"].clone();
                        patch(
                            &mut patches,
                            format!("/{index}/text"),
                            d["text"].clone(),
                            true,
                        );
                    }
                    Some("thinking_delta") => {
                        delta["reasoning_content"] = thought(state, &d["thinking"]);
                        patch(
                            &mut patches,
                            format!("/{index}/thinking"),
                            d["thinking"].clone(),
                            true,
                        );
                    }
                    Some("signature_delta") => patch(
                        &mut patches,
                        format!("/{index}/signature"),
                        d["signature"].clone(),
                        true,
                    ),
                    Some("input_json_delta") => {
                        if state.pointer(&format!("/tools/{index}")).is_none() {
                            return Err(t!(
                                "工具参数缺少 content_block_start",
                                "The tool arguments are missing content_block_start"
                            )
                            .into());
                        }
                        state["tools"][index.to_string()]["has_args"] = json!(true);
                        delta["tool_calls"] = json!([tool(
                            index,
                            Value::Null,
                            Value::Null,
                            d["partial_json"].clone(),
                            false
                        )]);
                    }
                    _ => {}
                }
            }
            "content_block_stop" => {
                finished = true;
                state["thinking"] = json!(false);
                if state.pointer(&format!("/tools/{index}/has_args")) == Some(&json!(false)) {
                    delta["tool_calls"] =
                        json!([tool(index, Value::Null, Value::Null, json!("{}"), false)]);
                }
            }
            "message_delta" => {
                if let Some(r) = value["delta"]["stop_reason"].as_str() {
                    finish = json!(reason(api, r));
                    state["finish"] = finish.clone();
                    failure = refusal(&value["delta"]);
                }
            }
            "message_stop" => {
                done = true;
                finish = state["finish"].clone();
            }
            _ => {}
        },
        Api::Gemini => {
            if let Some(r) = value
                .pointer("/promptFeedback/blockReason")
                .and_then(Value::as_str)
            {
                return Err(endings::blocked_by_gemini(r));
            }
            let candidate = &value["candidates"][0];
            let mut texts = String::new();
            let mut thoughts = String::new();
            let mut calls = Vec::new();
            let mut next = state["next"].as_u64().unwrap_or(0);
            if let Some(parts) = candidate["content"]["parts"].as_array() {
                for p in parts {
                    if !images::is_gemini_picture(p) {
                        patch(&mut patches, format!("/{next}"), p.clone(), false);
                    }
                    if p["thought"] == true {
                        thoughts.push_str(p["text"].as_str().unwrap_or_default());
                    } else {
                        texts.push_str(p["text"].as_str().unwrap_or_default());
                    }
                    if let Some((mime, data)) = images::gemini_part(p) {
                        texts.push_str(&images::markdown(mime, data));
                    }
                    if let Some(f) = p.get("functionCall") {
                        calls.push(tool(
                            next,
                            f["id"]
                                .as_str()
                                .map(|s| json!(s))
                                .unwrap_or_else(|| json!(call_id("gemini"))),
                            f["name"].clone(),
                            json!(
                                f.get("args")
                                    .cloned()
                                    .unwrap_or_else(|| json!({}))
                                    .to_string()
                            ),
                            false,
                        ));
                    }
                    next += 1;
                }
            }
            state["next"] = json!(next);
            if !texts.is_empty() {
                delta["content"] = json!(texts);
                finished = true;
            }
            if !thoughts.is_empty() {
                delta["reasoning_content"] = json!(thoughts);
            }
            if !calls.is_empty() {
                delta["tool_calls"] = json!(calls);
                finished = true;
            }
            // Where to go on from, given as the reply is written.
            if candidate["continuationToken"].is_string() {
                state["continuation"] = candidate["continuationToken"].clone();
            }
            if let Some(r) = candidate["finishReason"].as_str() {
                failure = gemini_failure(&candidate["finishReason"]);
                if r != "CONTINUATION" {
                    state["continuation"] = Value::Null;
                }
                done = true;
                finish = json!(reason(api, r));
            }
        }
        Api::Responses => {
            let index = value["output_index"].as_u64().unwrap_or(0);
            match value["type"].as_str().unwrap_or_default() {
                "response.output_text.delta" | "response.refusal.delta" => {
                    let mut text = value["delta"].as_str().unwrap_or_default().to_owned();
                    if state["text_index"].is_number() && state["text_index"] != json!(index) {
                        text = format!("\n\n{text}");
                    }
                    state["text_index"] = json!(index);
                    state["text"] = json!(true);
                    delta["content"] = json!(text);
                    finished = true;
                }
                kind if kind.starts_with("response.reasoning_") => {
                    let summary = kind.starts_with("response.reasoning_summary_");
                    if let Some(text) = value
                        .get(if kind.ends_with(".delta") {
                            "delta"
                        } else {
                            "text"
                        })
                        .or_else(|| value.pointer("/part/text"))
                        .and_then(Value::as_str)
                    {
                        segments.push(json!({"item":index,"part":value[if summary{"summary_index"}else{"content_index"}].as_u64().unwrap_or(0),"kind":if summary{"summary"}else{"content"},"text":text,"replace":!kind.ends_with(".delta")}));
                    }
                    if kind.ends_with(".done") {
                        finished = true;
                    }
                }
                "response.output_item.added" | "response.output_item.done" => {
                    let item = &value["item"];
                    state["thinking"] = json!(
                        value["type"] == "response.output_item.added"
                            && item["type"] == "reasoning"
                    );
                    segments.extend(reasoning_parts(index, item));
                    patch(&mut patches, format!("/{index}"), item.clone(), false);
                    if item["type"] == "function_call" {
                        if state.get("tools").is_none() {
                            state["tools"] = json!({});
                        }
                        let key = index.to_string();
                        let replace = state["tools"].get(&key).is_some();
                        state["tools"][&key] = json!(true);
                        delta["tool_calls"] = json!([tool(
                            index,
                            item["call_id"].clone(),
                            item["name"].clone(),
                            item["arguments"].clone(),
                            replace
                        )]);
                    }
                    if value["type"] == "response.output_item.done" && item["type"] == "reasoning" {
                        finished = true;
                    }
                }
                "response.function_call_arguments.delta" => {
                    delta["tool_calls"] = json!([tool(
                        index,
                        Value::Null,
                        Value::Null,
                        value["delta"].clone(),
                        false
                    )])
                }
                "response.function_call_arguments.done" => {
                    delta["tool_calls"] = json!([tool(
                        index,
                        Value::Null,
                        Value::Null,
                        value["arguments"].clone(),
                        true
                    )])
                }
                "response.completed" | "response.incomplete" => {
                    let response = &value["response"];
                    metrics = usage(api, response);
                    let full = complete(api, response.clone())?;
                    let m = &full["response"]["choices"][0]["message"];
                    if let Some(s) = m["reasoning_segments"].as_array() {
                        segments.extend(s.iter().cloned());
                    }
                    if state["text"] != true {
                        delta["content"] = m["content"].clone();
                    }
                    if let Some(calls) = m["tool_calls"].as_array() {
                        delta["tool_calls"] = json!(
                            calls
                                .iter()
                                .map(|c| {
                                    let mut c = c.clone();
                                    c["replace"] = json!(true);
                                    c
                                })
                                .collect::<Vec<_>>()
                        );
                    }
                    if let Some(items) = response["output"].as_array() {
                        for (i, item) in items.iter().enumerate() {
                            patch(&mut patches, format!("/{i}"), item.clone(), false);
                        }
                    }
                    finish = full["response"]["choices"][0]["finish_reason"].clone();
                    done = true;
                }
                _ => {}
            }
        }
        Api::Ollama => {
            let m = &value["message"];
            delta["content"] = m["content"].clone();
            delta["reasoning_content"] = m["thinking"].clone();
            let mut next = state["next"].as_u64().unwrap_or(0);
            if let Some(calls) = m["tool_calls"].as_array() {
                delta["tool_calls"] = json!(
                    calls
                        .iter()
                        .map(|c| {
                            let i = next;
                            next += 1;
                            tool(
                                i,
                                c["id"]
                                    .as_str()
                                    .map(|s| json!(s))
                                    .unwrap_or_else(|| json!(call_id("ollama"))),
                                c["function"]["name"].clone(),
                                json!(
                                    c["function"]
                                        .get("arguments")
                                        .cloned()
                                        .unwrap_or_else(|| json!({}))
                                        .to_string()
                                ),
                                false,
                            )
                        })
                        .collect::<Vec<_>>()
                );
            }
            state["next"] = json!(next);
            done = value["done"] == true;
            finished = done
                || m["content"].as_str().is_some_and(|s| !s.is_empty())
                || m["tool_calls"].is_array();
            if done {
                finish = json!(value["done_reason"].as_str().unwrap_or("stop"));
            }
        }
        Api::Chat => unreachable!(),
    }
    if !segments.is_empty() {
        delta["reasoning_segments"] = json!(segments);
    }
    let mut events =
        vec![json!({"choices":[{"delta":delta,"finish_reason":finish}],"usage":metrics})];
    if let Some(failure) = failure {
        events.push(json!({ "error": failure }));
    }
    // Some models think for minutes before any of it can be shown, and the service keeps
    // the stream open meanwhile with empty deltas and pings. Until the thinking closes,
    // each says the model is still at work; a ping at any other time says only that the
    // connection is up.
    let alive = was_thinking || state["thinking"] == true;
    Ok(
        json!({"events":events,"done":done,"alive":alive,"reasoning_finished":finished,"opaque_patches":patches}),
    )
}

/// The error a reply Anthropic's service declined, or stopped partway, stands for.
fn refusal(ended: &Value) -> Option<Value> {
    (ended["stop_reason"] == "refusal")
        .then(|| json!({"message": endings::refusal(&ended["stop_details"])}))
}

/// The error a finish reason of Google's stands for, unless the reply is whole or cut off
/// at a limit. An answer the model got wrong is one that asking again may fix.
fn gemini_failure(reason: &Value) -> Option<Value> {
    let reason = reason.as_str()?;
    let wrong = matches!(
        reason,
        "MALFORMED_FUNCTION_CALL" | "UNEXPECTED_TOOL_CALL" | "MALFORMED_RESPONSE"
    );
    (!matches!(reason, "STOP" | "MAX_TOKENS" | "CONTINUATION")).then(|| {
        json!({
            "message": endings::stopped_by_gemini(reason),
            "code": wrong.then_some(crate::inference::errors::UNUSABLE),
        })
    })
}

pub(crate) fn http_error(args: &Value) -> Value {
    let body = &args["body"];
    let detail = [
        "/error/message",
        "/response/error/message",
        "/response/incomplete_details/reason",
        "/incomplete_details/reason",
        "/error",
        "/message",
        "/detail",
        "/error_description",
    ]
    .iter()
    .find_map(|p| body.pointer(p).and_then(Value::as_str))
    .or_else(|| body.as_str())
    .map(str::to_owned)
    .or_else(|| validation_errors(&body["detail"]))
    .unwrap_or_default();
    let detail = match crate::inference::errors::upstream(body) {
        Some(behind) if !detail.is_empty() => format!("{detail} ({behind})"),
        Some(behind) => behind,
        None => detail,
    };
    // llama.cpp's server gives the numbers of a request too long beside the message.
    let count = |name: &str| body["error"][name].as_u64();
    let detail = match (count("n_prompt_tokens"), count("n_ctx")) {
        (Some(sent), Some(window)) if !detail.contains(&window.to_string()) => {
            format!("{detail} (n_prompt_tokens: {sent}, n_ctx: {window})")
        }
        _ => detail,
    };
    // Zhipu gives its codes as text, and some gateways as numbers.
    let code = match body.pointer("/error/code") {
        Some(Value::String(code)) => code.clone(),
        Some(Value::Number(code)) => code.to_string(),
        _ => String::new(),
    };
    let code = code.as_str();
    // Out of credit, or a day's quota used up: no retry soon will go through.
    let kind = body
        .pointer("/error/type")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let limit = mentions_context_limit(&format!("{code} {kind} {detail}"));
    let details = body
        .pointer("/error/details")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();
    // Anthropic tells the limit on a month's spend from a rate limit by a code of its own.
    let own_code = body
        .pointer("/error/details/error_code")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let words = detail.to_ascii_lowercase();
    // A limit on use that lifts within a minute is one on the rate of requests.
    let passing = args["wait"].as_f64().is_some_and(|seconds| seconds <= 60.);
    // Moonshot's for an account out of credit, Zhipu's for a balance or plan used up, which
    // say when access returns, and DashScope's for an account in arrears. Anthropic,
    // Moonshot and MiniMax say only in words that the use an account or plan includes is
    // over.
    let quota = [code, kind, own_code].iter().any(|word| {
        matches!(
            *word,
            "insufficient_quota"
                | "billing_hard_limit_reached"
                | "billing_not_active"
                | "exceeded_current_quota_error"
                | "enforced_spend_limit_reached"
                | "1113"
                | "1308"
                | "1309"
                | "1310"
                | "1316"
                | "1317"
                | "1318"
                | "1319"
                | "1320"
                | "1321"
                | "Arrearage"
        )
    }) || words.contains("credit balance is too low")
        || !passing && words.contains("usage limit")
        || details.iter().any(|detail| {
            detail["violations"].as_array().is_some_and(|violations| {
                violations.iter().any(|violation| {
                    violation["quotaId"]
                        .as_str()
                        .is_some_and(|id| id.contains("PerDay"))
                })
            })
        });
    // How long Gemini says to wait, as "45s"; one too long to be a time, as "1e300s",
    // is left out.
    let retry_seconds = details.iter().find_map(|detail| {
        detail["retryDelay"]
            .as_str()?
            .strip_suffix('s')?
            .parse::<f64>()
            .ok()
            .filter(|&seconds| std::time::Duration::try_from_secs_f64(seconds).is_ok())
    });
    json!({"message":detail,"context_limit":limit,"quota":quota,"retry_seconds":retry_seconds})
}

/// What a FastAPI service, such as vLLM behind many gateways, lists as wrong with a
/// request: each field by its place in the body, with what is wrong with it.
fn validation_errors(detail: &Value) -> Option<String> {
    let listed = detail
        .as_array()?
        .iter()
        .filter_map(|item| {
            let problem = item["msg"].as_str()?;
            let place = item["loc"]
                .as_array()
                .map(|loc| {
                    loc.iter()
                        .map(|part| {
                            part.as_str()
                                .map_or_else(|| part.to_string(), str::to_owned)
                        })
                        .collect::<Vec<_>>()
                        .join(".")
                })
                .unwrap_or_default();
            Some(if place.is_empty() {
                problem.to_owned()
            } else {
                format!("{place}: {problem}")
            })
        })
        .collect::<Vec<_>>();
    (!listed.is_empty()).then(|| listed.join("; "))
}

/// Whether an error's code and message say the request was too long for the model, in
/// the words the services Janus has presets for use.
pub(crate) fn mentions_context_limit(text: &str) -> bool {
    let text = text.to_ascii_lowercase();
    [
        "context_length_exceeded",
        "context_window_exceeded",
        "maximum context length",
        "context window exceeded",
        "exceeds the context window",
        "prompt is too long",
        "input is too long",
        "input token count exceeds",
        "too many input tokens",
        "exceeds the maximum number of tokens",
        "exceed context limit",
        "exceeded model token limit",
        "range of input length should be",
        "prompt exceeds max length",
        "maximum prompt length",
        "上下文长度超",
        "上下文窗口超",
        // llama.cpp's server, now and before.
        "exceed_context_size_error",
        "exceeds the available context size",
        "larger than the max context size",
        // LM Studio, with the model loaded with a shorter context than the request.
        "context length of only",
        "greater than the context length",
        // SGLang.
        "longer than the model's context length",
    ]
    .iter()
    .any(|s| text.contains(s))
}
