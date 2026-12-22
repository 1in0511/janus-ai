//! Per-request model codec state and bounded protocol history.
use super::{Result, native, transport};
use crate::domain::Settings;
use crate::inference::wire_types::{Complete, Event, Framing, WireRequest};
use native::model::{Api, ApiProtocol, ModelService};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

mod models;
pub(super) use models::discover;

pub(super) struct Codec {
    state: Value,
    pub framing: Framing,
    pub opaque: Option<Value>,
    /// What the reply to the last request is bound to, for a service that checks it.
    pub binding: Option<Value>,
    connection: ModelService,
    api: Api,
    retried: bool,
    /// What the service refused to do for this model and account, and is no longer
    /// asked for.
    refused: Refused,
    /// Whether no thinking is sent back in this request, as the service refused some.
    unbound: bool,
    /// The optional fields the last request carried, which only a refusal naming one
    /// of them takes out.
    sent: Sent,
    pub complete_done: Option<bool>,
    opaque_bytes: usize,
    session_key: String,
}

impl Codec {
    pub(super) fn new(settings: &Settings) -> Result<Self> {
        use sha2::{Digest, Sha256};
        let mut connection = ModelService::from(&settings.connection);
        let metadata = serde_json::to_string(&connection).map_err(|e| e.to_string())?;
        let session_key = format!(
            "{}:{:x}",
            metadata,
            Sha256::digest(settings.key_now().as_bytes())
        );
        let api = sessions()
            .lock()
            .ok()
            .and_then(|cache| cache.get(&session_key).copied())
            .unwrap_or_else(|| connection.api());
        let refused = refusals()
            .lock()
            .ok()
            .and_then(|refusals| refusals.get(&session_key).copied())
            .unwrap_or_default();
        if refused.output {
            connection.default_output = None;
        }
        Ok(Self {
            api,
            retried: false,
            refused,
            unbound: refused.bound > 1,
            sent: Sent::default(),
            state: Value::Null,
            framing: Framing::Sse,
            opaque: None,
            binding: None,
            complete_done: None,
            opaque_bytes: 0,
            session_key,
            connection,
        })
    }

