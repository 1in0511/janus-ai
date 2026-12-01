use super::{Part, Reasoning};
use crate::domain::execution::TextUpdate;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Key {
    Chat,
    Summary(u64, u64),
    Content(u64, u64),
}

impl Reasoning {
    fn parts(&self) -> Vec<(Key, &Part)> {
        let mut parts = Vec::new();
        if !self.chat.text.is_empty() {
            parts.push((Key::Chat, &self.chat));
        }
        for (index, item) in &self.items {
            let content = item.content.values().any(|part| !part.text.is_empty());
            let selected = if content {
                &item.content
            } else {
                &item.summary
            };
            for (part, value) in selected {
                if !value.text.is_empty() {
                    let key = if content {
                        Key::Content(*index, *part)
                    } else {
                        Key::Summary(*index, *part)
                    };
                    parts.push((key, value));
                }
            }
        }
        parts
    }

    pub(crate) fn text(&self) -> String {
        self.parts()
            .iter()
            .map(|(_, part)| part.text.as_str())
            .collect::<Vec<_>>()
            .join("\n\n")
    }

    pub(crate) fn take_update(&mut self) -> Option<TextUpdate> {
        let parts = self.parts();
        let mut offset = 0;
        let mut change = None;
        for (index, (key, part)) in parts.iter().enumerate() {
            let separator = if index > 0 { "\n\n" } else { "" };
            let Some((_, old_len)) = self.published.get(index).filter(|(old, _)| old == key) else {
                let text = format!(
                    "{separator}{}",
                    parts[index..]
                        .iter()
                        .map(|(_, part)| part.text.as_str())
                        .collect::<Vec<_>>()
                        .join("\n\n")
                );
                change = Some(TextUpdate { offset, text });
                break;
            };
            offset += separator.len();
            if let Some(from) = part.dirty {
                let mut text = part.text[from..].to_owned();
                for (_, following) in &parts[index + 1..] {
                    text.push_str("\n\n");
                    text.push_str(&following.text);
                }
                change = Some(TextUpdate {
                    offset: offset + from,
                    text,
                });
                break;
            }
            debug_assert_eq!(*old_len, part.text.len());
            offset += part.text.len();
        }
        if change.is_none() && parts.len() < self.published.len() {
            change = Some(TextUpdate {
                offset,
                text: String::new(),
            });
        }
        let published = parts
            .iter()
            .map(|(key, part)| (*key, part.text.len()))
            .collect();
        self.published = published;
        self.chat.dirty = None;
        for item in self.items.values_mut() {
            for part in item.summary.values_mut().chain(item.content.values_mut()) {
                part.dirty = None;
            }
        }
        change
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn long_stream_transfers_each_byte_once_and_coalesces_unpublished_chunks() {
        let mut reasoning = Reasoning::default();
        let mut displayed = String::new();
        let mut transferred = 0;
        for index in 0..1000 {
            reasoning
                .capture_event(&json!({"choices":[{"delta":{"reasoning_content":"思考片段"}}]}));
            if index % 5 == 4 {
                let update = reasoning.take_update().unwrap();
                assert_eq!(update.offset, displayed.len());
                transferred += update.text.len();
                assert!(update.apply(&mut displayed));
            }
        }
        assert_eq!(displayed, "思考片段".repeat(1000));
        assert_eq!(transferred, displayed.len());
    }

    #[test]
    fn chunks_emit_only_the_new_suffix_and_completed_items_can_correct_earlier_parts() {
        let mut reasoning = Reasoning::default();
        let mut displayed = String::new();
        for text in ["先", "检查", "工作区"] {
            reasoning.capture_event(&json!({"choices":[{"delta":{"reasoning_content":text}}]}));
            let update = reasoning.take_update().unwrap();
            assert_eq!(update.offset, displayed.len());
            assert_eq!(update.text, text);
            assert!(update.apply(&mut displayed));
        }
        for event in [
            json!({"type":"response.reasoning_summary_text.delta","output_index":1,"summary_index":0,"delta":"摘要"}),
            json!({"type":"response.reasoning_text.delta","output_index":1,"content_index":0,"delta":"完整思考"}),
            json!({"type":"response.reasoning_text.delta","output_index":1,"content_index":1,"delta":"第二段"}),
            json!({"type":"response.reasoning_text.done","output_index":1,"content_index":0,"text":"更正"}),
            json!({"type":"response.reasoning_text.done","output_index":1,"content_index":1,"text":""}),
        ] {
            let kind = event["type"].as_str().unwrap();
            let summary = kind.contains("summary");
            reasoning.capture_event(&json!({"choices":[{"delta":{"reasoning_segments":[{"item":event["output_index"],"part":event[if summary{"summary_index"}else{"content_index"}],"kind":if summary{"summary"}else{"content"},"text":event[if kind.ends_with(".delta"){"delta"}else{"text"}],"replace":kind.ends_with(".done")}]}}]}));
            reasoning.take_update().unwrap().apply(&mut displayed);
            assert_eq!(displayed, reasoning.text());
        }
        assert!(reasoning.take_update().is_none());
        assert_eq!(displayed, "先检查工作区\n\n更正");
    }
}
