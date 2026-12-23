use crate::inference::native::{
    binding, cache,
    model::{Api, ModelService, Provider},
    reasoning, schema,
};
use crate::inference::wire_types::{Auth, Framing, WireRequest};
use serde_json::{Value, json};

pub(crate) fn auth(service: &ModelService, api: Api) -> Auth {
    let minimax = service.provider == Provider::MiniMax
        || reqwest::Url::parse(&service.base_url)
            .ok()
            .is_some_and(|u| {
                matches!(
                    u.host_str(),
                    Some("api.minimax.io" | "api.minimax.chat" | "api.minimaxi.com")
                )
            });
    let mut auth = match api {
        Api::Anthropic => Auth {
            header: if minimax {
                "authorization"
            } else {
                "x-api-key"
            }
            .into(),
            prefix: if minimax { "Bearer " } else { "" }.into(),
            headers: [("anthropic-version".into(), "2023-06-01".into())].into(),
        },
        Api::Gemini => Auth {
            header: "x-goog-api-key".into(),
            prefix: String::new(),
            headers: Default::default(),
        },
        _ => Auth::default(),
    };
    if api == Api::Anthropic && reasoning::apply::interleaves(service) {
        auth.headers.insert(
            "anthropic-beta".into(),
            "interleaved-thinking-2025-05-14".into(),
        );
    }
    auth
}
pub(crate) fn path(service: &ModelService, api: Api, suffix: &str) -> String {
    let url = reqwest::Url::parse(&service.base_url).ok();
    let root = url.as_ref().is_some_and(|u| u.path() == "/");
    // Ollama's address as tools for OpenAI's format give it, `…:11434/v1`, holds its own
    // API beside it.
    if api == Api::Ollama
        && url
            .as_ref()
            .is_some_and(|u| u.path().trim_end_matches('/').ends_with("/v1"))
    {
        return format!("../api/{suffix}");
    }
    // Claude's own clients add `/v1/messages` to the address, and services give theirs
    // for them, as DeepSeek's `…/anthropic`: one without a version at the end gets it.
    let versioned = url.as_ref().is_some_and(|u| {
        u.path_segments()
            .and_then(|mut segments| segments.rfind(|segment| !segment.is_empty()))
            .and_then(|last| last.strip_prefix('v'))
            .is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_digit()))
    });
    let prefix = match api {
        Api::Anthropic if url.is_some() && !versioned => "v1/",
        Api::Gemini if root => "v1beta/",
        Api::Ollama if root => "api/",
        _ => "",
    };
    format!("{prefix}{suffix}")
}
/// Whether `model` is a Gemini of the third generation or later, as `gemini-3-pro`,
/// `gemini-3.1-flash` or `gemini-4-…`: one that thinks and signs its calls, and refuses
/// calls of the turn in progress that come without a signature.
fn signs_calls(model: &str) -> bool {
    let model = model.to_ascii_lowercase();
    model.match_indices("gemini-").any(|(at, found)| {
        let generation: String = model[at + found.len()..]
            .chars()
            .take_while(char::is_ascii_digit)
            .collect();
        generation
            .parse::<u32>()
            .is_ok_and(|generation| generation >= 3)
    })
}

/// A recorded call's arguments as the object the call ran with, for the protocols that
/// replay them as one: mended as they were to run, and as none where they never parsed,
/// rather than failing every later request of the chat (as after a change of model).
fn recorded_arguments(call: &Value) -> Value {
    match &call["function"]["arguments"] {
        Value::String(source) => {
            crate::workspace::tools::arguments(source).unwrap_or_else(|_| json!({}))
        }
        object @ Value::Object(_) => object.clone(),
        _ => json!({}),
    }
}

/// Whether a call Gemini made and a recorded one name one tool, also where Janus took
/// the call under the name of the tool it meant (`default_api.read_file`).
fn same_tool(made: &Value, recorded: &Value) -> bool {
    use crate::agent::tools::catalog::{bare, key};
    match (made.as_str(), recorded.as_str()) {
        (Some(made), Some(recorded)) => made == recorded || key(bare(made)) == key(bare(recorded)),
        _ => made == recorded,
    }
}

