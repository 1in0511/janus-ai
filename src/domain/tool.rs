use serde::{Deserialize, Serialize};
use serde_json::Value;
/// Presentation and model guidance supplied by the capability, never by the loop.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct ToolBehavior {
    pub label: String,
    /// Top-level argument to show alongside the label (e.g. path or command).
    pub subject: Option<String>,
    pub waiting_for_user: bool,
    pub instructions: String,
    pub icon: ToolIcon,
    pub label_template: Option<String>,
    pub progress: String,
    pub context: Vec<String>,
    pub results: Vec<ResultRule>,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ToolIcon {
    #[default]
    Document,
    Edit,
    Terminal,
    Folder,
    Sparkle,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct ResultRule {
    pub field: String,
    pub equals: Option<Value>,
    pub text: String,
    /// What the row of the call says, where `text` is more than a glance needs. Empty where
    /// it needs nothing, as for a command that simply worked.
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, Hash)]
pub(crate) struct ToolDisplay {
    pub icon: ToolIcon,
    pub label: String,
    pub chip: String,
    pub mono: bool,
    /// What came of it, in a few words, once it has ended.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
}

/// What can be read of JSON that is still being written: the text and the containers open
/// at its end are closed there, and a key without its value or half a number is left out.
fn so_far(json: &str) -> Value {
    if let Ok(value) = serde_json::from_str(json) {
        return value;
    }
    // Where the last whole member or item ended, and what was open there.
    let mut whole = (0, String::new());
    let mut open = String::new();
    let (mut text, mut escaped) = (false, false);
    for (at, c) in json.char_indices() {
        match c {
            _ if escaped => escaped = false,
            '\\' if text => escaped = true,
            '"' => text = !text,
            _ if text => {}
            '{' | '[' => {
                open.push(if c == '{' { '}' } else { ']' });
                whole = (at + 1, open.clone());
            }
            '}' | ']' => {
                open.pop();
                whole = (at + 1, open.clone());
            }
            ',' => whole = (at, open.clone()),
            _ => {}
        }
    }
    let closed = |text: &str, open: &str| {
        let closing: String = open.chars().rev().collect();
        serde_json::from_str::<Value>(&format!("{text}{closing}")).ok()
    };
    // An escape cut in the middle goes with the text's last characters.
    let ends = (0..6).filter_map(|cut| json.get(..json.len().checked_sub(cut)?));
    text.then(|| ends.map(|end| format!("{end}\"")))
        .into_iter()
        .flatten()
        .find_map(|text| closed(&text, &open))
        .or_else(|| closed(&json[..whole.0], &whole.1))
        .unwrap_or(Value::Null)
}

/// A small template language: JSON pointers, optionally followed by |count (array length),
/// |lines (text lines) or |s (the s of an English plural, for as many as there are). No
/// scripts or arbitrary UI code.
pub(crate) fn render(template: &str, value: &Value) -> String {
    let mut rendered = String::new();
    let mut rest = template;
    while let Some((before, expression)) = rest.split_once("{{") {
        rendered.push_str(before);
        let Some((expression, tail)) = expression.split_once("}}") else {
            rendered.push_str("{{");
            rendered.push_str(expression);
            return rendered.chars().take(1024).collect();
        };
        let (pointer, operation) = expression.split_once('|').unwrap_or((expression, ""));
        let field = value.pointer(pointer.trim()).unwrap_or(&Value::Null);
        match operation.trim() {
            "count" => rendered.push_str(&field.as_array().map_or(0, Vec::len).to_string()),
            "lines" => {
                rendered.push_str(&field.as_str().map_or(0, |s| s.lines().count()).to_string())
            }
            "s" => {
                let one = match field {
                    Value::Array(items) => items.len() == 1,
                    Value::String(text) => text.lines().count() == 1,
                    number => number == 1,
                };
                rendered.push_str(if one { "" } else { "s" });
            }
            _ => {
                if let Some(text) = field.as_str() {
                    rendered.push_str(text);
                } else if !field.is_null() {
                    rendered.push_str(&field.to_string());
                }
            }
        }
        rest = tail;
    }
    rendered.push_str(rest);
    rendered.chars().take(1024).collect()
}

