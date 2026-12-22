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
}

#[derive(Clone, Debug, Serialize, Deserialize, Hash)]
pub(crate) struct ToolDisplay {
    pub icon: ToolIcon,
    pub label: String,
    pub chip: String,
    pub mono: bool,
}

/// A small template language: JSON pointers, optionally followed by
/// |count (array length) or |lines (text lines). No scripts or arbitrary UI code.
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
        let value: Value = serde_json::from_str(arguments).unwrap_or(Value::Null);
        let chip = self
            .subject
            .as_deref()
            .and_then(|key| value.get(key))
            .and_then(Value::as_str)
            .unwrap_or_default();
        let label = self
            .label_template
            .as_ref()
            .map(|template| render(template, &value))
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
        }
    }

    pub(crate) fn result_summary(&self, value: &Value) -> String {
        if value["action_performed"] == false {
            return t!(
                "尚未执行：模型要先读这个文件夹的规则",
                "Not done yet: the model has to read the folder's rules first"
            )
            .into();
        }
        self.results
            .iter()
            .find(|rule| {
                value.pointer(&rule.field).is_some_and(|field| {
                    rule.equals
                        .as_ref()
                        .is_none_or(|expected| field == expected)
                })
            })
            .map(|rule| render(&rule.text, value))
            .unwrap_or_else(|| t!("执行完成", "Done").into())
    }
}
