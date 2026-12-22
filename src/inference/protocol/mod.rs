//! Canonical loop messages. The native provider codecs encode these messages for transport.
mod attachments;

use crate::domain::{Message, Settings};
pub(crate) use attachments::fits_window as text_fits_window;
pub(crate) use attachments::prepare as prepare_attachments;
pub(crate) use attachments::text_of as attachment_text;
use serde_json::{Value, json};
/// Names a wire protocol in tests, which pin one (or leave the configured one, with
/// `Native`). Production requests always use the protocol the connection is set to.
#[cfg(test)]
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Api {
    #[default]
    Chat,
    Responses,
    Anthropic,
    Gemini,
    Ollama,
    Native,
}
pub(crate) fn origin(settings: &Settings) -> String {
    use sha2::{Digest, Sha256};
    let identity = json!([
        settings.id,
        settings.model,
        settings.base_url,
        settings.provider,
        settings.protocol,
        settings.key()
    ]);
    format!("{:x}", Sha256::digest(identity.to_string().as_bytes()))
}
/// A stable prompt-cache key for one conversation on one connection. Providers that
/// honor it route requests with the same key to the same cache, so a frame whose prefix
/// stays put across rounds and requests is billed as cached input.
pub(crate) fn cache_key(settings: &Settings, chat: u64) -> String {
    use sha2::{Digest, Sha256};
    let digest = format!(
        "{:x}",
        Sha256::digest(format!("{}:{chat}", origin(settings)))
    );
    format!("janus-{}", &digest[..32])
}
/// Whether the service charges more for input it stores than for plain input: Claude's
/// protocol, and OpenAI's models from 5.6 on.
pub(crate) fn charges_for_writing(settings: &Settings) -> bool {
    use crate::inference::native::model::{Api as Protocol, ModelService};
    ModelService::from(&settings.connection).api() == Protocol::Anthropic
        || openai_version(&settings.model).is_some_and(|version| version >= (5, 6))
}
/// How long a service keeps a request it was sent, counted from the last time it was read.
pub(crate) fn cache_lifetime(settings: &Settings) -> std::time::Duration {
    let minutes = if settings.base_url.contains("deepseek.com") {
        // Kept on disk for hours to days.
        120
    } else if openai_version(&settings.model).is_some_and(|version| version >= (5, 6)) {
        30
    } else {
        5
    };
    std::time::Duration::from_secs(minutes * 60)
}
/// The version in a name such as `gpt-5.6-mini` or `openai/gpt-6`.
pub(crate) fn openai_version(model: &str) -> Option<(u32, u32)> {
    let name = model
        .rsplit('/')
        .next()
        .unwrap_or(model)
        .to_ascii_lowercase();
    let version = name.strip_prefix("gpt-")?.split('-').next()?;
    let (major, minor) = version.split_once('.').unwrap_or((version, "0"));
    Some((major.parse().ok()?, minor.parse().ok()?))
}
/// A failover may use the same canonical messages, but signatures and encrypted
/// reasoning are valid only at the connection which produced them.
pub(crate) fn for_route(mut body: Value, settings: &Settings) -> Value {
    if let Some(history) = body.get_mut("_janus_history").and_then(Value::as_array_mut) {
        let origin = origin(settings);
        for turn in history {
            if turn["origin"].as_str() != Some(&origin) {
                turn["output"] = json!([]);
            }
        }
    }
    body
}
/// A round's text as the model wrote it: thinking it wrote between `<think>` tags goes
/// back to the same model and connection, as the services that write it ask; others get
/// the text alone.
fn with_inline_thinking(
    settings: &Settings,
    turn: &crate::domain::transcript::RecordedTurn,
) -> String {
    let thinking = turn
        .output
        .iter()
        .find_map(|output| output[super::decoder::INLINE_THINKING].as_str())
        .filter(|_| turn.origin.as_deref() == Some(origin(settings).as_str()));
    match thinking {
        Some(thinking) => format!("<think>\n{thinking}\n</think>\n\n{}", turn.text),
        None => turn.text.clone(),
    }
}
pub(crate) fn request_body(settings: &Settings, messages: &[Message]) -> Value {
    let mut history = Vec::new();
    let messages: Vec<Value> = messages.iter().flat_map(|m|{
        if let Some(replay) = &m.replay {
            history.push(json!({"origin":replay.turn.origin,"output":replay.turn.output}));
            let content = with_inline_thinking(settings, &replay.turn);
            let mut values = vec![json!({"role":"assistant","content":content,
                "tool_calls": replay.turn.calls.iter().map(|c| json!({"id":c.id,"type":"function","function":{"name":c.name,"arguments":c.arguments}})).collect::<Vec<_>>()})];
            if let Some(reasoning) = &replay.turn.reasoning { values[0]["reasoning_content"] = json!(reasoning); }
            values.extend(replay.turn.calls.iter().zip(&replay.results).map(|(c,r)| json!({"role":"tool","tool_call_id":c.id,"content":r})));
            return values;
        }
        let mut value=json!({"role":m.role,"content":m.content});
        if !m.attachments.is_empty(){value["content"]=json!(attachments::parts(m));}
        if let Some(reasoning)=&m.reasoning_content{value["reasoning_content"]=json!(reasoning);}
        vec![value]
    }).collect();
    let mut body = json!({"model":settings.model,"stream":true,"messages":messages});
    if !history.is_empty() {
        body["_janus_history"] = json!(history);
    }
    for_route(body, settings)
}
