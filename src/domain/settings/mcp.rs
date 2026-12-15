//! Tool servers the model may use in workspace chats, in the `mcpServers` form other
//! clients read, so a configuration can be pasted from their documentation as it is.
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

/// A server that speaks the Model Context Protocol: a local program on its standard input
/// and output, or a remote one over Streamable HTTP (or the older HTTP+SSE) at `url`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct McpServer {
    pub name: String,
    pub command: String,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
    /// Where a local program starts, if not in the workspace; relative to the workspace.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub cwd: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub url: String,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub headers: BTreeMap<String, String>,
    /// The older HTTP+SSE transport at `url`, rather than Streamable HTTP.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub sse: bool,
    pub disabled: bool,
    /// Tools of the server the model is not offered, by the server's own names.
    #[serde(skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub disabled_tools: std::collections::BTreeSet<String>,
}

impl McpServer {
    /// The server as it runs: which of its tools are offered does not change that.
    pub(crate) fn running(&self) -> Self {
        Self {
            disabled_tools: Default::default(),
            ..self.clone()
        }
    }
}

/// Reads `{"mcpServers": {name: {command, args, env, disabled}}}`; the wrapper may be left
/// out, or be VS Code's `servers`.
pub(crate) fn parse(text: &str) -> Result<Vec<McpServer>, String> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(Vec::new());
    }
    let value: Value =
        serde_json::from_str(text).map_err(|e| tf!("JSON 无效：{e}", "Invalid JSON: {e}"))?;
    // VS Code's `mcp.json` names them `servers`, beside the `inputs` it asks the user for.
    let servers = value
        .get("mcpServers")
        .or_else(|| {
            value.get("servers").filter(|servers| {
                servers.is_object()
                    && servers.get("command").is_none()
                    && servers.get("url").is_none()
            })
        })
        .unwrap_or(&value);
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
    let kind = entry
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let text = |key: &str| {
        entry
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or_default()
            .to_owned()
    };
    let (command, url) = (text("command"), text("url"));
    match (command.is_empty(), url.is_empty()) {
        (true, true) => {
            return Err(tf!(
                "“{name}”缺少 command（本地程序）或 url（远程服务器）",
                "\"{name}\" has neither a command (local program) nor a url (remote server)"
            ));
        }
        (false, false) => {
            return Err(tf!(
                "“{name}”只能填写 command 或 url 其中之一",
                "\"{name}\" may have a command or a url, not both"
            ));
        }
        _ => {}
    }
    if !url.is_empty() && !(url.starts_with("https://") || url.starts_with("http://")) {
        return Err(tf!(
            "“{name}”的 url 应以 https:// 或 http:// 开头",
            "\"{name}\": the url should start with https:// or http://"
        ));
    }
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
    let pairs = |key: &str| -> Result<BTreeMap<String, String>, String> {
        let invalid = || {
            tf!(
                "“{name}”的 {key} 应为值为字符串的对象",
                "\"{name}\": {key} should be an object of strings"
            )
        };
        match entry.get(key) {
            None | Some(Value::Null) => Ok(BTreeMap::new()),
            Some(Value::Object(pairs)) => pairs
                .iter()
                .map(|(key, value)| match value {
                    Value::String(text) => Some((key.clone(), text.clone())),
                    Value::Number(_) | Value::Bool(_) => Some((key.clone(), value.to_string())),
                    _ => None,
                })
                .collect::<Option<_>>()
                .ok_or_else(invalid),
            Some(_) => Err(invalid()),
        }
    };
    let headers = pairs("headers")?;
    for (key, value) in &headers {
        if reqwest::header::HeaderName::from_bytes(key.as_bytes()).is_err()
            || reqwest::header::HeaderValue::from_str(value).is_err()
        {
            return Err(tf!(
                "“{name}”的请求头 {key} 无效",
                "\"{name}\": the header {key} is not valid"
            ));
        }
    }
    // The older transport, named as such or, as other clients assume, by an address
    // ending in /sse.
    let sse = !url.is_empty() && (kind == "sse" || (kind.is_empty() && sse_address(&url)));
    Ok(McpServer {
        name: name.into(),
        command,
        args: strings("args")?,
        env: pairs("env")?,
        cwd: text("cwd"),
        url,
        headers,
        sse,
        disabled: entry
            .get("disabled")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        disabled_tools: strings("disabledTools")?.into_iter().collect(),
    })
}

/// Whether `url` looks like the older transport's: its path ends in `/sse`.
fn sse_address(url: &str) -> bool {
    reqwest::Url::parse(url).is_ok_and(|url| url.path().trim_end_matches('/').ends_with("/sse"))
}

/// Whether both lists hold the same servers, in whatever order: the configuration
/// text lists them by name, and settings saved before may keep them in another.
pub(crate) fn same(one: &[McpServer], other: &[McpServer]) -> bool {
    one.len() == other.len() && one.iter().all(|server| other.contains(server))
}