fn parts(content: &Value, role: &Value, api: Api) -> Result<Vec<Value>, String> {
    let mut parts = if let Some(text) = content.as_str() {
        vec![json!({"type":"text","text":text})]
    } else {
        content.as_array().cloned().unwrap_or_default()
    };
    // Claude and Gemini refuse blank text, which a round that only called tools has when
    // it is replayed without the provider's own blocks, as after switching models.
    if matches!(api, Api::Anthropic | Api::Gemini) {
        parts.retain(|part| {
            part["type"] != "text" || part["text"].as_str().is_some_and(|t| !t.trim().is_empty())
        });
    }
    parts.into_iter().map(|part|Ok(match part["type"].as_str(){
        Some("text")=>match api {Api::Responses=>json!({"type":if role=="assistant"{"output_text"}else{"input_text"},"text":part["text"]}),Api::Gemini=>json!({"text":part["text"]}),_=>part},
        Some("image_url"|"file")=>{
            let image=part["type"]=="image_url";
            let data=if image {part.pointer("/image_url/url")}else{part.pointer("/file/file_data")}.and_then(Value::as_str).ok_or("Missing attachment data")?;
            let (mime,encoded)=data.strip_prefix("data:").and_then(|s|s.split_once(";base64,")).ok_or("Attachments require inline base64 data")?;
            match api {
                Api::Responses if image=>json!({"type":"input_image","image_url":data}),
                Api::Responses=>json!({"type":"input_file","filename":part["file"]["filename"],"file_data":data}),
                Api::Anthropic=>json!({"type":if image{"image"}else{"document"},"source":{"type":"base64","media_type":mime,"data":encoded}}),
                Api::Gemini=>json!({"inlineData":{"mimeType":mime,"data":encoded}}),
                Api::Chat=>part,
                Api::Ollama=>return Err("Ollama attachments are encoded separately".into()),
            }
        },
        _=>return Err("Unsupported canonical attachment".into()),
    })).collect()
}
/// Adds `message` to a chat, one of the user's to the message before it where that is the
/// user's too. A stopped reply leaves two in a row, and the labels of folded steps stand
/// behind the request they belong to: the chat templates of many local models refuse that.
fn add(output: &mut Vec<Value>, mut message: Value) {
    let before = output.last_mut();
    let Some(before) = before.filter(|b| b["role"] == "user" && message["role"] == "user") else {
        output.push(message);
        return;
    };
    before["content"] = match (before["content"].take(), message["content"].take()) {
        (Value::String(text), Value::String(more)) => {
            let texts = [text, more].into_iter().filter(|t| !t.trim().is_empty());
            json!(texts.collect::<Vec<_>>().join("\n\n"))
        }
        (mut content, mut more) => {
            cache::split(&mut content);
            cache::split(&mut more);
            let parts = [content, more]
                .into_iter()
                .filter_map(|content| match content {
                    Value::Array(parts) => Some(parts),
                    _ => None,
                });
            Value::Array(parts.flatten().collect())
        }
    };
    // Ollama takes pictures beside the text.
    let images = message.as_object_mut().and_then(|m| m.remove("images"));
    if let Some(Value::Array(mut more)) = images {
        match before["images"].as_array_mut() {
            Some(images) => images.append(&mut more),
            None => before["images"] = Value::Array(more),
        }
    }
}
fn native(history: &Value, index: usize) -> Vec<Value> {
    let Some(output) = history.get(index).and_then(|h| h["output"].as_array()) else {
        return vec![];
    };
    let value = output.iter().find_map(|o| o.get("janus_provider_output"));
    value.map(blocks).unwrap_or_default()
}
/// The items of a list a service sent whole, or that a stream filled in under each
/// item's number.
pub(crate) fn blocks(value: &Value) -> Vec<Value> {
    match value {
        Value::Array(items) => items.clone(),
        Value::Object(items) => {
            let mut items = items
                .iter()
                .filter_map(|(i, v)| i.parse::<u64>().ok().map(|i| (i, v.clone())))
                .collect::<Vec<_>>();
            items.sort_by_key(|(i, _)| *i);
            items.into_iter().map(|(_, v)| v).collect()
        }
        _ => vec![],
    }
}
pub(crate) fn request(
    service: &ModelService,
    api: Api,
    source: Value,
    history: Value,
    context_window: u32,
) -> Result<WireRequest, String> {
    let messages = source["messages"]
        .as_array()
        .ok_or("Missing canonical messages")?;
    let fitted;
    let messages = match id_rule(service, api) {
        Some(rule) => {
            fitted = fit_call_ids(messages, rule);
            &fitted
        }
        None => messages,
    };
    let mut output = Vec::new();
    let mut system = Vec::new();
    let mut turn = 0;
    let wants_thinking = api == Api::Chat && wants_thinking(service);
    let labels = api == Api::Responses && service.labels_answers();
    let binds = binding::binds(service, api);
    let marks = api == Api::Chat && cache::takes_marks(service);
    let points = api == Api::Responses && cache::takes_points(service);
    let mut names = std::collections::BTreeMap::new();
    for message in messages {
        let role = &message["role"];
        let content = &message["content"];
        let point = message[binding::CACHE_POINT] == true;
        if role == "system" && api != Api::Chat && api != Api::Ollama {
            if let Some(s) = content.as_str() {
                system.push(s.to_owned());
            }
            continue;
        }
        let calls = message["tool_calls"].as_array();
        let (mut opaque, record) = if calls.is_some() {
            let o = native(&history, turn);
            let record = binding::recorded(&history, turn).filter(|_| binds);
            turn += 1;
            (o, record)
        } else {
            (vec![], None)
        };
        // A service may have answered earlier rounds in the other of OpenAI's formats: only
        // what was written in this one goes back. Responses items carry a type, and a Chat
        // message does not.
        if matches!(api, Api::Chat | Api::Responses) {
            opaque.retain(|item| item["type"].is_string() == (api == Api::Responses));
        }
        match api {
            Api::Chat => {
                if content
                    .as_array()
                    .is_some_and(|p| p.iter().any(|p| p["type"] == "file"))
                    && !matches!(service.provider, Provider::OpenAi | Provider::OpenRouter)
                {
                    return Err(t!(
                        "当前模型服务不支持直接读取 PDF",
                        "The current model service cannot read PDFs directly"
                    )
                    .into());
                }
                let mut m = opaque
                    .first()
                    .filter(|m| m.is_object())
                    .cloned()
                    .unwrap_or_else(|| message.clone());
                let extras = call_extras(&mut m);
                if let Some(fields) = message.as_object() {
                    for (key, value) in fields {
                        if key != "content" || m.get("content").is_none() {
                            m[key] = value.clone();
                        }
                    }
                }
                m.as_object_mut().unwrap().remove(binding::CACHE_POINT);
                // A reply that was cut off goes back like a round, with no calls.
                if calls.is_some_and(Vec::is_empty) {
                    m.as_object_mut().unwrap().remove("tool_calls");
                }
                sign_chat_calls(service, &mut m, &extras);
                for key in ["content", "reasoning_details"] {
                    if let Some(items) = m[key].as_object() {
                        let mut items = items
                            .iter()
                            .filter_map(|(k, v)| k.parse::<u64>().ok().map(|k| (k, v.clone())))
                            .collect::<Vec<_>>();
                        items.sort_by_key(|(k, _)| *k);
                        m[key] = json!(items.into_iter().map(|(_, v)| v).collect::<Vec<_>>());
                    }
                }
                // The same thinking twice, once in blocks a service may have signed.
                if m["reasoning_details"]
                    .as_array()
                    .is_some_and(|details| !details.is_empty())
                {
                    m.as_object_mut().unwrap().remove("reasoning");
                }
                // Mistral and Groq refuse fields they do not know: they get back only
                // the thinking they wrote themselves, never another service's.
                let strict = matches!(service.provider, Provider::Mistral | Provider::Groq);
                let preserve = !opaque.is_empty()
                    || service.wants_thinking
                    || !strict
                        && (service.provider != Provider::OpenAi
                            || ["deepseek", "kimi", "glm", "qwen"]
                                .iter()
                                .any(|s| service.model.to_ascii_lowercase().contains(s)));
                if !preserve {
                    m.as_object_mut().unwrap().remove("reasoning_content");
                }
                // An answer another model wrote came without its thinking: that there was
                // none is said, not left out.
                if wants_thinking && role == "assistant" && !m["reasoning_content"].is_string() {
                    m["reasoning_content"] = json!("");
                }
                // Mistral's models refuse a user message straight after tool results,
                // as the pictures a tool returned are sent: a word from the assistant
                // goes between.
                if role == "user"
                    && mistral_family(service)
                    && output
                        .last()
                        .is_some_and(|last: &Value| last["role"] == "tool")
                {
                    output.push(json!({"role":"assistant","content":"OK."}));
                }
                if let Some(record) = record {
                    m[binding::MARK] = record;
                }
                if marks {
                    cache::split(&mut m["content"]);
                    if point
                        && role != "system"
                        && let Some(parts) = m["content"].as_array_mut()
                    {
                        cache::mark(parts);
                    }
                }
                add(&mut output, m);
            }
            Api::Responses => {
                if role == "tool" {
                    output.push(json!({"type":"function_call_output","call_id":message["tool_call_id"],"output":content}));
                    continue;
                }
                if !opaque.is_empty() {
                    if let Some(calls) = calls {
                        for call in calls {
                            if let Some(item) = opaque.iter_mut().find(|i| {
                                i["type"] == "function_call" && i["call_id"] == call["id"]
                            }) {
                                item["arguments"] = call["function"]["arguments"].clone();
                                item["name"] = call["function"]["name"].clone();
                            }
                        }
                    }
                    output.append(&mut opaque);
                    continue;
                }
                if !content.is_null() && content != "" {
                    let mut parts = parts(content, role, api)?;
                    if point && points {
                        cache::mark_input(&mut parts);
                    }
                    let mut item = json!({"type":"message","role":role,"content":parts});
                    // What was said before a call is commentary, and what ended a turn
                    // its answer; the model's own items, above, have their labels.
                    if labels && role == "assistant" {
                        item["phase"] = json!(match calls {
                            Some(calls) if !calls.is_empty() => "commentary",
                            _ => "final_answer",
                        });
                    }
                    output.push(item);
                }
                if let Some(calls) = calls {
                    for call in calls {
                        output.push(json!({"type":"function_call","call_id":call["id"],"name":call["function"]["name"],"arguments":call["function"]["arguments"]}));
                    }
                }
            }
            Api::Anthropic => {
                let (role, mut blocks) = if role == "tool" {
                    (
                        "user",
                        vec![
                            json!({"type":"tool_result","tool_use_id":message["tool_call_id"],"content":content}),
                        ],
                    )
                } else {
                    let mut blocks = if opaque.is_empty() {
                        parts(content, role, api)?
                    } else {
                        // A reply may have blank text before a call, which is refused when
                        // it is sent back. Without it, what was thought after it no longer
                        // stands where it was written.
                        let mut unchanged = true;
                        opaque.retain(|block| {
                            let blank = block["type"] == "text"
                                && block["text"].as_str().is_none_or(|t| t.trim().is_empty());
                            unchanged &= !blank;
                            !blank && (unchanged || !binds || !binding::thinking(block))
                        });
                        // The service's own calls, under the ids their results now use.
                        for block in &mut opaque {
                            if block["type"] == "tool_use"
                                && let Some(fitted) = block["id"]
                                    .as_str()
                                    .and_then(|id| fit_id(id, IdRule::Anthropic))
                            {
                                block["id"] = json!(fitted);
                            }
                        }
                        opaque
                    };
                    if let Some(calls) = calls {
                        for call in calls {
                            let input = recorded_arguments(call);
                            if let Some(block) = blocks
                                .iter_mut()
                                .find(|b| b["type"] == "tool_use" && b["id"] == call["id"])
                            {
                                block["input"] = input;
                                block.as_object_mut().unwrap().remove("_input_json");
                            } else {
                                blocks.push(json!({"type":"tool_use","id":call["id"],"name":call["function"]["name"],"input":input}));
                            }
                        }
                    }
                    (
                        if role == "assistant" {
                            "assistant"
                        } else {
                            "user"
                        },
                        blocks,
                    )
                };
                if blocks.is_empty() {
                    continue;
                }
                if point {
                    cache::mark(&mut blocks);
                }
                if let Some(previous) = output.last_mut().filter(|m: &&mut Value| m["role"] == role)
                {
                    // A reply that joins another message was not written there.
                    blocks.retain(|block| !binds || !binding::thinking(block));
                    previous["content"].as_array_mut().unwrap().extend(blocks);
                } else {
                    let mut message = json!({"role":role,"content":blocks});
                    if let Some(record) = record {
                        message[binding::MARK] = record;
                    }
                    output.push(message);
                }
            }
            Api::Gemini => {
                if role == "tool" {
                    let call = names.get(message["tool_call_id"].as_str().unwrap_or_default());
                    let mut response = json!({"name":call.and_then(|v:&Value|v["name"].as_str()).unwrap_or_default(),"response":{"result":content}});
                    if let Some(id) = call.and_then(|c| c.get("id")) {
                        response["id"] = id.clone();
                    }
                    if let Some(previous) = output.last_mut().filter(|m: &&mut Value| {
                        m["role"] == "user"
                            && m["parts"].as_array().is_some_and(|p| {
                                p.iter().any(|p| p.get("functionResponse").is_some())
                            })
                    }) {
                        previous["parts"]
                            .as_array_mut()
                            .unwrap()
                            .push(json!({"functionResponse":response}));
                    } else {
                        output.push(json!({"role":"user","parts":[{"functionResponse":response}]}));
                    }
                    continue;
                }
                let mut blocks = if opaque.is_empty() {
                    parts(content, role, api)?
                } else {
                    opaque
                };
                if let Some(calls) = calls {
                    // Each call answers to its own block: by id where Gemini gave one,
                    // otherwise the next unanswered block of that name, so parallel calls
                    // to one function keep apart.
                    let mut used = Vec::new();
                    for call in calls {
                        let position = blocks
                            .iter()
                            .position(|b| {
                                b["functionCall"]
                                    .get("id")
                                    .is_some_and(|id| id == &call["id"])
                            })
                            .or_else(|| {
                                blocks.iter().enumerate().position(|(index, b)| {
                                    !used.contains(&index)
                                        && same_tool(
                                            &b["functionCall"]["name"],
                                            &call["function"]["name"],
                                        )
                                })
                            });
                        used.extend(position);
                        let original = position.map(|index| &blocks[index]["functionCall"]);
                        let native=original.cloned().unwrap_or_else(||json!({"name":call["function"]["name"],"args":recorded_arguments(call)}));
                        names.insert(
                            call["id"].as_str().unwrap_or_default().to_owned(),
                            native.clone(),
                        );
                        if original.is_none() {
                            blocks.push(json!({"functionCall":native}));
                        }
                    }
                }
                if !blocks.is_empty() {
                    output.push(
                        json!({"role":if role=="assistant"{"model"}else{"user"},"parts":blocks}),
                    );
                }
            }
            Api::Ollama => {
                let mut m = message.clone();
                let mut texts = Vec::new();
                let mut images = Vec::new();
                if let Some(text) = content.as_str() {
                    texts.push(text.to_owned());
                } else if let Some(parts) = content.as_array() {
                    for p in parts {
                        match p["type"].as_str() {
                            Some("text") => {
                                texts.push(p["text"].as_str().unwrap_or_default().into())
                            }
                            Some("image_url") => images.push(
                                p["image_url"]["url"]
                                    .as_str()
                                    .and_then(|s| s.split_once(";base64,"))
                                    .ok_or("Invalid image")?
                                    .1
                                    .to_owned(),
                            ),
                            _ => {
                                return Err(t!(
                                    "Ollama 不支持直接读取 PDF",
                                    "Ollama cannot read PDFs directly"
                                )
                                .into());
                            }
                        }
                    }
                }
                m["content"] = json!(texts.join("\n\n"));
                m.as_object_mut().unwrap().remove(binding::CACHE_POINT);
                if !images.is_empty() {
                    m["images"] = json!(images);
                }
                if let Some(r) = m.as_object_mut().unwrap().remove("reasoning_content") {
                    m["thinking"] = r;
                }
                if let Some(calls) = calls {
                    let mut mapped = Vec::new();
                    for call in calls {
                        names.insert(
                            call["id"].as_str().unwrap_or_default().to_owned(),
                            call["function"]["name"].clone(),
                        );
                        mapped.push(json!({"function":{"name":call["function"]["name"],"arguments":recorded_arguments(call)}}));
                    }
                    m["tool_calls"] = json!(mapped);
                    if calls.is_empty() {
                        m.as_object_mut().unwrap().remove("tool_calls");
                    }
                }
                if role == "tool" {
                    m.as_object_mut().unwrap().remove("tool_call_id");
                    m["tool_name"] = names
                        .get(message["tool_call_id"].as_str().unwrap_or_default())
                        .cloned()
                        .unwrap_or_default();
                }
                add(&mut output, m);
            }
        }
    }
    let stream = source["stream"] != false;
    let mut body = match api {
        Api::Chat => {
            if marks {
                cache::mark_chat(&mut output);
            }
            let mut b = json!({"model":source["model"],"messages":output,"stream":stream});
            if stream
                && !matches!(
                    service.provider,
                    Provider::Mistral | Provider::Groq | Provider::Together
                )
            {
                b["stream_options"] = json!({"include_usage":true});
            }
            // OpenRouter draws only when asked for pictures, and refuses the request for
            // a model that cannot.
            if service.provider == Provider::OpenRouter
                && source["model"]
                    .as_str()
                    .is_some_and(crate::inference::images::draws)
            {
                b["modalities"] = json!(["image", "text"]);
            }
            if let Some(tokens) = service
                .max_output_tokens
                .or_else(|| default_output(service, Api::Chat))
            {
                // OpenAI's own API wants the newer field, and so does any address that
                // passes OpenAI's reasoning models through, such as Azure OpenAI, which
                // refuses the old one for them. Other gateways take the long-standing one.
                b[if service.official_openai()
                    || service.provider != Provider::OpenRouter
                        && openai_reasoning(source["model"].as_str().unwrap_or(""))
                {
                    "max_completion_tokens"
                } else {
                    "max_tokens"
                }] = json!(tokens);
            }
            b
        }
        Api::Responses => {
            let mut b = json!({"model":source["model"],"instructions":system.join("\n\n"),"input":output,"stream":stream,"store":false});
            if let Some(tokens) = service.max_output_tokens {
                b["max_output_tokens"] = json!(tokens);
            }
            b
        }
        Api::Anthropic => {
            // One mark closes the stable tools + system prefix, so every request of the
            // conversation reads it from the cache.
            let marks = cache::MARKS - usize::from(!system.is_empty());
            cache::mark_end(&mut output, marks);
            let mut b = json!({"model":source["model"],"messages":output,"stream":stream,"max_tokens":service.max_output_tokens.or_else(|| default_output(service, Api::Anthropic)).unwrap_or(8192)});
            if !system.is_empty() {
                b["system"] = json!([{"type":"text","text":system.join("\n\n"),"cache_control":cache::ephemeral()}]);
            }
            b
        }
        Api::Gemini => {
            let mut output = output;
            if source["model"].as_str().is_some_and(signs_calls) {
                sign_foreign_calls(&mut output);
            }
            let mut b = json!({"contents":output});
            if !system.is_empty() {
                b["systemInstruction"] =
                    json!({"parts":system.iter().map(|s|json!({"text":s})).collect::<Vec<_>>()});
            }
            if let Some(tokens) = service.max_output_tokens {
                b["generationConfig"] = json!({"maxOutputTokens":tokens});
            }
            // Gemini 2.5's drawing model does not think, so it is not asked to.
            let thinks = signs_calls(&service.model)
                || service.model.starts_with("gemini-2.5")
                    && !crate::inference::images::draws(&service.model);
            if thinks {
                if b.get("generationConfig").is_none() {
                    b["generationConfig"] = json!({});
                }
                b["generationConfig"]["thinkingConfig"] = json!({"includeThoughts":true});
            }
            b
        }
        Api::Ollama => {
            let mut b = json!({"model":source["model"],"messages":output,"stream":stream,"options":{"num_ctx":context_window}});
            if let Some(tokens) = service.max_output_tokens {
                b["options"]["num_predict"] = json!(tokens);
            }
            b
        }
    };
    if let Some(key) = source.get("_janus_cache_key").and_then(Value::as_str) {
        if cache::takes_key(service, api) {
            body["prompt_cache_key"] = json!(key);
        }
        // OpenRouter has several providers for most models, each with a cache of its own,
        // and keeps the requests of one session at the same.
        if cache::openrouter(service) {
            body["session_id"] = json!(key);
        }
    }
    if let Some(tools) = source["tools"].as_array().filter(|t| !t.is_empty()) {
        let defs = tools.iter().map(|t| t.get("function").unwrap_or(t));
        body["tools"]=match api {
            Api::Chat|Api::Ollama=>json!(tools),
            Api::Responses=>json!(defs.map(|d|{let mut d=d.clone();d["type"]=json!("function");d["strict"]=json!(false);d}).collect::<Vec<_>>()),
            Api::Anthropic=>json!(defs.map(|d|json!({"name":d["name"],"description":d["description"],"input_schema":d["parameters"]})).collect::<Vec<_>>()),
            Api::Gemini=>json!([{"functionDeclarations":defs.map(|d|json!({"name":d["name"],"description":d["description"],"parametersJsonSchema":d["parameters"]})).collect::<Vec<_>>()}]),
        };
        if stream && !service.whole_arguments {
            stream_arguments(service, api, &mut body);
        }
        if service.moonshot() || service.checks_schemas {
            for tool in body["tools"].as_array_mut().into_iter().flatten() {
                for path in ["/function/parameters", "/parameters", "/input_schema"] {
                    if let Some(parameters) = tool.pointer_mut(path) {
                        schema::complete(parameters);
                    }
                }
            }
        }
        // With store:false, reasoning goes back only as its encrypted content; xAI's
        // Grok reasoning models document the same.
        if api == Api::Responses && matches!(service.provider, Provider::OpenAi | Provider::Xai) {
            body["include"] = json!(["reasoning.encrypted_content"]);
        }
    }
    let policy = service.policy();
    // Before the thinking settings, which turn thinking off for a round of Claude with a
    // budget whose own thinking is not sent back.
    if binds {
        binding::unbind(&mut body);
    }
    reasoning::apply::validate(&policy)?;
    reasoning::apply::apply(&policy, api, &mut body);
    let suffix = match api {
        Api::Chat => "chat/completions".into(),
        Api::Responses => "responses".into(),
        Api::Anthropic => "messages".into(),
        Api::Ollama => "chat".into(),
        Api::Gemini => {
            let mut u = reqwest::Url::parse("https://codec.invalid/").unwrap();
            u.path_segments_mut().unwrap().push("models").push(&format!(
                "{}:{}",
                service.model.trim_start_matches("models/"),
                if stream {
                    "streamGenerateContent"
                } else {
                    "generateContent"
                }
            ));
            if stream {
                u.set_query(Some("alt=sse"));
            }
            format!(
                "{}{}",
                u.path().trim_start_matches('/'),
                u.query().map(|q| format!("?{q}")).unwrap_or_default()
            )
        }
    };
    Ok(WireRequest {
        path: path(service, api, &suffix),
        body,
        framing: if !stream {
            Framing::Json
        } else if api == Api::Ollama {
            Framing::Ndjson
        } else {
            Framing::Sse
        },
    })
}

