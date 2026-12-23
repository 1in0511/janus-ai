use crate::domain::tool::{ToolBehavior, ToolIcon};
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
    // Offered by the loop and by the workspace's knowledge, not by the catalog.
    let own = |label: &str, subject: &str, icon| ToolBehavior {
        label_template: Some(label.into()),
        subject: Some(subject.into()),
        icon,
        ..Default::default()
    };
    match name {
        "recall" => {
            let label = t!("回看 {{/ref}}", "Look back {{/ref}}");
            return Some(own(label, "query", ToolIcon::Document));
        }
        "load_skill" => {
            let label = t!("读取技能", "Read skill");
            return Some(own(label, "name", ToolIcon::Sparkle));
        }
        "load_project_instructions" => {
            let label = t!("读取规则", "Read rules");
            return Some(own(label, "path", ToolIcon::Document));
        }
        _ => {}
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
/// A tool name reduced to what tells it apart, so `read_file`, `ReadFile` and
/// `read-file` are one name.
pub(crate) fn key(name: &str) -> String {
    name.chars()
        .filter(|c| !matches!(c, '_' | '-'))
        .flat_map(char::to_lowercase)
        .collect()
}
/// The name a model wrote, without what some servers pass on around it: a namespace
/// (`functions.read_file`, `default_api:read_file`) or a format's markers
/// (`read_file<|channel|>commentary`).
pub(crate) fn bare(name: &str) -> &str {
    let mut name = name.trim();
    if let Some(at) = name.find("<|") {
        name = &name[..at];
    }
    name = name.split_whitespace().next().unwrap_or("");
    loop {
        let rest = ["functions", "function", "default_api", "tools", "tool"]
            .iter()
            .find_map(|space| {
                let rest = name.strip_prefix(space)?;
                rest.strip_prefix(['.', ':', '/'])
            });
        match rest {
            Some(rest) => name = rest,
            None => {
                let name = name.trim_matches(['"', '\'', '`']);
                // Kimi numbers its calls after the name: `functions.read_file:0`.
                return match name.rsplit_once(':') {
                    Some((name, number))
                        if !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()) =>
                    {
                        name
                    }
                    _ => name,
                };
            }
        }
    }
}
/// The built-in tool that does what a tool of another agent, called by its name, does:
/// models trained on those agents call them here too.
pub(crate) fn counterpart(name: &str) -> Option<&'static str> {
    Some(match key(bare(name)).as_str() {
        "read" | "view" | "cat" | "open" | "openfile" | "readtextfile" | "readfiles" => "read_file",
        "bash" | "shell" | "sh" | "zsh" | "powershell" | "terminal" | "exec" | "execute"
        | "executecommand" | "runshellcommand" | "runterminalcmd" | "runterminalcommand"
        | "localshell" | "runcmd" | "cmd" | "command" | "runbash" => "run_command",
        "edit"
        | "multiedit"
        | "strreplace"
        | "strreplaceeditor"
        | "strreplacebasededittool"
        | "replace"
        | "replaceinfile"
        | "searchreplace"
        | "editfiles" => "edit_file",
        "write" | "create" | "createfile" | "writetofile" | "newfile" => "write_file",
        "glob" | "find" | "findfiles" | "filesearch" | "findbyname" => "glob_files",
        "grep" | "rg" | "ripgrep" | "search" | "grepsearch" | "codebasesearch" | "searchcode"
        | "searchfile" => "search_files",
        "ls" | "dir" | "listdir" | "listfiles" | "listfolder" => "list_directory",
        "webfetch" | "fetch" | "browse" | "openurl" | "readurl" | "fetchwebpage" | "curl" => {
            "fetch_url"
        }
        "searchweb" | "googlesearch" | "bingsearch" | "internetsearch" => "web_search",
        "applydiff" | "patch" | "diff" => "apply_patch",
        "mkdir" | "createfolder" => "create_directory",
        "rm" | "delete" | "remove" | "deletepath" => "delete_file",
        "mv" | "move" | "rename" | "renamefile" | "movefile" => "move_path",
        "cp" | "copy" => "copy_file",
        "askfollowupquestion" | "askquestion" | "question" | "ask" => "ask_user",
        _ => return None,
    })
}
/// Names other agents' tools give an argument, by the name a built-in tool gives it.
const SYNONYMS: &[(&str, &[&str])] = &[
    (
        "path",
        &[
            "file_path",
            "filepath",
            "file",
            "filename",
            "file_name",
            "absolute_path",
            "relative_path",
            "target_file",
            "dir_path",
            "directory",
            "directory_path",
            "dir",
            "folder",
            "target_directory",
        ],
    ),
    (
        "old_text",
        &[
            "old_string",
            "old_str",
            "old",
            "old_content",
            "search",
            "find",
        ],
    ),
    (
        "new_text",
        &[
            "new_string",
            "new_str",
            "new",
            "new_content",
            "replace",
            "replacement",
        ],
    ),
    (
        "content",
        &[
            "contents",
            "file_text",
            "text",
            "data",
            "body",
            "new_content",
        ],
    ),
    (
        "command",
        &[
            "cmd",
            "script",
            "command_line",
            "commandline",
            "shell_command",
        ],
    ),
    (
        "working_directory",
        &["cwd", "workdir", "working_dir", "directory", "dir"],
    ),
    (
        "source",
        &["src", "from", "source_path", "old_path", "from_path"],
    ),
    (
        "destination",
        &[
            "dst",
            "dest",
            "to",
            "destination_path",
            "new_path",
            "target",
            "target_path",
        ],
    ),
    (
        "pattern",
        &[
            "glob_pattern",
            "query",
            "search",
            "search_term",
            "regex_pattern",
        ],
    ),
    (
        "query",
        &["q", "search_query", "search", "search_term", "keywords"],
    ),
    ("url", &["uri", "link", "href", "website"]),
    (
        "start_line",
        &["offset", "start", "line", "from_line", "line_start"],
    ),
    ("line_count", &["limit", "lines", "num_lines", "max_lines"]),
    ("session_id", &["session", "id", "process_id"]),
    ("input", &["text", "data", "stdin"]),
    ("case_insensitive", &["ignore_case"]),
    ("include_hidden", &["hidden"]),
    ("context_lines", &["context"]),
];
/// Arguments as smaller models write them, made into what the tool's schema asks for: a
/// number or yes-or-no written as text (`"50"`, `"true"`), and an argument under the
/// name another agent's tool gives it (`file_path`, `old_string`) where the tool takes no
/// such argument and only one such name was used. The schema turns away anything else.
pub(crate) fn fit(parameters: &Value, args: &mut Value) {
    let (Some(properties), Some(args)) =
        (parameters["properties"].as_object(), args.as_object_mut())
    else {
        return;
    };
    for (wanted, others) in SYNONYMS {
        if !properties.contains_key(*wanted) || args.contains_key(*wanted) {
            continue;
        }
        let mut used = others
            .iter()
            .filter(|other| args.contains_key(**other) && !properties.contains_key(**other));
        if let (Some(other), None) = (used.next(), used.next())
            && let Some(value) = args.remove(*other)
        {
            args.insert((*wanted).to_owned(), value);
        }
    }
    for (key, value) in args.iter_mut() {
        let Some(property) = properties.get(key) else {
            continue;
        };
        // A type may be one name or several, as `["integer", "null"]`.
        let types: Vec<&str> = match &property["type"] {
            Value::String(name) => vec![name],
            Value::Array(names) => names.iter().filter_map(Value::as_str).collect(),
            _ => continue,
        };
        let text = value.as_str().map(str::trim);
        let fitted = if types.contains(&"string") || types.contains(&value_type(value)) {
            None
        } else if types.contains(&"integer") {
            match value {
                Value::Number(n) => n
                    .as_f64()
                    .filter(|n| n.fract() == 0.0 && n.abs() < 9.0e15)
                    .map(|n| Value::from(n as i64)),
                _ => text.and_then(|t| t.parse::<i64>().ok()).map(Value::from),
            }
        } else if types.contains(&"number") {
            text.and_then(|t| t.parse::<f64>().ok())
                .filter(|n| n.is_finite())
                .map(Value::from)
        } else if types.contains(&"boolean") {
            crate::workspace::tools::boolean(value).map(Value::from)
        } else {
            None
        };
        if let Some(fitted) = fitted {
            *value = fitted;
        }
    }
}
/// A command given as a list of arguments, as Codex's shell tool takes it
/// (`["bash", "-lc", "ls"]`), as one POSIX command line: each argument as it is where it
/// holds nothing a shell reads, else in single quotes. Not for PowerShell, which quotes
/// otherwise; a list with anything but text is left for the schema to turn away.
pub(crate) fn command_line(parts: &[Value]) -> Option<String> {
    let parts: Vec<&str> = parts.iter().map(Value::as_str).collect::<Option<_>>()?;
    let plain = |part: &str| {
        !part.is_empty()
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "_-./=:+%".contains(c))
    };
    let line: Vec<String> = parts
        .iter()
        .map(|part| match plain(part) {
            true => (*part).to_owned(),
            false => format!("'{}'", part.replace('\'', r"'\''")),
        })
        .collect();
    (!line.is_empty()).then(|| line.join(" "))
}
/// The JSON Schema type of a value; a whole number is an `integer`.
fn value_type(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(n) if n.is_i64() || n.is_u64() => "integer",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}
/// Whether a tool only reads: its calls change nothing, so that they may run side by side.
/// What an MCP server says of its own tools is not known here.
pub(crate) fn reads_only(name: &str) -> bool {
    matches!(group(name), Some("workspace-browser" | "web"))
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
