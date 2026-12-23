pub(crate) mod mcp;
mod network;
mod preferences;
mod provider;
mod reasoning;
mod routing;

pub(crate) use network::{NetworkSettings, ProxyMode, ProxyScope, unusable_proxy};
pub(crate) use preferences::{Appearance, Expansion, Language, Preferences, SendShortcut};
pub(crate) use provider::{LocalServer, Provider};
pub(crate) use reasoning::{
    ReasoningBudget, ReasoningControl, ReasoningEffort, ReasoningKind, ReasoningProfile,
};
#[cfg(test)]
pub(crate) use routing::VARIABLES;
pub(crate) use routing::environment_provider;
use serde::{Deserialize, Serialize};
use std::ops::{Deref, DerefMut};

#[derive(Clone, Copy, Default, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ApiProtocol {
    #[default]
    Auto,
    ChatCompletions,
    Responses,
    Anthropic,
    Gemini,
    Ollama,
}

/// An API key as pasted, without what often comes with it: a `Bearer ` in front, quotes
/// around it, or spaces and line breaks from the page it was copied from. No key has
/// them, and in a request header they make it fail.
pub(crate) fn clean_key(key: &str) -> String {
    let mut key = key.trim();
    if key
        .get(..7)
        .is_some_and(|start| start.eq_ignore_ascii_case("bearer "))
    {
        key = key[7..].trim();
    }
    for quote in ['"', '\'', '`'] {
        if let Some(inner) = key
            .strip_prefix(quote)
            .and_then(|key| key.strip_suffix(quote))
        {
            key = inner;
        }
    }
    key.split_whitespace().collect()
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct ModelService {
    pub id: u64,
    pub name: String,
    pub base_url: String,
    pub model: String,
    pub known_models: Vec<String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub api_key: String,
    pub provider: Provider,
    pub protocol: ApiProtocol,
    pub enabled: bool,
    pub max_output_tokens: Option<u32>,
    pub context_window_tokens: u32,
    pub auto_context_window: bool,
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub model_contexts: super::model::ModelContexts,
    pub model_contexts_updated_at: u64,
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub reasoning: std::collections::BTreeMap<String, ReasoningEffort>,
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub reasoning_profiles: std::collections::BTreeMap<String, ReasoningProfile>,
    /// A JSON object merged into every request body sent to this service, such as
    /// `{"temperature": 0.7}`; kept as written.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub parameters: String,
    /// Headers sent with every request to this service, as a JSON object of strings,
    /// for gateways that ask for their own, such as `{"cf-aig-authorization": "…"}`;
    /// kept as written.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub headers: String,
    /// Models offered besides those the service lists, separated by commas or lines,
    /// such as Azure deployment names, a gateway's aliases, or any model of a service
    /// that lists none.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub custom_models: String,
}
impl ModelService {
    /// The models named in `custom_models`, each once.
    pub(crate) fn custom_model_names(&self) -> Vec<String> {
        let mut names: Vec<String> = Vec::new();
        for name in self.custom_models.split([',', '\n']).map(str::trim) {
            if !name.is_empty() && name.len() <= 256 && !names.iter().any(|n| n == name) {
                names.push(name.to_owned());
            }
        }
        names
    }

    /// The models the service listed, with the ones named by hand after them.
    pub(crate) fn with_custom_models(&self, mut models: Vec<String>) -> Vec<String> {
        for name in self.custom_model_names() {
            if !models.contains(&name) {
                models.push(name);
            }
        }
        models
    }

    /// The extra request headers, which replace any Janus would send under the same
    /// name, the API key's included.
    pub(crate) fn request_headers(&self) -> Result<reqwest::header::HeaderMap, String> {
        use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
        let mut headers = HeaderMap::new();
        if self.headers.trim().is_empty() {
            return Ok(headers);
        }
        let invalid = || -> String {
            t!(
                "请求头必须是一个值为字符串的 JSON 对象，例如 {\"X-Title\": \"Janus\"}",
                "Request headers must be a JSON object of strings, such as {\"X-Title\": \"Janus\"}"
            )
            .into()
        };
        let Ok(serde_json::Value::Object(fields)) = serde_json::from_str(&self.headers) else {
            return Err(invalid());
        };
        for (name, value) in fields {
            let value = value.as_str().ok_or_else(invalid)?;
            let name = name.trim();
            // These describe the connection and the body, which Janus sets itself.
            let reserved = ["host", "content-length", "transfer-encoding", "connection"];
            let header = HeaderName::from_bytes(name.as_bytes())
                .ok()
                .filter(|header| !reserved.contains(&header.as_str()))
                .ok_or_else(|| tf!("不能使用请求头 {name}", "The header {name} cannot be used"))?;
            let mut value = HeaderValue::from_str(value.trim()).map_err(|_| {
                tf!(
                    "请求头 {name} 的值无效",
                    "The value of header {name} is not valid"
                )
            })?;
            value.set_sensitive(true);
            headers.insert(header, value);
        }
        Ok(headers)
    }

    /// The request parameters as a JSON object, or nothing when none are set.
    pub(crate) fn request_parameters(
        &self,
    ) -> Result<Option<serde_json::Map<String, serde_json::Value>>, String> {
        if self.parameters.trim().is_empty() {
            return Ok(None);
        }
        match serde_json::from_str(&self.parameters) {
            Ok(serde_json::Value::Object(parameters)) => Ok(Some(parameters)),
            _ => Err(t!(
                "请求参数必须是一个 JSON 对象，例如 {\"temperature\": 0.7}",
                "Request parameters must be a JSON object, such as {\"temperature\": 0.7}"
            )
            .into()),
        }
    }
}
impl Default for ModelService {
    fn default() -> Self {
        Self {
            id: 1,
            name: t!("默认服务", "Default service").into(),
            base_url: String::new(),
            model: String::new(),
            known_models: Vec::new(),
            api_key: String::new(),
            provider: Provider::OpenAi,
            protocol: ApiProtocol::Auto,
            enabled: true,
            max_output_tokens: None,
            context_window_tokens: 32_768,
            auto_context_window: true,
            model_contexts: Default::default(),
            model_contexts_updated_at: 0,
            reasoning: Default::default(),
            reasoning_profiles: Default::default(),
            parameters: String::new(),
            headers: String::new(),
            custom_models: String::new(),
        }
    }
}

impl ModelService {
    pub(crate) fn detected_context(&self) -> Option<&super::model::ModelContext> {
        self.auto_context_window
            .then(|| self.model_contexts.get(&self.model))
            .flatten()
            .filter(|context| context.valid())
    }

    /// The model's context window: as the service or catalog gives it, or as set by the
    /// user, unless the service has named a shorter one since.
    pub(crate) fn context_window(&self) -> u32 {
        super::context::learned::window(self, self.assumed_window())
    }

    /// The window by what the service, the catalog and the settings say.
    pub(super) fn assumed_window(&self) -> u32 {
        self.detected_context()
            .map_or_else(|| self.fallback_window(), |context| context.window)
    }

    /// The window of a model the service and catalog say nothing about.
    pub(crate) fn fallback_window(&self) -> u32 {
        self.context_window_tokens.clamp(4096, 2_097_152)
    }

    /// How long a reply to ask for when no output limit is set: as long as the model
    /// writes, where the service or catalog says, within a quarter of its window and
    /// 64K, what DeepSeek gives a thinking model. Some services otherwise stop replies at
    /// a default of a few thousand tokens, or even 1024, cutting off a file being written
    /// in one tool call.
    pub(crate) fn default_output(&self) -> Option<u32> {
        if self.max_output_tokens.is_some() {
            return None;
        }
        let output = self.model_contexts.get(&self.model)?.output?;
        Some(output.min(self.context_window() / 4).min(64_000))
    }

    /// The service now comes from another provider: its official URL is filled in, and
    /// the key, headers and models of the old one are dropped, as they may hold its keys.
    pub(crate) fn provider_changed(&mut self, previous: Provider) {
        self.base_url = self.provider.base_url().into();
        self.api_key.clear();
        self.headers.clear();
        self.custom_models.clear();
        self.clear_models();
        self.protocol = ApiProtocol::Auto;
        if self.name == "默认服务"
            || self.name == "Default service"
            || self.name.starts_with("服务 ")
            || self.name.starts_with("Service ")
            || self.name == previous.label()
        {
            self.name = self.provider.label().into();
        }
    }

    pub(crate) fn clear_models(&mut self) {
        self.model.clear();
        self.known_models.clear();
        self.model_contexts.clear();
        self.reasoning_profiles.clear();
        self.model_contexts_updated_at = 0;
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct RequestSettings {
    pub connect_seconds: u64,
    pub response_seconds: u64,
    pub idle_seconds: u64,
    pub total_seconds: u64,
}
impl Default for RequestSettings {
    fn default() -> Self {
        Self {
            connect_seconds: 15,
            response_seconds: 60,
            idle_seconds: 180,
            total_seconds: 900,
        }
    }
}

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Settings {
    #[serde(flatten)]
    pub connection: ModelService,
    /// Inactive connections; switching swaps with connection rather than copying credentials.
    pub other_services: Vec<ModelService>,
    /// Conversation selection is independent of the service being edited.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub chat_model: String,
    pub preferences: Preferences,
    pub network: NetworkSettings,
    pub requests: RequestSettings,
    pub instructions: String,
    pub disabled_tool_groups: std::collections::BTreeSet<String>,
    pub mcp_servers: Vec<mcp::McpServer>,
    pub approval: Approval,
    /// Prompts kept for reuse, picked by typing `/` in the message field.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub prompts: Vec<SavedPrompt>,
}

/// A prompt kept for reuse. `{{input}}` in it stands for what is typed with it; without
/// one, what is typed follows the prompt.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct SavedPrompt {
    pub name: String,
    pub prompt: String,
}

impl SavedPrompt {
    /// The prompt as sent with a message, named as the list shows it.
    pub(crate) fn invocation(&self) -> crate::domain::CommandInvocation {
        let name = self.name.trim();
        crate::domain::CommandInvocation {
            id: format!("prompt:{name}"),
            name: name.to_owned(),
            prompt: self.prompt.clone(),
        }
    }
}

/// Which tool calls wait for the user's go-ahead before they run, from the fewest.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Approval {
    /// Commands run in the sandbox without asking.
    #[default]
    Never,
    /// Commands and MCP tools, which can reach beyond the workspace.
    Commands,
    /// Also every file the tools would write, move or delete.
    Changes,
}

impl Approval {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Never => t!(
                "不询问（命令在沙箱中运行）",
                "Never (commands run in the sandbox)"
            ),
            Self::Commands => t!("命令和 MCP 工具", "Commands and MCP tools"),
            Self::Changes => t!(
                "命令、MCP 工具和文件改动",
                "Commands, MCP tools and file changes"
            ),
        }
    }
}
impl Deref for Settings {
    type Target = ModelService;
    fn deref(&self) -> &Self::Target {
        &self.connection
    }
}
impl DerefMut for Settings {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.connection
    }
}
/// The tool groups a read-only chat goes without: those that change files, run commands
/// or call MCP servers.
pub(crate) const READ_ONLY_GROUPS: [&str; 6] = [
    "file-editor",
    "file-organizer",
    "file-delete",
    "terminal",
    "authoring",
    "mcp",
];

