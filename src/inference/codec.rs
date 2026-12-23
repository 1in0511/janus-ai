//! Per-request model codec state and bounded protocol history.
use super::{Result, native, transport};
use crate::domain::Settings;
use crate::inference::wire_types::{Complete, Event, Framing, WireRequest};
use native::model::{Api, ApiProtocol, ModelService};
use native::reasoning::ReasoningEffort;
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
            .and_then(|refusals| refusals.get(&session_key).cloned())
            .unwrap_or_default();
        refused.heed(&mut connection);
        Ok(Self {
            api,
            retried: false,
            unbound: refused.bound > 1,
            refused,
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
        self.binding = native::binding::binds(&self.connection, self.api)
            .then(|| native::binding::record(&request.body));
        let messages = request
            .body
            .get_mut("messages")
            .and_then(Value::as_array_mut);
        let (mut thinking, mut bare) = (false, false);
        for message in messages
            .into_iter()
            .flatten()
            .filter_map(Value::as_object_mut)
        {
            if self.refused.thinking {
                message.remove("reasoning_content");
                message.remove("reasoning");
            }
            let thought = message.contains_key("reasoning_content");
            thinking |= thought || message.contains_key("reasoning");
            bare |= self.api == Api::Chat
                && !thought
                && message.get("role").is_some_and(|role| role == "assistant");
        }
        let items = request.body.get_mut("input").and_then(Value::as_array_mut);
        let mut phase = false;
        for item in items.into_iter().flatten().filter_map(Value::as_object_mut) {
            if self.refused.phase {
                item.remove("phase");
            }
            phase |= item.contains_key("phase");
        }
        self.sent = Sent {
            phase,
            usage: request.body.get("stream_options").is_some(),
            thinking,
            bare,
            display: request.body.pointer("/thinking/display").is_some(),
            level: level(&request.body),
            eager: ["/tools/0/eager_input_streaming", "/tool_stream"]
                .iter()
                .any(|path| request.body.pointer(path).is_some()),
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
    /// The request for the rest of a reply the service wrote only a part of, handing out
    /// where to go on from, as Google's does with its longest: the same one again with that.
    /// What was read so far stays, so that the rest is read as following it.
    pub(super) fn rest(
        &mut self,
        settings: &Settings,
        body: &Value,
    ) -> Result<Option<WireRequest>> {
        let Some(token) = self
            .state
            .get_mut("continuation")
            .map(Value::take)
            .filter(Value::is_string)
        else {
            return Ok(None);
        };
        let state = std::mem::take(&mut self.state);
        let request = self.request(settings, body);
        self.state = state;
        let mut request = request?;
        request.body["continuationToken"] = token;
        Ok(Some(request))
    }
    pub(super) fn retry(
        &mut self,
        settings: &Settings,
        body: &Value,
        status: u16,
        error: &str,
    ) -> Result<Option<WireRequest>> {
        let pinned = self.connection.protocol != ApiProtocol::Auto;
        // A model that takes tools while it thinks only through the other of OpenAI's
        // formats. Before anything else is made of the refusal, as it may also name a
        // field, such as the thinking level.
        if self.api == Api::Chat
            && !pinned
            && !self.retried
            && super::errors::names_responses(status, error)
        {
            self.api = Api::Responses;
            self.retried = true;
            return self.request(settings, body).map(Some);
        }
        let detail = error.to_ascii_lowercase();
        // A limit the service will not take, one that with the request exceeds the model's
        // window, a rate limit counting it or a balance that cannot cover it. Anthropic's
        // format has to say one, and is not asked for less than a reply needs.
        let least = if self.api == Api::Anthropic {
            native::reasoning::ANTHROPIC_REPLY_TOKENS
        } else {
            0
        };
        let long = native::wire::default_output(&self.connection, self.api)
            .is_some_and(|asked| asked > least)
            && [
                "max_tokens",
                "max_completion_tokens",
                "max_output_tokens",
                "in the completion",
                "for the completion",
                "tokens per minute",
            ]
            .iter()
            .any(|field| detail.contains(field));
        // What is asked of Anthropic's newer models comes down to the limit all of them
        // take, and any other to what a reply needs, or is left to the service's own default.
        let longest = self.api == Api::Anthropic && self.connection.most_output.is_some();
        let bound = !self.unbound && detail.contains("bound to a different conversation");
        // An address may refuse the beta, or lose it on the way and refuse what it allows.
        // A summary, which needs none, is asked for next.
        let updates =
            self.sent.updates && ["display", "beta"].iter().any(|word| detail.contains(word));
        let level = self.other_level(status, &detail);
        let mut levels = self.refused.levels.clone();
        levels.extend(level.and(self.sent.level));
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
                || self.sent.thinking
                    && (refuses_field(&detail, "reasoning_content")
                        || refuses(&detail, names_reasoning)),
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
            // A service that will not have an answer back without the thinking behind it.
            bare: self.refused.bare || self.sent.bare && asks_for(&detail, "reasoning_content"),
            level: level.or(self.refused.level),
            levels,
            eager: self.refused.eager
                || self.sent.eager
                    && ["eager_input_streaming", "tool_stream"]
                        .iter()
                        .any(|field| refuses_field(&detail, field)),
            phase: self.refused.phase || self.sent.phase && refuses_field(&detail, "phase"),
            // Moonshot's service behind a gateway: "is not a valid moonshot flavored json
            // schema, details: <At path 'properties.mode': type is not defined>".
            schemas: self.refused.schemas
                || ["flavored json schema", "type is not defined"]
                    .iter()
                    .any(|words| detail.contains(words)),
            output: self.refused.output || long && !longest,
            longest: self.refused.longest || long && longest,
        };
        if matches!(status, 400 | 402 | 413 | 422) && refused != self.refused {
            self.refused = refused;
            self.refused.heed(&mut self.connection);
            self.unbound |= bound;
            return self.request(settings, body).map(Some);
        }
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
    /// What to ask for in place of the thinking level a refusal is about: the nearest of
    /// the levels it names, or else of the others the model is offered. A service that
    /// does not know the field, or refused every level, is no longer sent one.
    fn other_level(&self, status: u16, detail: &str) -> Option<Level> {
        let asked = self.sent.level?;
        // A model that takes tools while it thinks only in OpenAI's other format minds
        // neither the level nor its field.
        if super::errors::names_responses(status, detail) {
            return None;
        }
        let about = |part: &str| {
            [
                "effort",
                "thinking level",
                "thinking_level",
                "thinkinglevel",
            ]
            .iter()
            .any(|name| part.contains(name))
        };
        let taken = levels_taken(detail);
        if !taken.is_empty() {
            return (!taken.contains(&asked) && (about(detail) || levels(detail).contains(&asked)))
                .then(|| Level::Of(asked.nearest(&taken).unwrap_or(taken[0])));
        }
        let part = parts(detail)
            .find(|part| refuses(part, about) || about(part) && part.contains("invalid"))?;
        let named = levels(part);
        if named.is_empty() {
            return Some(Level::Unknown);
        }
        if !named.contains(&asked) {
            return None;
        }
        let mut others = native::reasoning::profile(&self.connection)?.levels;
        others.retain(|level| *level != asked && !self.refused.levels.contains(level));
        Some(asked.nearest(&others).map_or(Level::Unknown, Level::Of))
    }
    /// Whether tool arguments come as the model writes them, without the check that they are
    /// JSON which Anthropic's service otherwise makes.
    pub(super) fn unchecked_arguments(&self) -> bool {
        self.api == Api::Anthropic && self.sent.eager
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
        let mut refused = self.refused.clone();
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
#[derive(Clone, Default, PartialEq)]
struct Refused {
    stream: bool,
    summary: bool,
    /// The output limit Janus asks for where none is set.
    output: bool,
    /// The longer one it asks of Anthropic's newer models first.
    longest: bool,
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
    /// Earlier replies handed back without the thinking behind them.
    bare: bool,
    /// The thinking level, and what to ask for in its place.
    level: Option<Level>,
    /// The levels refused so far.
    levels: Vec<ReasoningEffort>,
    /// Tool arguments as they are written.
    eager: bool,
    /// A tool whose schema leaves out what Moonshot's service insists on.
    schemas: bool,
    /// The labels that tell commentary from final answers.
    phase: bool,
    /// The notes between tool calls asked for in place of that summary.
    updates: bool,
    /// The marks that say how far the request is to be cached.
    marks: bool,
    /// The key that leads the requests of a chat to its cache.
    key: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Level {
    Of(ReasoningEffort),
    /// The service does not know the field.
    Unknown,
}

impl Refused {
    /// Makes a connection ask for what its service takes.
    fn heed(&self, connection: &mut ModelService) {
        connection.short_output = self.output;
        if self.longest {
            connection.most_output = None;
        }
        connection.wants_thinking = self.bare;
        connection.whole_arguments = self.eager;
        connection.checks_schemas = self.schemas;
        match self.level {
            Some(Level::Of(level)) => connection.taken_level = Some(level),
            // None is offered either.
            Some(Level::Unknown) => {
                if let Some(mut profile) = native::reasoning::profile(connection) {
                    profile.levels.clear();
                    let model = connection.model.clone();
                    connection.reasoning_profiles.insert(model, profile);
                }
            }
            None => {}
        }
    }
}

/// The optional fields a request carried.
#[derive(Clone, Copy, Default)]
struct Sent {
    usage: bool,
    thinking: bool,
    /// An earlier reply went without the thinking behind it.
    bare: bool,
    display: bool,
    level: Option<ReasoningEffort>,
    eager: bool,
    phase: bool,
    updates: bool,
    marks: bool,
    key: bool,
}

/// The thinking level a request asks for, wherever its format has it.
fn level(body: &Value) -> Option<ReasoningEffort> {
    [
        "/reasoning_effort",
        "/reasoning/effort",
        "/output_config/effort",
        "/generationConfig/thinkingConfig/thinkingLevel",
        "/think",
    ]
    .iter()
    .find_map(|path| body.pointer(path)?.as_str())
    .and_then(ReasoningEffort::named)
}

/// The levels an error says a service takes: "Supported values are: 'low' and 'high'",
/// "expected one of `low`, `high`".
fn levels_taken(detail: &str) -> Vec<ReasoningEffort> {
    const LISTING: [&str; 10] = [
        "supported values",
        "supported levels",
        "supported efforts",
        "valid values",
        "allowed values",
        "expected",
        "must be",
        "should be",
        "仅支持",
        "可选值",
    ];
    const BETWEEN: [&str; 7] = ["are", "is", "one", "of", "the", "following", "either"];
    LISTING
        .iter()
        .flat_map(|listing| detail.match_indices(listing))
        // Not the level it calls unexpected.
        .filter(|(at, _)| !detail[..*at].ends_with("un"))
        .map(|(at, listing)| {
            let list = &detail[at + listing.len()..];
            let end = list.find(['.', '\n', '。']).unwrap_or(list.len());
            words(&list[..end])
                .skip_while(|word| BETWEEN.contains(word))
                .filter(|word| !matches!(*word, "and" | "or"))
                .map_while(ReasoningEffort::named)
                .collect::<Vec<_>>()
        })
        .find(|levels| !levels.is_empty())
        .unwrap_or_default()
}

/// The levels a text names.
fn levels(text: &str) -> Vec<ReasoningEffort> {
    words(text).filter_map(ReasoningEffort::named).collect()
}

fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .filter(|word| !word.is_empty())
}

/// The fields that name the chat a request belongs to.
const CACHE_KEYS: [&str; 2] = ["prompt_cache_key", "session_id"];

/// Whether an error refuses `field` as one the service does not know, in the part of
/// it that names the field: "extra inputs are not permitted", "unrecognized request
/// argument", "property ... is unsupported". A part that asks for the field, as
/// DeepSeek does for thinking it was not handed back, is not a refusal, nor is a
/// mention elsewhere, such as in the echoed request of an unrelated complaint.
fn refuses_field(detail: &str, field: &str) -> bool {
    refuses(detail, |part| part.contains(field))
}

fn refuses(detail: &str, names: impl Fn(&str) -> bool) -> bool {
    const REFUSING: [&str; 13] = [
        "extra",
        "not permitted",
        "unknown",
        "unrecognized",
        "unsupported",
        "not support",
        "not enabled",
        "not allowed",
        "unexpected",
        "不支持",
        "未知",
        "不允许",
        "多余",
    ];
    parts(detail).filter(|part| names(part)).any(|part| {
        REFUSING.iter().any(|word| part.contains(word)) && !ASKING.iter().any(|w| part.contains(w))
    })
}

/// The words with which a service asks for a field rather than refusing it.
const ASKING: [&str; 6] = ["missing", "required", "must be", "缺少", "必须", "必填"];

/// Whether an error asks for `field`: "must be passed back to the API", "is missing in
/// the assistant message".
fn asks_for(detail: &str, field: &str) -> bool {
    parts(detail)
        .filter(|part| part.contains(field))
        .any(|part| ASKING.iter().any(|word| part.contains(word)))
}

fn parts(detail: &str) -> impl Iterator<Item = &str> {
    detail.split([';', '\n']).flat_map(|part| part.split("},"))
}

/// Whether the field `reasoning` is named, in quotes or at the end of a path, rather than
/// `reasoning_effort` or thinking in general.
fn names_reasoning(part: &str) -> bool {
    part.match_indices("reasoning").any(|(at, word)| {
        part[..at].ends_with(['\'', '"', '`', '.'])
            && !part[at + word.len()..]
                .starts_with(|next: char| next.is_alphanumeric() || matches!(next, '_' | '.'))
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