/// Asks for tool arguments as they are written, where a service otherwise sends each once
/// it is complete: a long file would arrive at once, after a silence like a stall.
fn stream_arguments(service: &ModelService, api: Api, body: &mut Value) {
    match api {
        // What serves these models elsewhere takes the field too, or refuses it by name.
        Api::Anthropic if service.names(&["claude"]) => {
            for tool in body["tools"].as_array_mut().into_iter().flatten() {
                tool["eager_input_streaming"] = json!(true);
            }
        }
        Api::Chat
            if service.names(&["glm-5"]) && (service.zhipu() || service.dashscope())
                || service.names(&["glm-4.6", "glm-4.7"]) && service.zhipu() =>
        {
            body["tool_stream"] = json!(true);
        }
        _ => {}
    }
}

/// Whether the service refuses, while the model thinks, a conversation in which an answer
/// comes without the thinking behind it, as two of the vendors do.
fn wants_thinking(service: &ModelService) -> bool {
    service.wants_thinking
        || matches!(service.provider, Provider::DeepSeek | Provider::Moonshot)
            && reasoning::profile(service).is_some_and(|profile| {
                let level = service.reasoning.get(&service.model).copied();
                profile.select(level) != reasoning::ReasoningEffort::Off
            })
}

/// Whether the service takes PDFs as they are; for the others Janus sends their text.
/// Only OpenAI's own address and OpenRouter are counted on for OpenAI's protocols: LM
/// Studio, llama.cpp and the gateways set up with the OpenAI preset refuse file parts;
/// and on Anthropic's, only Claude, not MiniMax or others that speak it.
pub(crate) fn reads_pdf(service: &ModelService, api: Api) -> bool {
    match api {
        Api::Ollama => false,
        Api::Chat | Api::Responses => {
            service.official_openai() || service.provider == Provider::OpenRouter
        }
        Api::Anthropic => service.provider == Provider::Anthropic,
        Api::Gemini => true,
    }
}

