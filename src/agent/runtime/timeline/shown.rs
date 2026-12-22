//! How much of a tool result a frame shows: all of it when it is short, else the part
//! that fits, with a reference to the rest.
use crate::inference::ToolCall;
use janus_context::{clipped_ends, fair_shares, head, weight};
use serde_json::{Value, json};

/// The result of `call` as its round shows it, weighing at most about `cap`.
pub(super) fn shown(call: &ToolCall, output: &str, index: usize, cap: usize) -> String {
    // A recall page is already sized by `recall` itself; capping it again would make the
    // rest of a long result unreachable.
    if call.name == "recall" || output.len() <= cap && weight(output) <= cap {
        return output.to_owned();
    }
    let page = match call.name.as_str() {
        "read_file" => file_page(output, call, cap),
        "fetch_url" => web_page(output, cap),
        _ => None,
    };
    page.unwrap_or_else(|| inline(output, &format!("tool:{index}"), cap))
}

/// Keep the head and the tail of `text` within a weight of about `bytes`; the middle is
/// one `recall` away. The tail gets the larger share, because a command's errors and a
/// test run's summary come last.
pub(super) fn clip(text: &str, bytes: usize, reference: &str) -> String {
    let Some((start, end)) = clipped_ends(text, bytes) else {
        return text.to_owned();
    };
    let omitted = text.len() - start.len() - end.len();
    format!(
        "{start}\n[... {omitted} bytes omitted; recall {{\"ref\":\"{reference}\"}} returns the full result ...]\n{end}"
    )
}

/// A `read_file` page over its share keeps the whole lines from its start that fit, and
/// `next_page_arguments` goes on from the first one left out: reading on misses nothing,
/// where a page cut in the middle would skip what the next page starts after.
fn file_page(output: &str, call: &ToolCall, cap: usize) -> Option<String> {
    let mut page: Value = serde_json::from_str(output).ok()?;
    let content = page.get("content")?.as_str()?.to_owned();
    let start = page.get("start_line")?.as_u64()?;
    let total = page.get("total_lines")?.as_u64()?;
    let arguments: Value = serde_json::from_str(&call.arguments).unwrap_or(Value::Null);
    let path = page["next_page_arguments"]["path"]
        .as_str()
        .or_else(|| arguments["path"].as_str())?
        .to_owned();
    let count = page["next_page_arguments"]["line_count"]
        .as_u64()
        .or_else(|| arguments["line_count"].as_u64());
    page["content"] = Value::from("");
    page["next_page_arguments"] = json!({"path": path, "start_line": total, "line_count": count});
    page["page_cut"] = Value::from(
        "Only the lines shown fit in this round; next_page_arguments goes on from the next one.",
    );
    let room = cap.saturating_sub(weight(&page.to_string()));
    let mut used = 0;
    let mut kept = 0;
    for line in content.split('\n') {
        let size = weight(&Value::from(line).to_string());
        if used + size > room {
            break;
        }
        used += size;
        kept += 1;
    }
    if kept == 0 {
        return None;
    }
    let lines: Vec<&str> = content.split('\n').take(kept).collect();
    page["content"] = Value::from(lines.join("\n"));
    page["next_page_arguments"]["start_line"] = Value::from(start + kept as u64);
    if count.is_none() {
        page["next_page_arguments"]
            .as_object_mut()?
            .remove("line_count");
    }
    Some(page.to_string())
}

/// A web page over its share keeps its start, up to the end of a line where there is one
/// near, and `next_start` goes on from there.
fn web_page(output: &str, cap: usize) -> Option<String> {
    let mut page: Value = serde_json::from_str(output).ok()?;
    let field = ["content", "text"]
        .into_iter()
        .find(|field| page[*field].is_string())?;
    let content = page[field].as_str()?.to_owned();
    // Pages count characters. An older result does not say where it starts, but where it ends.
    let characters = content.chars().count() as u64;
    let start = page["start"]
        .as_u64()
        .or_else(|| page["next_start"].as_u64()?.checked_sub(characters))
        .or_else(|| page["total_chars"].as_u64()?.checked_sub(characters))?;
    page[field] = Value::from("");
    page["next_start"] = Value::from(u64::MAX);
    let room = cap.saturating_sub(weight(&page.to_string()));
    let mut kept = head_as_written(&content, room);
    if let Some(line) = kept.rfind('\n')
        && line >= kept.len() / 2
    {
        kept = &kept[..line + 1];
    }
    if kept.is_empty() {
        return None;
    }
    page["next_start"] = Value::from(start + kept.chars().count() as u64);
    page[field] = Value::from(kept);
    Some(page.to_string())
}

/// The start of `text` that weighs at most `room` once it is written as JSON: its
/// escapes count as well.
pub(super) fn head_as_written(text: &str, room: usize) -> &str {
    let mut plain = room;
    loop {
        let kept = head(text, plain);
        let written = weight(&Value::from(kept).to_string());
        if written <= room || kept.is_empty() {
            return kept;
        }
        let smaller = (weight(kept) as u128 * room as u128 / written as u128) as usize;
        plain = smaller.min(plain - 1);
    }
}

/// A tool result weighing at most about `cap`.
pub(super) fn inline(output: &str, reference: &str, cap: usize) -> String {
    // A structured result keeps its shape: each long string field is clipped on its
    // own, so small fields such as exit_code, total_lines or next_page_arguments stay
    // visible however long stdout or content is.
    if let Ok(Value::Object(mut fields)) = serde_json::from_str::<Value>(output) {
        // Each string weighs as it is written, escapes included: JSON or coloured
        // output in a field is largely `\"`, `\n` and `\u001b`, which counted as the
        // object's own would leave its fields no room at all.
        let written = |text: &str| weight(&Value::from(text).to_string()).saturating_sub(2);
        let skeleton = Value::Object(
            fields
                .iter()
                .map(|(key, value)| {
                    let value = if value.is_string() {
                        Value::from("")
                    } else {
                        value.clone()
                    };
                    (key.clone(), value)
                })
                .collect(),
        );
        // Shorter fields stay whole; what they leave over is shared by the longer.
        let room = cap.saturating_sub(weight(&skeleton.to_string()));
        let shares = fair_shares(fields.values().map(|v| v.as_str().map_or(0, written)), room);
        for (value, share) in fields.values_mut().zip(shares) {
            if share.allowed < share.needed
                && let Value::String(text) = value
            {
                // `clip` weighs the text as it is: its escapes take the rest.
                let plain =
                    (share.allowed as u128 * weight(text) as u128 / share.needed as u128) as usize;
                *text = clip(text, plain, reference);
            }
        }
        let shaped = Value::Object(fields).to_string();
        if weight(&shaped) <= cap + cap / 4 {
            return shaped;
        }
    }
    clip(output, cap, reference)
}