    pub(super) fn reads_pdf(&self) -> bool {
        native::wire::reads_pdf(&self.connection, self.api)
    }
    /// Whether what the service says a reply cost is known to be in US dollars.
    pub(super) fn bills_in_dollars(&self) -> bool {
        native::cache::openrouter(&self.connection)
    }
    pub(super) fn validate_attachments(&self, has_pdf: bool) -> Result<()> {
        native::wire::validate(&self.connection, self.api, has_pdf)
    }
    #[cfg(test)]
    pub(super) fn describe(&self) -> Value {
        json!({"api":self.api, "auth":native::wire::auth(&self.connection,self.api)})
    }
    #[cfg(test)]
    pub(super) fn use_test_api(&mut self, api: super::Api) {
        if api != super::Api::Native {
            self.api = serde_json::from_value(json!(api)).unwrap();
        }
    }
    pub(super) fn request(&mut self, settings: &Settings, body: &Value) -> Result<WireRequest> {
        let mut body = body.clone();
        if self.refused.stream && body.is_object() {
            body["stream"] = json!(false);
            if let Some(body) = body.as_object_mut() {
                body.remove("stream_options");
            }
        }
        let history = body
            .as_object_mut()
            .and_then(|m| m.remove("_janus_history"))
            .unwrap_or_else(|| json!([]));
        let mut request = native::wire::request(
            &self.connection,
            self.api,
            body,
            history,
            settings.context_window(),
        )?;
        // Looked up without indexing, which would add the field as null where it is not.
        if self.refused.summary
            && let Some(reasoning) = request
                .body
                .get_mut("reasoning")
                .and_then(Value::as_object_mut)
        {
            reasoning.remove("summary");
        }
        if self.refused.usage
            && let Some(body) = request.body.as_object_mut()
        {
            body.remove("stream_options");
        }
        if self.unbound {
            native::binding::unbind_all(&mut request.body);
        }
        if self.refused.display
            && let Some(thinking) = request
                .body
                .get_mut("thinking")
                .and_then(Value::as_object_mut)
        {
            thinking.remove("display");
        }
        let own = settings.request_parameters().ok().flatten();
        let own = own.unwrap_or_default();
        if let Some(cache) = own.get("cache_control") {
            native::cache::follow(&mut request.body, cache);
        }
        if self.refused.marks {
            native::cache::unmark(&mut request.body);
        }
        if self.refused.key
            && let Some(body) = request.body.as_object_mut()
        {
            CACHE_KEYS.iter().for_each(|field| {
                body.remove(*field);
            });
        }
        // What these models say between their calls comes as thinking, and among a summary
        // of it nothing tells the two apart. A reader is shown the notes instead, unless
        // the service's own parameters say how it thinks.
        let updates = !self.refused.updates
            && native::claude::writes_updates(&self.connection.model)
            && request.body.get("tools").is_some()
            && request.body.pointer("/thinking/display").is_some()
            && !own.contains_key("thinking");
        if updates {
            request.body["thinking"]["display"] = json!("updates");
        }
        self.binding = (self.api == Api::Anthropic && native::binding::binds(&self.connection))
            .then(|| native::binding::record(&request.body));
        let messages = request
            .body
            .get_mut("messages")
            .and_then(Value::as_array_mut);
        let mut thinking = false;
        for message in messages
            .into_iter()
            .flatten()
            .filter_map(Value::as_object_mut)
        {
            if self.refused.thinking {
                message.remove("reasoning_content");
            }
            thinking |= message.contains_key("reasoning_content");
        }
        self.sent = Sent {
            usage: request.body.get("stream_options").is_some(),
            thinking,
            display: request.body.pointer("/thinking/display").is_some(),
            updates,
            marks: native::cache::has_marks(&mut request.body),
            key: CACHE_KEYS
                .iter()
                .any(|field| request.body.get(field).is_some()),
        };
        self.state = json!({"api":self.api,"retried":self.retried});
        self.framing = request.framing;
        Ok(request)
    }

    pub(super) fn complete(&mut self, value: Value) -> Result<Value> {
        let result: Complete = decode(native::decode::complete(self.api, value)?)?;
        self.opaque = result.opaque;
        self.complete_done = result.done;
        Ok(result.response)
    }

