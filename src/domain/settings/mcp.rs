//! Tool servers the model may use in workspace chats, in the `mcpServers` form other
//! clients read, so a configuration can be pasted from their documentation as it is.
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

/// A local program that speaks the Model Context Protocol on its standard input and output.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct McpServer {
    pub name: String,
    pub command: String,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub disabled: bool,
}

/// Reads `{"mcpServers": {name: {command, args, env, disabled}}}`; the wrapper may be left out.
pub(crate) fn parse(text: &str) -> Result<Vec<McpServer>, String> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(Vec::new());
    }
    let value: Value =
        serde_json::from_str(text).map_err(|e| tf!("JSON 无效：{e}", "Invalid JSON: {e}"))?;
    let servers = value.get("mcpServers").unwrap_or(&value);
    let Value::Object(servers) = servers else {
        return Err(t!(
            "应为对象：{\"mcpServers\": {\"名称\": {\"command\": …}}}",
            "Expected an object: {\"mcpServers\": {\"name\": {\"command\": …}}}"
        )
        .into());
    };
    servers
        .iter()
        .map(|(name, entry)| server(name, entry))
        .collect()
}

fn server(name: &str, entry: &Value) -> Result<McpServer, String> {
    let valid = !name.is_empty()
        && name.len() <= 32
        && !name.contains("__")
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'));
    if !valid {
        return Err(tf!(
            "服务器名称“{name}”只能包含字母、数字、- 和 _（不能连续两个 _），最多 32 个字符",
            "Server name \"{name}\" may only use letters, digits, - and _ (no double _), up to 32 characters"
        ));
    }
    let Value::Object(entry) = entry else {
        return Err(tf!("“{name}”应为对象", "\"{name}\" should be an object"));
    };
    if entry.contains_key("url") && !entry.contains_key("command") {
        return Err(tf!(
            "“{name}”：暂不支持远程服务器（url），请使用本地命令（command）",
            "\"{name}\": remote servers (url) are not supported yet; use a local command"
        ));
    }
    let command = entry
        .get("command")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|c| !c.is_empty())
        .ok_or_else(|| tf!("“{name}”缺少 command", "\"{name}\" has no command"))?;
    let strings = |key: &str| -> Result<Vec<String>, String> {
        match entry.get(key) {
            None | Some(Value::Null) => Ok(Vec::new()),
            Some(Value::Array(items)) => items
                .iter()
                .map(|item| item.as_str().map(str::to_owned))
                .collect::<Option<_>>()
                .ok_or_else(|| {
                    tf!(
                        "“{name}”的 {key} 应为字符串数组",
                        "\"{name}\": {key} should be an array of strings"
                    )
                }),
            Some(_) => Err(tf!(
                "“{name}”的 {key} 应为字符串数组",
                "\"{name}\": {key} should be an array of strings"
            )),
        }
    };
    let env = match entry.get("env") {
        None | Some(Value::Null) => BTreeMap::new(),
        Some(Value::Object(env)) => env
            .iter()
            .map(|(key, value)| match value {
                Value::String(text) => Some((key.clone(), text.clone())),
                Value::Number(_) | Value::Bool(_) => Some((key.clone(), value.to_string())),
                _ => None,
            })
            .collect::<Option<_>>()
            .ok_or_else(|| {
                tf!(
                    "“{name}”的 env 值应为字符串",
                    "\"{name}\": env values should be strings"
                )
            })?,
        Some(_) => {
            return Err(tf!(
                "“{name}”的 env 应为对象",
                "\"{name}\": env should be an object"
            ));
        }
    };
    Ok(McpServer {
        name: name.into(),
        command: command.into(),
        args: strings("args")?,
        env,
        disabled: entry
            .get("disabled")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    })
}

/// The servers in the form `parse` reads, for editing.
pub(crate) fn render(servers: &[McpServer]) -> String {
    let mut map = Map::new();
    for server in servers {
        let mut entry = Map::new();
        entry.insert("command".into(), json!(server.command));
        if !server.args.is_empty() {
            entry.insert("args".into(), json!(server.args));
        }
        if !server.env.is_empty() {
            entry.insert("env".into(), json!(server.env));
        }
        if server.disabled {
            entry.insert("disabled".into(), json!(true));
        }
        map.insert(server.name.clone(), Value::Object(entry));
    }
    serde_json::to_string_pretty(&json!({ "mcpServers": map })).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn servers_are_read_in_the_form_other_clients_document() {
        let servers = parse(
            r#"{"mcpServers":{
                "files":{"command":"npx","args":["-y","@modelcontextprotocol/server-filesystem","."]},
                "github":{"command":"docker","env":{"TOKEN":"x","PORT":8080},"disabled":true}
            }}"#,
        )
        .unwrap();
        assert_eq!(servers.len(), 2);
        assert_eq!(servers[0].name, "files");
        assert_eq!(servers[0].args.len(), 3);
        assert_eq!(servers[1].env["PORT"], "8080");
        assert!(servers[1].disabled);
        assert_eq!(parse(&render(&servers)).unwrap(), servers);
        // The wrapper may be left out, and nothing at all means no servers.
        assert_eq!(parse(r#"{"a":{"command":"x"}}"#).unwrap()[0].command, "x");
        assert!(parse("  ").unwrap().is_empty());
    }

    #[test]
    fn a_configuration_that_cannot_start_a_server_is_refused_with_its_reason() {
        for (text, expected) in [
            ("{", "JSON"),
            ("[]", "{"),
            (r#"{"a b":{"command":"x"}}"#, "a b"),
            (r#"{"a__b":{"command":"x"}}"#, "a__b"),
            (r#"{"a":{"args":[]}}"#, "command"),
            (r#"{"a":{"url":"https://example.com/mcp"}}"#, "url"),
            (r#"{"a":{"command":"x","args":"-y"}}"#, "args"),
            (r#"{"a":{"command":"x","env":{"K":[]}}}"#, "env"),
        ] {
            let error = parse(text).unwrap_err();
            assert!(error.contains(expected), "{text}: {error}");
        }
    }
}
