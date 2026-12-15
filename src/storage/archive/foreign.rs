//! Chats exported from ChatGPT and Claude (`conversations.json`, alone or in the export's
//! ZIP file), as Janus chats: the conversation as it was last shown, text only, with
//! Claude's extracted attachments kept as text files.

use crate::{
    domain::{Chat, Message, Role, attachment::Attachment},
    storage::attachments::Repository,
};
use serde_json::Value;
use std::collections::HashSet;

/// The `conversations.json` in an export's ZIP file.
pub(super) fn conversations_in_zip(
    file: &mut std::fs::File,
    limit: u64,
) -> Result<Vec<u8>, String> {
    let bytes = super::zip_file::read(
        file,
        |name| name.rsplit('/').next() == Some("conversations.json"),
        limit,
    )
    .map_err(|()| t!("ZIP 文件无法读取", "The ZIP file cannot be read"))?
    .ok_or(t!(
        "ZIP 文件里没有 conversations.json，不是 ChatGPT 或 Claude 的导出",
        "The ZIP file has no conversations.json: it is not a ChatGPT or Claude export"
    ))?;
    // Reading stops at the limit, so a file that reaches it was cut short.
    if bytes.len() as u64 >= limit {
        return Err(tf!(
            "ZIP 文件里的 conversations.json 超过 {} MB，无法导入",
            "conversations.json in the ZIP file is over {} MB and cannot be imported",
            limit >> 20
        ));
    }
    Ok(bytes)
}

/// The most chats one import adds: the newest of them.
pub(crate) const MAX_CHATS: usize = if cfg!(test) { 100 } else { 10_000 };

/// Keeps the newest [`MAX_CHATS`] of `chats`, oldest first, where there are more; returns
/// how many older ones went.
pub(super) fn keep_newest(chats: &mut Vec<Chat>) -> usize {
    if chats.len() <= MAX_CHATS {
        return 0;
    }
    chats.sort_by_key(|chat| chat.updated_at);
    let older = chats.len() - MAX_CHATS;
    chats.drain(..older);
    older
}

/// The chats in the ChatGPT or Claude export `bytes` hold, oldest first, and how many
/// older ones were left out past [`MAX_CHATS`]; `None` when they hold neither.
/// Conversations are parsed one at a time, so a large export is never held whole as
/// parsed JSON, which takes several times the room of its text.
pub(super) fn chats(
    bytes: &[u8],
    repository: &Repository,
) -> Option<Result<(Vec<Chat>, usize), String>> {
    let mut deserializer = serde_json::Deserializer::from_slice(bytes);
    let outcome =
        serde::Deserializer::deserialize_seq(&mut deserializer, Conversations { repository })
            .ok()?;
    deserializer.end().ok()?;
    match outcome {
        Outcome::Neither => None,
        Outcome::Failed(error) => Some(Err(error)),
        Outcome::Chats(mut chats, mut older) => {
            older += keep_newest(&mut chats);
            chats.sort_by_key(|chat| chat.updated_at);
            Some(Ok((chats, older)))
        }
    }
}

enum Outcome {
    Neither,
    Failed(String),
    /// The chats, and how many older ones were left out.
    Chats(Vec<Chat>, usize),
}

/// Reads the list of conversations, turning each into a chat as it comes.
struct Conversations<'a> {
    repository: &'a Repository,
}

impl<'de> serde::de::Visitor<'de> for Conversations<'_> {
    type Value = Outcome;

    fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
        formatter.write_str("a list of conversations")
    }

    fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Outcome, A::Error> {
        // The rest is passed over without being kept, so the list still ends as it should.
        fn rest<'de, A: serde::de::SeqAccess<'de>>(
            mut seq: A,
            outcome: Outcome,
        ) -> Result<Outcome, A::Error> {
            while seq.next_element::<serde::de::IgnoredAny>()?.is_some() {}
            Ok(outcome)
        }
        // Told by the first conversation: ChatGPT's have a mapping, Claude's messages.
        let mut kind = None;
        let mut chats = Vec::new();
        let mut older = 0;
        while let Some(conversation) = seq.next_element::<Value>()? {
            let chatgpt = match kind {
                Some(chatgpt) => chatgpt,
                None if conversation.get("mapping").is_some() => true,
                None if conversation.get("chat_messages").is_some() => false,
                None => return rest(seq, Outcome::Neither),
            };
            kind = Some(chatgpt);
            let chat = match chatgpt {
                true => Ok(from_chatgpt(&conversation)),
                false => from_claude(&conversation, self.repository),
            };
            match chat {
                // Older ones go as the list runs on, so one of very many small
                // conversations never holds them all at once.
                Ok(Some(chat)) => {
                    chats.push(chat);
                    if chats.len() == 2 * MAX_CHATS {
                        older += keep_newest(&mut chats);
                    }
                }
                Ok(None) => {}
                Err(error) => return rest(seq, Outcome::Failed(error)),
            }
        }
        Ok(match kind {
            Some(_) => Outcome::Chats(chats, older),
            None => Outcome::Neither,
        })
    }
}