pub(crate) fn validate(service: &ModelService, api: Api, has_pdf: bool) -> Result<(), String> {
    reasoning::apply::validate(&service.policy())?;
    if has_pdf && !reads_pdf(service, api) {
        return Err(t!(
            "当前模型服务不支持直接读取 PDF",
            "The current model service cannot read PDFs directly"
        )
        .into());
    }
    Ok(())
}

/// The output limit asked for where none is set, for the APIs whose services may
/// otherwise stop a reply short: OpenAI's own API needs none, as its default is the
/// model's limit, with its thinking counted toward it.
pub(crate) fn default_output(service: &ModelService, api: Api) -> Option<u32> {
    match api {
        Api::Chat if !service.official_openai() => service.default_output,
        Api::Anthropic => reasoning::apply::claude_output(service).or(service
            .default_output
            .map(|tokens| tokens.min(reasoning::ANTHROPIC_MAX_TOKENS))),
        _ => None,
    }
}

/// OpenAI's reasoning models, by name, wherever they are served: they take
/// `max_completion_tokens` and refuse `max_tokens`.
fn openai_reasoning(model: &str) -> bool {
    let name = model
        .rsplit('/')
        .next()
        .unwrap_or(model)
        .to_ascii_lowercase();
    ["o1", "o3", "o4", "gpt-5", "gpt-6"].iter().any(|family| {
        name.strip_prefix(family)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with(['-', '.']))
    })
}

