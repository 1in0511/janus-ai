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
}
pub(crate) static TOOLS: LazyLock<Vec<Tool>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("catalog.json")).expect("invalid built-in tool catalog")
});
pub(crate) fn get(name: &str) -> Option<&'static Tool> {
    TOOLS.iter().find(|tool| tool.name == name)
}
pub(crate) fn definitions() -> Vec<Value> {
    TOOLS.iter().map(|tool|json!({"name":tool.name,"description":tool.description,"parameters":tool.parameters})).collect()
}
pub(crate) fn behavior(name: &str) -> Option<ToolBehavior> {
    get(name).map(|tool| tool.behavior.clone())
}

pub(crate) const GROUPS: &[(&str, &str)] = &[
    ("workspace-browser", "读取与搜索"),
    ("file-editor", "文件编辑"),
    ("file-organizer", "文件整理"),
    ("file-delete", "文件删除"),
    ("terminal", "终端"),
    ("ask-user", "询问用户"),
    ("authoring", "管理技能"),
];
pub(crate) fn group(name: &str) -> Option<&str> {
    if matches!(name, "load_skill" | "load_project_instructions") {
        Some("workspace-browser")
    } else {
        get(name).map(|tool| tool.group.as_str())
    }
}