fn from_chatgpt(conversation: &Value) -> Option<Chat> {
    let mapping = conversation.get("mapping")?.as_object()?;
    // The branch shown last runs from the current node up to the root.
    let mut node = conversation
        .get("current_node")
        .and_then(Value::as_str)
        .or_else(|| {
            mapping
                .iter()
                .filter(|(_, entry)| {
                    entry
                        .get("children")
                        .and_then(Value::as_array)
                        .is_none_or(Vec::is_empty)
                })
                .max_by(|(_, a), (_, b)| time(a).total_cmp(&time(b)))
                .map(|(id, _)| id.as_str())
        })?;
    let mut path = Vec::new();
    let mut seen = HashSet::new();
    while let Some(entry) = mapping.get(node) {
        if !seen.insert(node) {
            break;
        }
        path.push(entry);
        match entry.get("parent").and_then(Value::as_str) {
            Some(parent) => node = parent,
            None => break,
        }
    }
    path.reverse();
    let mut messages = Vec::new();
    for message in path.iter().filter_map(|entry| entry.get("message")) {
        if message.pointer("/metadata/is_visually_hidden_from_conversation")
            == Some(&Value::Bool(true))
            || message
                .get("recipient")
                .and_then(Value::as_str)
                .is_some_and(|recipient| recipient != "all")
        {
            continue;
        }
        let role = match message.pointer("/author/role").and_then(Value::as_str) {
            Some("user") => Role::User,
            Some("assistant") => Role::Assistant,
            _ => continue,
        };
        let content = message.get("content");
        let kind = content
            .and_then(|content| content.get("content_type"))
            .and_then(Value::as_str);
        if !matches!(kind, Some("text" | "multimodal_text")) {
            continue;
        }
        let parts = content
            .and_then(|content| content.get("parts"))
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default();
        let text: Vec<String> = parts
            .iter()
            .filter_map(|part| match part {
                Value::String(text) => Some(without_citations(text)),
                // Voice chats keep what was said as a transcription beside the audio.
                Value::Object(part) => match part.get("content_type").and_then(Value::as_str) {
                    Some("audio_transcription") => part
                        .get("text")
                        .and_then(Value::as_str)
                        .map(without_citations),
                    Some("image_asset_pointer") => Some("[image]".into()),
                    _ => None,
                },
                _ => None,
            })
            .filter(|text| !text.trim().is_empty())
            .collect();
        push(&mut messages, role, text.join("\n\n"), Vec::new());
    }
    let updated = conversation
        .get("update_time")
        .or_else(|| conversation.get("create_time"))
        .and_then(Value::as_f64);
    chat(
        conversation.get("title"),
        messages,
        updated.map(|t| t as u64),
    )
}

fn time(entry: &Value) -> f64 {
    entry
        .pointer("/message/create_time")
        .and_then(Value::as_f64)
        .unwrap_or(0.0)
}

/// ChatGPT's replies mark citations with private-use characters around a reference,
/// which mean nothing outside ChatGPT.
fn without_citations(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut hidden = false;
    for c in text.chars() {
        match c {
            '\u{e200}' => hidden = true,
            '\u{e201}' => hidden = false,
            '\u{e000}'..='\u{f8ff}' => {}
            c if !hidden => out.push(c),
            _ => {}
        }
    }
    out
}