/// Gemini 3 refuses a function call of the turn in progress without the thought
/// signature it was written with, which a call written at another service or model
/// never had. Google documents this stand-in for such calls.
/// What a service requires of a tool call's id.
#[derive(Clone, Copy)]
enum IdRule {
    /// Claude: letters, digits, `_` and `-`.
    Anthropic,
    /// Mistral: nine letters or digits.
    Mistral,
}

/// Whether the model is one of Mistral's, at Mistral or served elsewhere, as vLLM and
/// NVIDIA NIM do, all of which check the order of a chat's messages Mistral's way.
fn mistral_family(service: &ModelService) -> bool {
    let model = service.model.to_ascii_lowercase();
    service.provider == Provider::Mistral
        || [
            "mistral",
            "magistral",
            "devstral",
            "codestral",
            "pixtral",
            "ministral",
        ]
        .iter()
        .any(|family| model.contains(family))
}

fn id_rule(service: &ModelService, api: Api) -> Option<IdRule> {
    match api {
        Api::Anthropic => Some(IdRule::Anthropic),
        Api::Chat if service.provider == Provider::Mistral => Some(IdRule::Mistral),
        _ => None,
    }
}

/// The calls of a chat another service made, such as Kimi's `functions.search:0`, with
/// ids this service takes: a service refuses the whole request over one it does not.
/// An id it takes is kept; another is made from it, the same for the call and for its
/// result.
fn fit_call_ids(messages: &[Value], rule: IdRule) -> Vec<Value> {
    let fit = |id: &mut Value| {
        if let Some(fitted) = id.as_str().and_then(|text| fit_id(text, rule)) {
            *id = json!(fitted);
        }
    };
    let mut messages = messages.to_vec();
    for message in &mut messages {
        if let Some(calls) = message.get_mut("tool_calls").and_then(Value::as_array_mut) {
            for call in calls {
                if call.get("id").is_some() {
                    fit(&mut call["id"]);
                }
            }
        }
        if message.get("tool_call_id").is_some() {
            fit(&mut message["tool_call_id"]);
        }
    }
    messages
}

