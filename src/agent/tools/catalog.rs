use crate::domain::tool::ToolBehavior;
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::LazyLock;

#[derive(Deserialize)]
pub(crate) struct Tool {
    pub name: String,
    pub group: String,
    description: String,
    pub parameters: Value,
    pub behavior: ToolBehavior,
    #[serde(skip)]
    behavior_en: ToolBehavior,
}
/// In `behavior`, `x_en` is the English text of `x`: dropped for Chinese, put over `x` for English.
fn localize(value: &mut Value, english: bool) {
    match value {
        Value::Object(map) => {
            let keys: Vec<String> = map.keys().filter(|k| k.ends_with("_en")).cloned().collect();
            for key in keys {
                let text = map.remove(&key);
                if let Some(text) = text.filter(|_| english) {
                    map.insert(key.trim_end_matches("_en").into(), text);
                }
            }
            map.values_mut().for_each(|v| localize(v, english));
        }
        Value::Array(items) => items.iter_mut().for_each(|v| localize(v, english)),
        _ => {}
    }
}
pub(crate) static TOOLS: LazyLock<Vec<Tool>> = LazyLock::new(|| {
    let raw: Vec<Value> =
        serde_json::from_str(include_str!("catalog.json")).expect("invalid built-in tool catalog");
    raw.into_iter()
        .map(|mut tool| {
            let mut english = tool["behavior"].clone();
            localize(&mut english, true);
            localize(&mut tool["behavior"], false);
            let mut tool: Tool =
                serde_json::from_value(tool).expect("invalid built-in tool catalog");
            tool.behavior_en =
                serde_json::from_value(english).expect("invalid built-in tool catalog");
            tool
        })
        .collect()
});
pub(crate) fn get(name: &str) -> Option<&'static Tool> {
    TOOLS.iter().find(|tool| tool.name == name)
}
pub(crate) fn definitions() -> Vec<Value> {
    TOOLS.iter().map(|tool|json!({"name":tool.name,"description":tool.description,"parameters":tool.parameters})).collect()
}
pub(crate) fn behavior(name: &str) -> Option<ToolBehavior> {
    if let Some(behavior) = crate::agent::mcp::behavior(name) {
        return Some(behavior);
    }
    get(name).map(|tool| {
        if crate::i18n::english() {
            &tool.behavior_en
        } else {
            &tool.behavior
        }
        .clone()
    })
}

/// The tool groups a user can turn off, with their names in the interface language.
pub(crate) fn groups() -> [(&'static str, &'static str); 9] {
    [
        ("workspace-browser", t!("读取与搜索", "Read and search")),
        ("file-editor", t!("文件编辑", "File editing")),
        ("file-organizer", t!("文件整理", "File organizing")),
        ("file-delete", t!("文件删除", "File deletion")),
        ("terminal", t!("终端", "Terminal")),
        ("web", t!("读取网页", "Fetch web pages")),
        ("ask-user", t!("询问用户", "Ask user")),
        ("authoring", t!("管理技能", "Manage skills")),
        ("mcp", t!("MCP 服务器工具", "MCP server tools")),
    ]
}
pub(crate) fn group(name: &str) -> Option<&str> {
    if matches!(name, "load_skill" | "load_project_instructions") {
        Some("workspace-browser")
    } else if crate::agent::mcp::is_remote(name) {
        Some("mcp")
    } else {
        get(name).map(|tool| tool.group.as_str())
    }
}