/// The servers in the form `parse` reads, for editing.
pub(crate) fn render(servers: &[McpServer]) -> String {
    let mut map = Map::new();
    for server in servers {
        let mut entry = Map::new();
        if server.url.is_empty() {
            entry.insert("command".into(), json!(server.command));
        } else {
            if server.sse {
                entry.insert("type".into(), json!("sse"));
            } else if sse_address(&server.url) {
                entry.insert("type".into(), json!("http"));
            }
            entry.insert("url".into(), json!(server.url));
        }
        if !server.headers.is_empty() {
            entry.insert("headers".into(), json!(server.headers));
        }
        if !server.args.is_empty() {
            entry.insert("args".into(), json!(server.args));
        }
        if !server.env.is_empty() {
            entry.insert("env".into(), json!(server.env));
        }
        if !server.cwd.is_empty() {
            entry.insert("cwd".into(), json!(server.cwd));
        }
        if server.disabled {
            entry.insert("disabled".into(), json!(true));
        }
        if !server.disabled_tools.is_empty() {
            entry.insert("disabledTools".into(), json!(server.disabled_tools));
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
                "github":{"command":"docker","env":{"TOKEN":"x","PORT":8080},"disabled":true},
                "remote":{"type":"http","url":"https://example.com/mcp","headers":{"Authorization":"Bearer t"}}
            }}"#,
        )
        .unwrap();
        assert_eq!(servers.len(), 3);
        assert_eq!(servers[2].url, "https://example.com/mcp");
        assert_eq!(servers[2].headers["Authorization"], "Bearer t");
        assert!(servers[2].command.is_empty());
        assert_eq!(servers[0].name, "files");
        assert_eq!(servers[0].args.len(), 3);
        assert_eq!(servers[1].env["PORT"], "8080");
        assert!(servers[1].disabled);
        assert_eq!(parse(&render(&servers)).unwrap(), servers);
        // Tools switched off are kept with the server, and do not change how it runs.
        let fewer = parse(r#"{"a":{"command":"x","disabledTools":["write","delete"]}}"#).unwrap();
        assert_eq!(fewer[0].disabled_tools.len(), 2);
        let rendered: Value = serde_json::from_str(&render(&fewer)).unwrap();
        assert_eq!(
            rendered["mcpServers"]["a"]["disabledTools"],
            json!(["delete", "write"])
        );
        assert_eq!(parse(&render(&fewer)).unwrap(), fewer);
        assert_eq!(
            fewer[0].running(),
            parse(r#"{"a":{"command":"x"}}"#).unwrap()[0]
        );
        assert!(!servers[2].sse);
        // The older SSE transport: named, or by an address ending in /sse.
        let older = parse(
            r#"{"a":{"type":"sse","url":"https://e.com/events"},"b":{"url":"https://e.com/sse/"},"c":{"type":"http","url":"https://e.com/sse"}}"#,
        )
        .unwrap();
        assert!(older[0].sse && older[1].sse && !older[2].sse);
        assert_eq!(parse(&render(&older)).unwrap(), older);
        // Where the program starts is kept with it.
        let placed =
            parse(r#"{"a":{"command":"node","args":["build/index.js"],"cwd":"/srv/x"}}"#).unwrap();
        assert_eq!(placed[0].cwd, "/srv/x");
        assert_eq!(parse(&render(&placed)).unwrap(), placed);
        // VS Code's form, with what it asks the user for beside the servers; a server named
        // `servers` is still one.
        let code = parse(
            r#"{"inputs":[{"type":"promptString","id":"token","password":true}],
                "servers":{
                    "github":{"type":"http","url":"https://api.githubcopilot.com/mcp/","headers":{"Authorization":"Bearer ${input:token}"}},
                    "fs":{"type":"stdio","command":"npx","args":["-y","server"]}
                }}"#,
        )
        .unwrap();
        let names: Vec<&str> = code.iter().map(|server| server.name.as_str()).collect();
        assert_eq!(names, ["fs", "github"]);
        assert_eq!(code[1].url, "https://api.githubcopilot.com/mcp/");
        assert_eq!(
            parse(r#"{"servers":{"command":"x"}}"#).unwrap()[0].name,
            "servers"
        );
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
            (
                r#"{"a":{"command":"x","url":"https://example.com/mcp"}}"#,
                "url",
            ),
            (r#"{"a":{"url":"ftp://example.com/mcp"}}"#, "https://"),
            (
                r#"{"a":{"url":"https://e.com/mcp","headers":{"Bad Name":"x"}}}"#,
                "Bad Name",
            ),
            (r#"{"a":{"command":"x","args":"-y"}}"#, "args"),
            (r#"{"a":{"command":"x","env":{"K":[]}}}"#, "env"),
        ] {
            let error = parse(text).unwrap_err();
            assert!(error.contains(expected), "{text}: {error}");
        }
    }
}