fn fit_id(id: &str, rule: IdRule) -> Option<String> {
    use sha2::{Digest, Sha256};
    let hash = || {
        Sha256::digest(id.as_bytes())
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    };
    match rule {
        IdRule::Anthropic => {
            let allowed = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
            if !id.is_empty() && id.chars().all(allowed) {
                return None;
            }
            let kept: String = id
                .chars()
                .map(|c| if allowed(c) { c } else { '_' })
                .take(64)
                .collect();
            Some(format!("{kept}_{}", &hash()[..8]))
        }
        IdRule::Mistral => {
            if id.len() == 9 && id.chars().all(|c| c.is_ascii_alphanumeric()) {
                return None;
            }
            Some(hash()[..9].to_owned())
        }
    }
}

/// What Gemini 3 sent with each of its calls over Chat Completions, by the call's id:
/// on the call in a reply read whole, and kept apart while a streamed one came in.
fn call_extras(recorded: &mut Value) -> serde_json::Map<String, Value> {
    let mut extras = recorded
        .as_object_mut()
        .and_then(|fields| fields.remove("call_extras"))
        .and_then(|extras| match extras {
            Value::Object(extras) => Some(extras),
            _ => None,
        })
        .unwrap_or_default();
    for call in recorded["tool_calls"].as_array().into_iter().flatten() {
        if let (Some(id), Some(extra)) = (
            call["id"].as_str(),
            call.get("extra_content").filter(|extra| extra.is_object()),
        ) {
            extras.insert(id.into(), extra.clone());
        }
    }
    extras
}