    pub(super) fn event(&mut self, value: Value) -> Result<Event> {
        // Every protocol's events are objects: anything else, as `data: 0`, is damaged.
        if !value.is_object() {
            return Err(t!(
                "无法解析模型流事件",
                "Could not parse the model stream event"
            )
            .into());
        }
        let result: Event = decode(native::decode::event(self.api, value, &mut self.state)?)?;
        if result.events.len() > 64 || result.opaque_patches.len() > 256 {
            return Err(t!(
                "模型协议单帧事件过多",
                "The model protocol sent too many events in one frame"
            )
            .into());
        }
        if result.opaque.is_some() {
            self.opaque.clone_from(&result.opaque);
        }
        for patch in &result.opaque_patches {
            self.opaque_bytes = self
                .opaque_bytes
                .saturating_add(patch.path.len() + patch.value.to_string().len());
            if self.opaque_bytes > 16_777_216 {
                return Err(
                    t!("协议历史超过 16 MiB", "The protocol history is over 16 MiB").into(),
                );
            }
            apply_patch(self.opaque.get_or_insert_with(|| json!({})), patch)?;
        }
        Ok(result)
    }
    pub(super) fn retry(
        &mut self,
        settings: &Settings,
        body: &Value,
        status: u16,
        error: &str,
    ) -> Result<Option<WireRequest>> {
        let detail = error.to_ascii_lowercase();
        let bound = !self.unbound && detail.contains("bound to a different conversation");
        // An address may refuse the beta, or lose it on the way and refuse what it allows.
        // A summary, which needs none, is asked for next.
        let updates =
            self.sent.updates && ["display", "beta"].iter().any(|word| detail.contains(word));
        // OpenAI streams o3 and the GPT-5 models, and summarizes their thinking, only for
        // verified organizations, and refuses the request otherwise; the same request
        // without what was refused is answered.
        let refused = Refused {
            stream: self.refused.stream
                || body["stream"] != false && detail.contains("verified to stream"),
            summary: self.refused.summary
                || detail.contains("reasoning summar")
                || detail.contains("reasoning.summary"),
            // Strict gateways refuse fields they do not know: the usage report asked of
            // a stream, and the thinking a model wrote, handed back with its reply.
            usage: self.refused.usage
                || self.sent.usage && refuses_field(&detail, "stream_options"),
            thinking: self.refused.thinking
                || self.sent.thinking && refuses_field(&detail, "reasoning_content"),
            bound: self.refused.bound + u8::from(bound),
            // A gateway that does not know the summary of Claude's thinking asked for.
            display: self.refused.display
                || self.sent.display && !updates && refuses_field(&detail, "display"),
            updates: self.refused.updates || updates,
            // What only saves the reading of a request again is no reason to go without
            // an answer.
            marks: self.refused.marks
                || self.sent.marks
                    && ["cache_control", "prompt_cache_breakpoint"]
                        .iter()
                        .any(|field| refuses_field(&detail, field)),
            key: self.refused.key
                || self.sent.key && CACHE_KEYS.iter().any(|field| refuses_field(&detail, field)),
            // A limit the service will not take, one that with the request exceeds the
            // model's window, a rate limit counting it or a balance that cannot cover
            // it, is left to the service's own default.
            output: self.refused.output
                || native::wire::default_output(&self.connection, self.api).is_some()
                    && [
                        "max_tokens",
                        "max_completion_tokens",
                        "max_output_tokens",
                        "in the completion",
                        "for the completion",
                        "tokens per minute",
                    ]
                    .iter()
                    .any(|field| detail.contains(field)),
        };
        if matches!(status, 400 | 402 | 413 | 422) && refused != self.refused {
            self.refused = refused;
            self.unbound |= bound;
            if refused.output {
                self.connection.default_output = None;
            }
            return self.request(settings, body).map(Some);
        }
        let pinned = self.connection.protocol != ApiProtocol::Auto;
        let unsupported = matches!(status, 404 | 405 | 501)
            || [
                "endpoint not supported",
                "unsupported endpoint",
                "unknown endpoint",
                "endpoint not found",
            ]
            .iter()
            .any(|s| detail.contains(s));
        if pinned || self.retried || !unsupported {
            return Ok(None);
        }
        self.api = match self.api {
            Api::Chat => Api::Responses,
            Api::Responses => Api::Chat,
            _ => return Ok(None),
        };
        self.retried = true;
        self.request(settings, body).map(Some)
    }
    /// Whether the model may think for long before anything arrives.
    pub(super) fn thinks_quietly(&self) -> bool {
        native::reasoning::apply::thinks_quietly(&self.connection.policy(), self.api)
    }
    /// Keeps, for the next requests, the protocol and what was left out of a request
    /// the service answered: a refusal is kept only once going without it worked.
    pub(super) fn remember(&self) {
        if let Ok(mut cache) = sessions().lock() {
            if cache.len() >= 256 {
                cache.clear();
            }
            cache.insert(self.session_key.clone(), self.api);
        }
        let mut refused = self.refused;
        let taken = self
            .binding
            .as_ref()
            .is_some_and(native::binding::sent_thinking);
        if taken {
            refused.bound = 0;
        }
        if let Ok(mut refusals) = refusals().lock() {
            if refused != Refused::default() {
                if refusals.len() >= 256 {
                    refusals.clear();
                }
                refusals.insert(self.session_key.clone(), refused);
            } else if taken && let Some(refused) = refusals.get_mut(&self.session_key) {
                refused.bound = 0;
            }
        }
    }
    pub(super) fn auth(&self) -> super::wire_types::Auth {
        let mut auth = native::wire::auth(&self.connection, self.api);
        if self.sent.updates {
            auth.headers.insert(
                transport::BETA.into(),
                native::claude::UPDATES_BETA.to_owned(),
            );
        }
        auth
    }
    /// What the reply says in its thinking beside its calls.
    pub(super) fn note(&self) -> Option<String> {
        let blocks = native::wire::blocks(self.opaque.as_ref()?);
        native::notes::note(self.api, &self.connection.model, self.sent.updates, &blocks)
    }
}
fn apply_patch(root: &mut Value, patch: &crate::inference::wire_types::OpaquePatch) -> Result<()> {
    if patch.path.len() > 1024 || !patch.path.starts_with('/') {
        return Err(t!("无效协议历史路径", "The protocol history path is not valid").into());
    }
    let segments = patch.path[1..]
        .split('/')
        .map(|s| s.replace("~1", "/").replace("~0", "~"))
        .collect::<Vec<_>>();
    if segments.len() > 8 || segments.iter().any(|s| s.is_empty() || s.len() > 256) {
        return Err(t!(
            "协议历史路径超过限制",
            "The protocol history path is over the limit"
        )
        .into());
    }
    let mut node = root;
    for key in &segments[..segments.len() - 1] {
        if !node.is_object() {
            return Err(t!(
                "协议历史结构无效",
                "The protocol history structure is not valid"
            )
            .into());
        }
        node = node
            .as_object_mut()
            .unwrap()
            .entry(key)
            .or_insert_with(|| json!({}));
    }
    let key = segments.last().unwrap();
    let object = node.as_object_mut().ok_or(t!(
        "协议历史结构无效",
        "The protocol history structure is not valid"
    ))?;
    if patch.append {
        let suffix = patch.value.as_str().ok_or(t!(
            "协议历史增量必须是文本",
            "The protocol history delta must be text"
        ))?;
        let Value::String(text) = object.entry(key).or_insert_with(|| json!("")) else {
            return Err(t!(
                "协议历史增量类型无效",
                "The protocol history delta type is not valid"
            )
            .into());
        };
        if text.len() + suffix.len() > 4_194_304 {
            return Err(t!("协议历史超过限制", "The protocol history is over the limit").into());
        }
        text.push_str(suffix);
    } else {
        object.insert(key.clone(), patch.value.clone());
    }
    Ok(())
}

