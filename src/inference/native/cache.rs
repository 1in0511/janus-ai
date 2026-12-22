//! Marks for the services that cache a request only as far as marks in it say, and read a
//! later one from the cache as far as it begins with the same blocks.
use super::{
    claude,
    model::{Api, ModelService},
    provider,
};
use serde_json::{Map, Value, json};

const KEY: &str = "cache_control";
/// What OpenAI calls such a mark.
const OPENAI: &str = "prompt_cache_breakpoint";
/// How many marks a request may carry. With one more the service refuses it.
pub(super) const MARKS: usize = 4;

pub(super) fn ephemeral() -> Value {
    json!({"type":"ephemeral"})
}

/// Whether the service is OpenRouter, chosen as such or by its address.
pub(crate) fn openrouter(service: &ModelService) -> bool {
    provider::catalog_id(service) == Some("openrouter")
}

/// Whether the service takes a key with the requests of a chat, by which it sends them where
/// its cache holds the earlier ones. OpenAI documents one, and Moonshot, Mistral and Cerebras
/// name it in the clients they publish; another that speaks OpenAI's format may refuse it.
pub(super) fn takes_key(service: &ModelService, api: Api) -> bool {
    match api {
        Api::Responses => true,
        Api::Chat => {
            let known = provider::catalog_id(service);
            matches!(known, Some("openai" | "moonshotai" | "mistral"))
                || at(
                    service,
                    &["api.cerebras.ai", "api.kimi.com", "api.moonshot.cn"],
                )
        }
        _ => false,
    }
}

/// Whether the service takes marks on the parts of a chat's messages for its model.
/// OpenRouter documents them for the models that are cached no other way: Anthropic's, and
/// those Alibaba serves itself, though not under a name with the date of a snapshot.
pub(super) fn takes_marks(service: &ModelService) -> bool {
    let model = service.model.to_ascii_lowercase();
    if !openrouter(service) {
        return alibaba(service, &model);
    }
    let dated = |part: &str| part.len() > 1 && part.bytes().all(|b| b.is_ascii_digit());
    let own = model.strip_prefix("qwen/");
    claude::named(&model)
        || own.is_some_and(|name| served_by_alibaba(name) && !name.split(['-', ':']).any(dated))
}

/// Whether the service takes marks for the parts of a request that later ones repeat. OpenAI
/// documents them from version 5.6 of its models on: it marks the end of a request itself,
/// and without others keeps that alone.
pub(super) fn takes_points(service: &ModelService) -> bool {
    let model = service.model.to_ascii_lowercase();
    let version = model.strip_prefix("gpt-").and_then(|name| {
        let version = name.split('-').next()?;
        let (major, minor) = version.split_once('.').unwrap_or((version, "0"));
        Some((major.parse::<u32>().ok()?, minor.parse::<u32>().ok()?))
    });
    service.official_openai() && version.is_some_and(|version| version >= (5, 6))
}

/// Whether the service is Alibaba itself, with a model it caches up to marks. Some of
/// these it caches no other way, and most of the rest it reads for less with a mark.
fn alibaba(service: &ModelService, model: &str) -> bool {
    let hosts = ["dashscope.aliyuncs.com", "dashscope-intl.aliyuncs.com"];
    at(service, &hosts) && served_by_alibaba(model)
}

/// Whether Alibaba serves the model of this name itself and takes marks for it. For those
/// whose weights it publishes and for the first of its largest ones it does not.
fn served_by_alibaba(name: &str) -> bool {
    let mut parts = name.split(['-', ':']);
    let family = parts.next().unwrap_or_default();
    family.starts_with("qwen")
        && match parts.find(|part| !matches!(*part, "coder" | "vl")) {
            Some("plus" | "flash") => true,
            Some("max") => family != "qwen",
            _ => false,
        }
}

/// Whether the service is at one of `hosts`.
fn at(service: &ModelService, hosts: &[&str]) -> bool {
    reqwest::Url::parse(&service.base_url)
        .is_ok_and(|url| url.host_str().is_some_and(|host| hosts.contains(&host)))
}

/// What the service charges for a token read from its cache and for one written to it,
/// relative to a plain one, where no list says: `None` for a price that is not known.
pub(crate) fn rates(
    service: &crate::domain::settings::ModelService,
    model: &str,
) -> (Option<f64>, f64) {
    let mut service = ModelService::from(service);
    service.model = model.into();
    let marked = service.api() == Api::Anthropic && claude::named(model);
    if marked || takes_points(&service) {
        (None, 1.25)
    } else if alibaba(&service, &model.to_ascii_lowercase()) {
        (Some(0.1), 1.25)
    } else {
        (None, 1.)
    }
}