/// Gives a replayed call back what Gemini 3 sent with it, its signature above all, as
/// Google's address for OpenAI's protocol refuses unsigned calls of the turn in
/// progress. A call Gemini did not make there, as after a change of model, gets
/// Google's stand-in, as on Gemini's own protocol.
fn sign_chat_calls(
    service: &ModelService,
    message: &mut Value,
    extras: &serde_json::Map<String, Value>,
) {
    let Some(calls) = message.get_mut("tool_calls").and_then(Value::as_array_mut) else {
        return;
    };
    for call in calls.iter_mut() {
        if let Some(extra) = call["id"].as_str().and_then(|id| extras.get(id)) {
            call["extra_content"] = extra.clone();
        }
    }
    if service.google_openai()
        && signs_calls(&service.model)
        && !calls.iter().any(|call| call.get("extra_content").is_some())
        && let Some(first) = calls.first_mut()
    {
        first["extra_content"] =
            json!({"google":{"thought_signature":"skip_thought_signature_validator"}});
    }
}

fn sign_foreign_calls(contents: &mut [Value]) {
    const STAND_IN: &str = "skip_thought_signature_validator";
    let start = contents
        .iter()
        .rposition(|content| {
            content["role"] == "user"
                && content["parts"].as_array().is_some_and(|parts| {
                    parts
                        .iter()
                        .any(|part| part.get("functionResponse").is_none())
                })
        })
        .map_or(0, |index| index + 1);
    for content in &mut contents[start..] {
        let Some(parts) = content["parts"].as_array_mut() else {
            continue;
        };
        if parts
            .iter()
            .any(|part| part.get("thoughtSignature").is_some())
        {
            continue;
        }
        if let Some(call) = parts
            .iter_mut()
            .find(|part| part.get("functionCall").is_some())
        {
            call["thoughtSignature"] = json!(STAND_IN);
        }
    }
}

#[cfg(test)]
mod signature_tests {
    use super::*;

    #[test]
    fn call_ids_another_service_made_are_fitted_to_claude_s_and_mistral_s_rules() {
        let chat = |id: &str| {
            vec![
                json!({"role":"assistant","tool_calls":[{"id":id,"type":"function","function":{"name":"search","arguments":"{}"}}]}),
                json!({"role":"tool","tool_call_id":id,"content":"found"}),
            ]
        };
        for (rule, id, kept) in [
            (IdRule::Anthropic, "toolu_01AbC-x", true),
            (IdRule::Anthropic, "functions.search:0", false),
            (IdRule::Mistral, "Ab3dE6gH9", true),
            (IdRule::Mistral, "call_0123456789abcdef", false),
            (IdRule::Mistral, "toolu_01AbC", false),
        ] {
            let fitted = fit_call_ids(&chat(id), rule);
            let call = fitted[0]["tool_calls"][0]["id"].as_str().unwrap();
            // The result names the call by the same id.
            assert_eq!(fitted[1]["tool_call_id"], call);
            assert_eq!(call == id, kept, "{id} became {call}");
            match rule {
                IdRule::Anthropic => assert!(
                    call.chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
                ),
                IdRule::Mistral => {
                    assert!(call.len() == 9 && call.chars().all(|c| c.is_ascii_alphanumeric()))
                }
            }
        }
        // Two ids that differ only in what is left out stay apart.
        let first = fit_id("functions.search:0", IdRule::Anthropic);
        let second = fit_id("functions.search:1", IdRule::Anthropic);
        assert_ne!(first, second);
        // As Claude is sent them.
        let mut messages = vec![json!({"role":"user","content":"Search"})];
        messages.extend(chat("functions.search:0"));
        let service = ModelService {
            provider: Provider::Anthropic,
            model: "claude-fixture".into(),
            ..Default::default()
        };
        let sent = request(
            &service,
            Api::Anthropic,
            json!({"messages":messages}),
            json!([]),
            200_000,
        )
        .unwrap()
        .body;
        let text = sent.to_string();
        assert!(!text.contains("functions.search:0"), "{text}");
        let used = sent["messages"][1]["content"]
            .as_array()
            .unwrap()
            .iter()
            .find(|block| block["type"] == "tool_use")
            .unwrap()["id"]
            .clone();
        assert_eq!(
            sent["messages"][2]["content"][0]["tool_use_id"], used,
            "{text}"
        );
        // A service that speaks Claude's protocol and made such ids itself, as Kimi's
        // does, gets its own call back once, under the id its result uses.
        let history = json!([{"output":[{"janus_provider_output":[
            {"type":"text","text":"Searching."},
            {"type":"tool_use","id":"functions.search:0","name":"search","input":{}}
        ]}]}]);
        let sent = request(
            &service,
            Api::Anthropic,
            json!({"messages":messages}),
            history,
            200_000,
        )
        .unwrap()
        .body;
        let text = sent.to_string();
        let calls: Vec<_> = sent["messages"][1]["content"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|block| block["type"] == "tool_use")
            .collect();
        assert_eq!(calls.len(), 1, "{text}");
        assert_eq!(sent["messages"][1]["content"][0]["text"], "Searching.");
        assert_eq!(
            sent["messages"][2]["content"][0]["tool_use_id"], calls[0]["id"],
            "{text}"
        );
    }

