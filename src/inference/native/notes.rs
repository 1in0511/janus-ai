//! What a reply says beside its tool calls when it has no visible text. The newer models
//! on Anthropic's protocol write such notes as thinking: a block of its own, right before
//! the call it introduces. Other models that show only a summary of their thinking say
//! what they are about to do where the summary ends.
use super::{claude, model::Api};
use serde_json::Value;

/// The longest note kept.
const BYTES: usize = 2048;

/// The note in `blocks`, a reply as its service sent it. With `updates`, the service was
/// asked to show the notes alone, and leaves the reasoning before them empty.
pub(crate) fn note(api: Api, model: &str, updates: bool, blocks: &[Value]) -> Option<String> {
    let note = match api {
        Api::Anthropic if updates => {
            let before_calls = blocks
                .windows(2)
                .filter(|pair| pair[1]["type"] == "tool_use")
                .filter_map(|pair| written(&pair[0]["thinking"]));
            before_calls.collect::<Vec<_>>().join("\n\n")
        }
        Api::Anthropic if claude::named(model) => {
            let before = blocks.iter().take_while(|b| b["type"] != "tool_use");
            let last = before
                .filter_map(|block| written(&block["thinking"]))
                .last();
            ending(last?).to_owned()
        }
        Api::Responses => {
            let before = blocks.iter().take_while(|b| b["type"] != "function_call");
            let parts = before
                .filter_map(|item| item["summary"].as_array())
                .flatten();
            ending(parts.filter_map(|part| written(&part["text"])).last()?).to_owned()
        }
        // A thought comes in as many parts as its stream had.
        Api::Gemini => {
            let calls = blocks
                .iter()
                .position(|part| part.get("functionCall").is_some())?;
            let thought = |part: &&Value| part["thought"] == true;
            let mut pieces: Vec<&str> = blocks[..calls]
                .iter()
                .rev()
                .skip_while(|part| !thought(part))
                .take_while(thought)
                .filter_map(|part| part["text"].as_str())
                .collect();
            pieces.reverse();
            ending(&pieces.concat()).to_owned()
        }
        // OpenRouter says which of its details are summaries.
        Api::Chat => {
            let details = super::wire::blocks(blocks.first()?.get("reasoning_details")?);
            let text = details
                .iter()
                .rev()
                .find_map(|detail| match detail["type"].as_str()? {
                    "reasoning.summary" => written(&detail["summary"]),
                    "reasoning.text" if claude::named(model) => written(&detail["text"]),
                    _ => None,
                });
            ending(text?).to_owned()
        }
        _ => return None,
    };
    let note = cut(note.trim());
    (!note.is_empty()).then(|| note.to_owned())
}

fn written(text: &Value) -> Option<&str> {
    text.as_str().map(str::trim).filter(|text| !text.is_empty())
}

/// The last paragraph of `text`.
fn ending(text: &str) -> &str {
    text.trim_end().rsplit("\n\n").next().unwrap_or_default()
}

/// As much of `note` as is kept, up to the end of a line where it has more than one.
fn cut(note: &str) -> &str {
    if note.len() <= BYTES {
        return note;
    }
    let mut end = BYTES;
    while !note.is_char_boundary(end) {
        end -= 1;
    }
    let kept = &note[..end];
    kept.rfind('\n')
        .map_or(kept, |line| &kept[..line])
        .trim_end()
}