/// Only paths on the user-configured origin can receive authentication. The
/// transport client independently refuses redirects, including same-host ones.
pub(super) fn endpoint(settings: &Settings, path: &str) -> Result<reqwest::Url> {
    if path.len() > 4096
        || path.starts_with('/')
        || path.contains('\\')
        || path.contains('#')
        || reqwest::Url::parse(path).is_ok()
    {
        return Err(t!(
            "模型协议请求必须使用同源相对路径",
            "Model protocol requests must use a same-origin relative path"
        )
        .into());
    }
    let base = transport::endpoint(&settings.base_url, "")?;
    let url = base.join(path).map_err(|_| {
        t!(
            "模型协议请求路径无效",
            "The model protocol request path is not valid"
        )
    })?;
    if url.origin() != base.origin() || !url.username().is_empty() || url.password().is_some() {
        return Err(t!(
            "模型协议不能改变认证请求的来源",
            "The model protocol cannot change the origin of authenticated requests"
        )
        .into());
    }
    Ok(url)
}

pub(crate) fn provider_profile(
    settings: &Settings,
    catalog: Option<&Value>,
) -> Option<crate::domain::settings::ReasoningProfile> {
    let service = Codec::new(settings).ok()?.connection.policy();
    let profile = match catalog {
        Some(model) => native::reasoning::catalog(&service, model),
        None => native::reasoning::profile(&service),
    }?;
    Some(native::reasoning::present(profile, &service))
}