    #[test]
    fn mistral_s_models_get_a_word_from_the_assistant_between_tool_results_and_a_user_message() {
        let messages = json!([
            {"role":"user","content":"Look at the chart"},
            {"role":"assistant","tool_calls":[{"id":"Ab3dE6gH9","type":"function","function":{"name":"view_image","arguments":"{}"}}]},
            {"role":"tool","tool_call_id":"Ab3dE6gH9","content":"Shown below."},
            {"role":"user","content":[{"type":"text","text":"The images you asked to view"}]},
        ]);
        let roles = |provider, model: &str| {
            let service = ModelService {
                provider,
                model: model.into(),
                ..Default::default()
            };
            let sent = request(
                &service,
                Api::Chat,
                json!({"messages":messages}),
                json!([]),
                128_000,
            )
            .unwrap()
            .body;
            sent["messages"]
                .as_array()
                .unwrap()
                .iter()
                .map(|message| message["role"].as_str().unwrap().to_owned())
                .collect::<Vec<_>>()
        };
        let between = ["user", "assistant", "tool", "assistant", "user"];
        assert_eq!(roles(Provider::Mistral, "mistral-medium-latest"), between);
        // Served by another, as vLLM serves Devstral.
        assert_eq!(
            roles(Provider::OpenAi, "mistralai/Devstral-Small-2507"),
            between
        );
        assert_eq!(
            roles(Provider::OpenAi, "gpt-fixture"),
            ["user", "assistant", "tool", "user"]
        );
    }

    #[test]
    fn gemini_3_calls_at_google_s_openai_address_without_a_signature_get_the_stand_in() {
        let service = |base_url: &str, model: &str| ModelService {
            base_url: base_url.into(),
            model: model.into(),
            ..Default::default()
        };
        let google = "https://generativelanguage.googleapis.com/v1beta/openai";
        let calls = || json!({"tool_calls":[{"id":"a"},{"id":"b"}]});
        let mut message = calls();
        sign_chat_calls(
            &service(google, "gemini-3-pro-preview"),
            &mut message,
            &Default::default(),
        );
        assert_eq!(
            message["tool_calls"][0]["extra_content"]["google"]["thought_signature"],
            "skip_thought_signature_validator"
        );
        assert!(message["tool_calls"][1].get("extra_content").is_none());
        assert!(signs_calls("gemini-3.1-flash") && signs_calls("models/Gemini-4-carbon"));
        assert!(!signs_calls("gemini-2.5-pro") && !signs_calls("gemini-exp-1206"));
        for (base_url, model) in [
            (google, "gemini-2.5-flash"),
            (
                "https://openrouter.ai/api/v1",
                "google/gemini-3-pro-preview",
            ),
        ] {
            let mut message = calls();
            sign_chat_calls(&service(base_url, model), &mut message, &Default::default());
            assert_eq!(message, calls(), "{base_url} {model}");
        }
    }

    #[test]
    fn calls_of_the_turn_in_progress_without_a_signature_get_the_stand_in() {
        let call = |name: &str| json!({"functionCall":{"name":name,"args":{}}});
        let mut contents = vec![
            json!({"role":"user","parts":[{"text":"Earlier"}]}),
            json!({"role":"model","parts":[call("old")]}),
            json!({"role":"user","parts":[{"functionResponse":{"name":"old","response":{}}}]}),
            json!({"role":"user","parts":[{"text":"Now"}]}),
            json!({"role":"model","parts":[call("a"), call("b")]}),
            json!({"role":"user","parts":[{"functionResponse":{"name":"a","response":{}}}]}),
            json!({"role":"model","parts":[{"functionCall":{"name":"c","args":{}},"thoughtSignature":"real"}]}),
        ];
        sign_foreign_calls(&mut contents);
        assert!(
            contents[1]["parts"][0].get("thoughtSignature").is_none(),
            "earlier turns stay"
        );
        assert_eq!(
            contents[4]["parts"][0]["thoughtSignature"],
            "skip_thought_signature_validator"
        );
        assert!(
            contents[4]["parts"][1].get("thoughtSignature").is_none(),
            "only the first call"
        );
        assert_eq!(contents[6]["parts"][0]["thoughtSignature"], "real");
    }
}