/// `content` as a list of parts, which a mark goes on. Every message gets this form, with a
/// mark or without: a later request, whose marks are elsewhere, begins with the same parts.
pub(super) fn split(content: &mut Value) {
    if let Some(text) = content.as_str().filter(|text| !text.trim().is_empty()) {
        *content = json!([{"type":"text","text":text}]);
    }
}

/// Marks the last of `blocks` that can carry a mark, if any. Thinking cannot, and a blank
/// text is refused with one.
pub(super) fn mark(blocks: &mut [Value]) -> bool {
    let kinds = ["text", "image", "document", "tool_result", "tool_use"];
    let block = last(blocks, &kinds);
    block.map(|block| block[KEY] = ephemeral()).is_some()
}

/// Marks the end of what a message of OpenAI's Responses format gives the model to read.
pub(super) fn mark_input(parts: &mut [Value]) {
    if let Some(part) = last(parts, &["input_text", "input_image", "input_file"]) {
        part[OPENAI] = json!({"mode":"explicit"});
    }
}

/// The last of `blocks` that is of one of `kinds` and no blank text.
fn last<'a>(blocks: &'a mut [Value], kinds: &[&str]) -> Option<&'a mut Value> {
    blocks.iter_mut().rev().find(|block| {
        block["type"].as_str().is_some_and(|k| kinds.contains(&k))
            && block["text"].as_str().is_none_or(|t| !t.trim().is_empty())
    })
}

/// Marks the end of the conversation, up to where the next request of a tool loop repeats
/// this one. Of the marks set before, the latest are kept, `most` in all.
pub(super) fn mark_end(messages: &mut [Value], most: usize) {
    let mut contents = messages.iter_mut().rev().filter_map(content);
    contents.any(|blocks| mark(blocks));
    let mut marked = marked(messages.iter_mut().filter_map(content).flatten());
    let extra = marked.len().saturating_sub(most);
    for block in &mut marked[..extra] {
        block.remove(KEY);
    }
}

/// Marks the end of the system prompt and the end of the conversation, where one list of
/// messages holds both.
pub(super) fn mark_chat(messages: &mut [Value]) {
    let system = messages
        .iter()
        .take_while(|m| m["role"] == "system")
        .count();
    let (system, conversation) = messages.split_at_mut(system);
    let prompt = system.last_mut().and_then(content);
    let marked = prompt.is_some_and(|parts| mark(parts));
    mark_end(conversation, MARKS - usize::from(marked));
}

/// Gives the marks in `body` what the service's own parameters set for the whole request,
/// as how long the cache lives; null takes them out. The service marks the end of such a
/// request itself, so none is left there.
pub(crate) fn follow(body: &mut Value, own: &Value) {
    let mut marks = Vec::new();
    for (part, value) in body.as_object_mut().into_iter().flatten() {
        let Some(items) = value.as_array_mut() else {
            continue;
        };
        match part.as_str() {
            "system" => marks.extend(marked(items.iter_mut())),
            "messages" => {
                let mut found = marked(items.iter_mut().filter_map(content).flatten());
                if let Some(end) = found.pop() {
                    end.remove(KEY);
                }
                marks.extend(found);
            }
            _ => {}
        }
    }
    for block in marks {
        if own.is_null() {
            block.remove(KEY);
        } else {
            block.insert(KEY.into(), own.clone());
        }
    }
}

/// Whether `body` carries a mark.
pub(crate) fn has_marks(body: &mut Value) -> bool {
    !all_marked(body).is_empty()
}

/// Takes every mark out of `body`, for a service that refused one.
pub(crate) fn unmark(body: &mut Value) {
    for block in all_marked(body) {
        block.remove(KEY);
        block.remove(OPENAI);
    }
}

fn all_marked(body: &mut Value) -> Vec<&mut Map<String, Value>> {
    let mut found = Vec::new();
    for (part, value) in body.as_object_mut().into_iter().flatten() {
        let Some(items) = value.as_array_mut() else {
            continue;
        };
        match part.as_str() {
            "system" => found.extend(marked(items.iter_mut())),
            "messages" | "input" => {
                found.extend(marked(items.iter_mut().filter_map(content).flatten()));
            }
            _ => {}
        }
    }
    found
}

/// The blocks or parts of `message`, where its content is a list.
fn content(message: &mut Value) -> Option<&mut Vec<Value>> {
    message.get_mut("content")?.as_array_mut()
}

/// Those of `blocks` that carry a mark.
fn marked<'a>(blocks: impl Iterator<Item = &'a mut Value>) -> Vec<&'a mut Map<String, Value>> {
    blocks
        .filter_map(Value::as_object_mut)
        .filter(|block| block.contains_key(KEY) || block.contains_key(OPENAI))
        .collect()
}