/// What a service refused for a model and account.
#[derive(Clone, Copy, Default, PartialEq)]
struct Refused {
    stream: bool,
    summary: bool,
    /// The output limit Janus asks for where none is set.
    output: bool,
    /// The usage report asked for with a stream.
    usage: bool,
    /// The thinking handed back with earlier replies.
    thinking: bool,
    /// How many requests in a row were refused for the thinking sent back in them, as
    /// written in another conversation. One refusal is a change no record showed, and the
    /// next request sends only what was written since. After a second the service, or a
    /// gateway before it, changes every conversation, and gets no thinking back.
    bound: u8,
    /// The summary of Claude's thinking asked for.
    display: bool,
    /// The notes between tool calls asked for in place of that summary.
    updates: bool,
    /// The marks that say how far the request is to be cached.
    marks: bool,
    /// The key that leads the requests of a chat to its cache.
    key: bool,
}

/// The optional fields a request carried.
#[derive(Clone, Copy, Default)]
struct Sent {
    usage: bool,
    thinking: bool,
    display: bool,
    updates: bool,
    marks: bool,
    key: bool,
}

/// The fields that name the chat a request belongs to.
const CACHE_KEYS: [&str; 2] = ["prompt_cache_key", "session_id"];

/// Whether an error refuses `field` as one the service does not know, in the part of
/// it that names the field: "extra inputs are not permitted", "unrecognized request
/// argument", "property ... is unsupported". A part that asks for the field, as
/// DeepSeek does for thinking it was not handed back, is not a refusal, nor is a
/// mention elsewhere, such as in the echoed request of an unrelated complaint.
fn refuses_field(detail: &str, field: &str) -> bool {
    const REFUSING: [&str; 12] = [
        "extra",
        "not permitted",
        "unknown",
        "unrecognized",
        "unsupported",
        "not supported",
        "not allowed",
        "unexpected",
        "不支持",
        "未知",
        "不允许",
        "多余",
    ];
    const ASKING: [&str; 6] = ["missing", "required", "must be", "缺少", "必须", "必填"];
    detail
        .split([';', '\n'])
        .flat_map(|part| part.split("},"))
        .filter(|part| part.contains(field))
        .any(|part| {
            REFUSING.iter().any(|word| part.contains(word))
                && !ASKING.iter().any(|word| part.contains(word))
        })
}

/// What services refused, by session key: a service, model and account.
fn refusals() -> &'static std::sync::Mutex<std::collections::HashMap<String, Refused>> {
    static REFUSALS: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashMap<String, Refused>>,
    > = std::sync::OnceLock::new();
    REFUSALS.get_or_init(Default::default)
}

fn sessions() -> &'static std::sync::Mutex<std::collections::HashMap<String, Api>> {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<String, Api>>> =
        std::sync::OnceLock::new();
    CACHE.get_or_init(Default::default)
}

pub(super) fn catalog_policy(settings: &Settings) -> (bool, Option<String>) {
    Codec::new(settings)
        .map(|codec| {
            (
                codec.api != Api::Ollama,
                native::provider::catalog_id(&codec.connection).map(str::to_owned),
            )
        })
        .unwrap_or((true, None))
}

fn decode<T: DeserializeOwned>(value: Value) -> Result<T> {
    serde_json::from_value(value).map_err(|e| {
        tf!(
            "模型协议返回格式无效：{e}",
            "The model protocol returned an invalid format: {e}"
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_delta_is_added_to_the_text_so_far_without_copying_it() {
        // A model writes a file of a megabyte in tens of thousands of deltas.
        let mut history = json!({});
        let delta = crate::inference::wire_types::OpaquePatch {
            path: "/1/_input_json".into(),
            value: json!("twenty bytes of text"),
            append: true,
        };
        let mut sizes = std::collections::BTreeSet::new();
        for _ in 0..10_000 {
            apply_patch(&mut history, &delta).unwrap();
            let Value::String(text) = &history["1"]["_input_json"] else {
                panic!("{history}");
            };
            sizes.insert(text.capacity());
        }
        let text = history["1"]["_input_json"].as_str().unwrap();
        assert_eq!(text, "twenty bytes of text".repeat(10_000));
        // Its room grows by doubling; a copy has only the room its text takes.
        assert!(sizes.len() < 40, "copied {} times", sizes.len());
        // What is not text takes no delta.
        history["1"]["_input_json"] = json!({"path":"a.txt"});
        assert!(apply_patch(&mut history, &delta).is_err());
    }
}