fn from_claude(conversation: &Value, repository: &Repository) -> Result<Option<Chat>, String> {
    let Some(entries) = conversation.get("chat_messages").and_then(Value::as_array) else {
        return Ok(None);
    };
    let mut messages = Vec::new();
    for entry in entries {
        let role = match entry.get("sender").and_then(Value::as_str) {
            Some("human") => Role::User,
            Some("assistant") => Role::Assistant,
            _ => continue,
        };
        let blocks: Vec<&str> = entry
            .get("content")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default()
            .iter()
            .filter(|block| block.get("type").and_then(Value::as_str) == Some("text"))
            .filter_map(|block| block.get("text").and_then(Value::as_str))
            .collect();
        let mut text = if blocks.is_empty() {
            entry
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned()
        } else {
            blocks.join("\n\n")
        };
        let mut attachments = Vec::new();
        for file in entry
            .get("attachments")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default()
        {
            let (Some(name), Some(content)) = (
                file.get("file_name").and_then(Value::as_str),
                file.get("extracted_content").and_then(Value::as_str),
            ) else {
                continue;
            };
            if content.trim().is_empty() {
                continue;
            }
            let name = if name.contains('.') {
                name.to_owned()
            } else {
                format!("{name}.txt")
            };
            // Past what a message holds, the text stays readable in the message.
            if attachments.len() == crate::domain::attachment::MAX_ATTACHMENTS {
                text.push_str(&format!("\n\n{name}:\n\n{content}"));
                continue;
            }
            // What Claude kept of a PDF or Word file is its text, which goes in as a
            // text file; text too long for one stays readable in the message.
            match repository
                .add_bytes(&name, content.as_bytes())
                .or_else(|_| repository.add_bytes(&format!("{name}.txt"), content.as_bytes()))
            {
                Ok(attachment) => attachments.push(attachment),
                Err(_) => text.push_str(&format!("\n\n{name}:\n\n{content}")),
            }
        }
        push(&mut messages, role, text, attachments);
    }
    let updated = ["updated_at", "created_at"]
        .iter()
        .find_map(|key| conversation.get(*key).and_then(Value::as_str))
        .and_then(seconds);
    Ok(chat(conversation.get("name"), messages, updated))
}

/// Adds a message, joined to the one before when both are from the same side, as
/// tool use leaves several replies in a row.
fn push(messages: &mut Vec<Message>, role: Role, text: String, attachments: Vec<Attachment>) {
    let text = text.trim().to_owned();
    if text.is_empty() && attachments.is_empty() {
        return;
    }
    if let Some(last) = messages.last_mut()
        && last.role == role
        && last.attachments.len() + attachments.len() <= crate::domain::attachment::MAX_ATTACHMENTS
    {
        if !text.is_empty() {
            if !last.content.is_empty() {
                last.content.push_str("\n\n");
            }
            last.content.push_str(&text);
        }
        last.attachments.extend(attachments);
        return;
    }
    let mut message = Message::text(role, text);
    message.attachments = attachments;
    messages.push(message);
}

fn chat(title: Option<&Value>, messages: Vec<Message>, updated: Option<u64>) -> Option<Chat> {
    if !messages.iter().any(|message| message.role == Role::User) {
        return None;
    }
    let mut chat = Chat::new(0);
    let title = title
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|title| !title.is_empty())
        .map(String::from)
        .unwrap_or_else(|| {
            let first = messages
                .iter()
                .find(|message| message.role == Role::User)
                .map(|message| message.content.as_str())
                .unwrap_or_default();
            first
                .lines()
                .next()
                .unwrap_or_default()
                .chars()
                .take(48)
                .collect()
        });
    if !title.is_empty() {
        chat.title = title.chars().take(200).collect();
    }
    chat.messages = messages;
    if let Some(updated) = updated.filter(|&updated| updated > 0) {
        chat.updated_at = updated;
    }
    Some(chat)
}

/// Seconds since 1970 for an ISO 8601 time such as `2024-03-01T12:00:00.123+08:00`.
fn seconds(text: &str) -> Option<u64> {
    let (date, time) = text.split_once(['T', ' '])?;
    let mut date = date.split('-').map(|part| part.parse::<i64>().ok());
    let (year, month, day) = (date.next()??, date.next()??, date.next()??);
    if !(1..=9999).contains(&year) || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let clock: String = time.chars().take(8).collect();
    let mut clock = clock.split(':').map(|part| part.parse::<i64>().ok());
    let (hour, minute, second) = (clock.next()??, clock.next()??, clock.next()??);
    if !(0..=24).contains(&hour) || !(0..=59).contains(&minute) || !(0..=60).contains(&second) {
        return None;
    }
    let zone = time.get(8..).unwrap_or_default();
    let zone = zone.trim_start_matches(|c: char| c == '.' || c.is_ascii_digit());
    let offset = match zone.chars().next() {
        Some(sign @ ('+' | '-')) => {
            let digits: String = zone[1..].chars().filter(char::is_ascii_digit).collect();
            let hours = digits.get(..2)?.parse::<i64>().ok()?;
            let minutes = digits
                .get(2..4)
                .and_then(|m| m.parse::<i64>().ok())
                .unwrap_or(0);
            let offset = hours * 3600 + minutes * 60;
            if sign == '+' { offset } else { -offset }
        }
        _ => 0,
    };
    let days = days_from_civil(year, month, day);
    u64::try_from(days * 86_400 + hour * 3600 + minute * 60 + second - offset).ok()
}