impl ToolBehavior {
    pub(crate) fn display(&self, name: &str, arguments: &str) -> ToolDisplay {
        let value = so_far(arguments);
        let chip = self
            .subject
            .as_deref()
            .and_then(|key| value.get(key))
            .and_then(Value::as_str)
            .unwrap_or_default();
        let label = self
            .label_template
            .as_ref()
            .map(|template| render(template, &value).trim_end().to_owned())
            .unwrap_or_else(|| {
                if self.label.is_empty() {
                    name.into()
                } else {
                    self.label.clone()
                }
            });
        ToolDisplay {
            icon: self.icon,
            label,
            chip: chip.lines().next().unwrap_or_default().into(),
            mono: self.subject.is_some(),
            note: String::new(),
        }
    }

    fn rule(&self, value: &Value) -> Option<&ResultRule> {
        self.results.iter().find(|rule| {
            value.pointer(&rule.field).is_some_and(|field| {
                rule.equals
                    .as_ref()
                    .is_none_or(|expected| field == expected)
            })
        })
    }

    /// What the row of a call that ended well says of its result.
    pub(crate) fn result_note(&self, value: &Value) -> String {
        if value["action_performed"] == false {
            return self.result_summary(value);
        }
        self.rule(value).map_or_else(String::new, |rule| {
            render(rule.note.as_ref().unwrap_or(&rule.text), value)
        })
    }

    pub(crate) fn result_summary(&self, value: &Value) -> String {
        if value["action_performed"] == false {
            return t!(
                "尚未执行：模型要先读这个文件夹的规则",
                "Not done yet: the model has to read the folder's rules first"
            )
            .into();
        }
        self.rule(value)
            .map(|rule| render(&rule.text, value))
            .unwrap_or_else(|| t!("执行完成", "Done").into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_template_counts_in_the_plural_but_for_one() {
        let text =
            "{{/n}} line{{/n|s}}, {{/list|count}} item{{/list|s}}, {{/text|lines}} line{{/text|s}}";
        let one = json!({"n": 1, "list": ["a"], "text": "a\n"});
        assert_eq!(render(text, &one), "1 line, 1 item, 1 line");
        let more = json!({"n": 0, "list": ["a", "b"], "text": "a\nb"});
        assert_eq!(render(text, &more), "0 lines, 2 items, 2 lines");
    }

    #[test]
    fn json_still_being_written_is_read_as_far_as_it_goes() {
        let whole =
            r#"{"path":"src/\u00e9 \"a\".rs","edits":[{"old":"x\ny","at":12.5}],"all":true}"#;
        let complete: Value = serde_json::from_str(whole).unwrap();
        assert_eq!(so_far(whole), complete);
        for end in (1..whole.len()).filter(|&end| whole.is_char_boundary(end)) {
            let read = so_far(&whole[..end]);
            assert!(read.is_object(), "{read} of {}", &whole[..end]);
            // What is read is a beginning of what comes.
            if let Some(path) = read["path"].as_str() {
                let path = path.to_owned();
                assert!(
                    complete["path"].as_str().unwrap().starts_with(&path),
                    "{path}"
                );
            }
        }
        assert_eq!(
            so_far(r#"{"command":"cargo te"#),
            json!({"command": "cargo te"})
        );
        assert_eq!(so_far(r#"{"command":"ls \"#), json!({"command": "ls "}));
        assert_eq!(so_far(r#"{"a":1,"b":[1,2"#), json!({"a": 1, "b": [1]}));
        assert_eq!(so_far(r#"{"a":1,"pat"#), json!({"a": 1}));
        for nothing in ["", "tru", "\"", "}", "not json"] {
            assert!(!so_far(nothing).is_object(), "{nothing}");
        }
    }
}