impl Settings {
    /// Adds what one chat asks for after the default instructions, so both reach the
    /// model as one set of instructions.
    pub(crate) fn add_chat_instructions(&mut self, chat: &str) {
        let chat = chat.trim();
        if chat.is_empty() {
            return;
        }
        let general = self.instructions.trim_end();
        self.instructions = if general.trim().is_empty() {
            chat.to_owned()
        } else {
            format!("{general}\n\nFor this chat:\n{chat}")
        };
    }
    /// Leave a workspace request only the tools that read and look things up, and tell
    /// the model so.
    pub(crate) fn make_read_only(&mut self) {
        for group in READ_ONLY_GROUPS {
            self.disabled_tool_groups.insert(group.into());
        }
        let note = "This chat is in read-only mode: the tools that change files, run \
                    commands or call MCP servers are off. Read, search and look things up, \
                    then describe the changes you would make instead of making them.";
        let general = self.instructions.trim_end();
        self.instructions = if general.trim().is_empty() {
            note.to_owned()
        } else {
            format!("{general}\n\n{note}")
        };
    }
    pub(crate) fn services(&self) -> impl Iterator<Item = &ModelService> {
        std::iter::once(&self.connection).chain(&self.other_services)
    }
    pub(crate) fn switch_service(&mut self, id: u64) -> bool {
        let Some(index) = self.other_services.iter().position(|s| s.id == id) else {
            return false;
        };
        std::mem::swap(&mut self.connection, &mut self.other_services[index]);
        true
    }
    pub(crate) fn add_service(&mut self) {
        let id = self
            .services()
            .map(|s| s.id)
            .max()
            .unwrap_or(0)
            .saturating_add(1);
        let next = ModelService {
            id,
            name: tf!("服务 {id}", "Service {id}"),
            ..Default::default()
        };
        self.other_services
            .push(std::mem::replace(&mut self.connection, next));
    }
    pub(crate) fn remove_service(&mut self) -> bool {
        if !self.can_remove_service() {
            return false;
        }
        self.connection = self
            .other_services
            .pop()
            .unwrap_or_else(|| self.empty_service());
        true
    }
    pub(crate) fn can_remove_service(&self) -> bool {
        !self.other_services.is_empty() || self.connection != self.empty_service()
    }
    fn empty_service(&self) -> ModelService {
        ModelService {
            id: self.id,
            ..Default::default()
        }
    }
    /// Gives services still named by default the default name in the interface
    /// language, after it changed.
    pub(crate) fn localize_default_names(&mut self) {
        for service in std::iter::once(&mut self.connection).chain(&mut self.other_services) {
            let id = service.id;
            if ["默认服务", "Default service"].contains(&service.name.as_str()) {
                service.name = t!("默认服务", "Default service").into();
            } else if [format!("服务 {id}"), format!("Service {id}")].contains(&service.name) {
                service.name = tf!("服务 {id}", "Service {id}");
            }
        }
    }

    pub(crate) fn normalize(&mut self) {
        for service in std::iter::once(&mut self.connection).chain(&mut self.other_services) {
            service.base_url = service.base_url.trim().trim_end_matches('/').to_owned();
            service.api_key = clean_key(&service.api_key);
            service.max_output_tokens = service
                .max_output_tokens
                .map(|tokens| tokens.clamp(1, 262_144));
            service.context_window_tokens = service.context_window_tokens.clamp(4096, 2_097_152);
            service.model_contexts.retain(|_, context| context.valid());
        }
        self.preferences.normalize();
        self.requests.connect_seconds = self.requests.connect_seconds.clamp(1, 120);
        self.requests.response_seconds = self.requests.response_seconds.clamp(1, 600);
        self.requests.idle_seconds = self.requests.idle_seconds.clamp(1, 1800);
        self.requests.total_seconds = self
            .requests
            .total_seconds
            .clamp(self.requests.idle_seconds, 7200);
    }
}

#[cfg(test)]
mod tests;