/// Days since 1970-01-01 for a date, after Howard Hinnant's algorithm.
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400;
    let day_of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn repository() -> Repository {
        Repository::new(&std::env::temp_dir().join(format!(
            "janus-foreign-{}-{}/state.sqlite3",
            std::process::id(),
            crate::domain::execution::timestamp()
        )))
    }

    #[test]
    fn chatgpt_exports_give_the_branch_shown_last() {
        let export = json!([{
            "title": "Rust 生命周期",
            "create_time": 1_700_000_000.5,
            "update_time": 1_700_000_100.25,
            "current_node": "d",
            "mapping": {
                "root": {"id": "root", "message": null, "parent": null, "children": ["s"]},
                "s": {"message": {"author": {"role": "system"}, "content": {"content_type": "text", "parts": [""]},
                      "metadata": {"is_visually_hidden_from_conversation": true}}, "parent": "root", "children": ["a"]},
                "a": {"message": {"author": {"role": "user"}, "content": {"content_type": "multimodal_text",
                      "parts": [{"content_type": "image_asset_pointer"}, "这张图里是什么？",
                                {"content_type": "audio_transcription", "text": "还有这只狗"},
                                {"content_type": "audio_asset_pointer"}]}}, "parent": "s", "children": ["old", "b"]},
                "old": {"message": {"author": {"role": "assistant"}, "content": {"content_type": "text", "parts": ["An answer written over"]}},
                      "parent": "a", "children": []},
                "b": {"message": {"author": {"role": "assistant"}, "recipient": "browser",
                      "content": {"content_type": "code", "text": "search(\"x\")"}}, "parent": "a", "children": ["c"]},
                "c": {"message": {"author": {"role": "tool"}, "content": {"content_type": "text", "parts": ["results"]}},
                      "parent": "b", "children": ["c2"]},
                "c2": {"message": {"author": {"role": "assistant"}, "content": {"content_type": "thoughts", "thoughts": []}},
                      "parent": "c", "children": ["d"]},
                "d": {"message": {"author": {"role": "assistant"}, "recipient": "all",
                      "content": {"content_type": "text", "parts": ["一只猫\u{e200}cite\u{e202}turn0search1\u{e201}。"]}},
                      "parent": "c2", "children": []}
            }
        }]);
        let (chats, _) = chats(export.to_string().as_bytes(), &repository())
            .unwrap()
            .unwrap();
        assert_eq!(chats.len(), 1);
        let chat = &chats[0];
        assert_eq!(chat.title, "Rust 生命周期");
        assert_eq!(chat.updated_at, 1_700_000_100);
        let messages: Vec<_> = chat
            .messages
            .iter()
            .map(|message| (message.role.clone(), message.content.as_str()))
            .collect();
        assert_eq!(
            messages,
            [
                (Role::User, "[image]\n\n这张图里是什么？\n\n还有这只狗"),
                (Role::Assistant, "一只猫。")
            ]
        );
    }

    #[test]
    fn exports_are_read_a_conversation_at_a_time_up_to_the_limit() {
        let repository = repository();
        let said = |at: usize| {
            let text = at.to_string();
            let updated = format!(
                "2024-01-01T{:02}:{:02}:{:02}Z",
                at / 3600,
                at / 60 % 60,
                at % 60
            );
            json!({"uuid": text, "name": text, "updated_at": updated, "chat_messages": [
                {"sender": "human", "text": text, "content": []}
            ]})
        };
        let export = Value::Array((0..3).map(&said).collect());
        let (found, older) = chats(export.to_string().as_bytes(), &repository)
            .unwrap()
            .unwrap();
        assert_eq!((found.len(), older), (3, 0));
        // Past the limit, the newest are kept wherever they are in the list, and the
        // older ones are counted; a list long enough to hold twice as many is thinned
        // as it is read.
        for count in [MAX_CHATS + 1, 2 * MAX_CHATS + 5] {
            let export = Value::Array((0..count).rev().map(&said).collect());
            let (found, older) = chats(export.to_string().as_bytes(), &repository)
                .unwrap()
                .unwrap();
            assert_eq!((found.len(), older), (MAX_CHATS, count - MAX_CHATS));
            let oldest = (count - MAX_CHATS).to_string();
            assert_eq!(found[0].title, oldest);
            assert_eq!(found.last().unwrap().title, (count - 1).to_string());
        }
        // Neither kind, an empty list, broken JSON or text after the list is no export.
        for neither in [
            &b"[]"[..],
            b"[{\"other\": 1}, {\"mapping\": {}}]",
            b"[{\"chat_messages\": []",
            b"[] x",
        ] {
            assert!(chats(neither, &repository).is_none());
        }
    }

    #[test]
    fn claude_exports_keep_attachments_as_text_files() {
        let repository = repository();
        let export = json!([
            {"uuid": "1", "name": "", "updated_at": "2024-03-01T12:00:00.123456+08:00", "chat_messages": [
                {"sender": "human", "text": "Summarize this", "content": [{"type": "text", "text": "Summarize this"}],
                 "attachments": [{"file_name": "notes", "extracted_content": "Line one\nLine two"},
                                 {"file_name": "report.pdf", "extracted_content": "Quarterly report"},
                                 {"file_name": "plan.docx", "extracted_content": "Plan"},
                                 {"file_name": "old.doc", "extracted_content": "Old"},
                                 {"file_name": "old.ppt", "extracted_content": "Older"}]},
                {"sender": "assistant", "text": "", "content": [{"type": "text", "text": "Part one."},
                    {"type": "tool_use", "name": "x"}, {"type": "text", "text": "Part two."}]},
                {"sender": "assistant", "text": "And more.", "content": []}
            ]},
            {"uuid": "2", "name": "Empty", "created_at": "2023-01-01T00:00:00Z", "chat_messages": []}
        ]);
        let (chats, _) = chats(export.to_string().as_bytes(), &repository)
            .unwrap()
            .unwrap();
        assert_eq!(chats.len(), 1, "a chat without messages is left out");
        let chat = &chats[0];
        assert_eq!(chat.title, "Summarize this");
        assert_eq!(chat.updated_at, 1_709_265_600);
        let names: Vec<_> = chat.messages[0]
            .attachments
            .iter()
            .map(|attachment| attachment.name.as_str())
            .collect();
        assert_eq!(
            names,
            [
                "notes.txt",
                "report.pdf.txt",
                "plan.docx",
                "old.doc",
                "old.ppt"
            ]
        );
        assert_eq!(
            chat.messages[1].content,
            "Part one.\n\nPart two.\n\nAnd more."
        );
        assert!(super::chats(br#"{"version": 2}"#, &repository).is_none());
        assert!(super::chats(br#"[{"other": 1}]"#, &repository).is_none());
        // Past what a message holds, the rest stay readable in its text; empty ones take
        // no room.
        let most = crate::domain::attachment::MAX_ATTACHMENTS;
        let files: Vec<Value> = [json!({"file_name": "blank.txt", "extracted_content": " "})]
            .into_iter()
            .chain((0..=most).map(|at| {
                json!({"file_name": format!("file{at}.txt"), "extracted_content": format!("content {at}")})
            }))
            .collect();
        let export = json!([{"uuid": "3", "name": "Many", "chat_messages": [
            {"sender": "human", "text": "Read these", "content": [], "attachments": files}
        ]}]);
        let (many, _) = super::chats(export.to_string().as_bytes(), &repository)
            .unwrap()
            .unwrap();
        let message = &many[0].messages[0];
        assert_eq!(message.attachments.len(), most);
        assert_eq!(message.attachments[0].name, "file0.txt");
        assert!(
            message
                .content
                .ends_with(&format!("file{most}.txt:\n\ncontent {most}")),
            "{}",
            message.content
        );
    }

    #[test]
    fn times_are_read_with_their_offset() {
        assert_eq!(seconds("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(seconds("2000-03-01T00:00:01+00:00"), Some(951_868_801));
        assert_eq!(seconds("2024-03-01T12:00:00-01:30"), Some(1_709_299_800));
        assert_eq!(seconds("yesterday"), None);
        assert_eq!(seconds("99999999999999-01-01T00:00:00Z"), None);
        assert_eq!(seconds("2024-13-01T00:00:00Z"), None);
    }
}
