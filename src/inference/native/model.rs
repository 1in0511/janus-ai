pub(crate) use crate::domain::settings::{ApiProtocol, Provider};
use crate::inference::native::reasoning::{ReasoningEffort, ReasoningProfile};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Api {
    Chat,
    Responses,
    Anthropic,
    Gemini,
    Ollama,
}
#[derive(Clone, Default, Serialize)]
pub(crate) struct ModelService {
    pub provider: Provider,
    pub protocol: ApiProtocol,
    pub base_url: String,
    pub model: String,
    pub max_output_tokens: Option<u32>,
    /// A limit among the user's request parameters, which takes the place of any other once
    /// they are merged into a request.
    pub given_output: Option<u32>,
    /// What to ask for where no limit is set and the service's own default may be short.
    pub default_output: Option<u32>,
    /// How long a reply one of Anthropic's models may be asked for where no limit is set;
    /// none for the older ones, and once the service refused such a limit.
    pub most_output: Option<u32>,
    /// Set once the service refused the limit it was asked for where none is set.
    pub short_output: bool,
    /// The model's context window, and whether the service, the catalog or the user says how
    /// long it is, rather than Janus assuming one.
    #[serde(skip)]
    pub window: u32,
    #[serde(skip)]
    pub window_known: bool,
    /// Set once the service asked for the thinking behind every answer handed back to it.
    pub wants_thinking: bool,
    /// Set once the service refused to be asked for tool arguments as they are written.
    pub whole_arguments: bool,
    /// Set once the service refused the schema of a tool for what Moonshot's insists on.
    pub checks_schemas: bool,
    /// The thinking level the service takes, once it refused the one chosen. What can be
    /// chosen stays.
    pub taken_level: Option<ReasoningEffort>,
    pub reasoning: BTreeMap<String, ReasoningEffort>,
    pub reasoning_profiles: BTreeMap<String, ReasoningProfile>,
}
/// The window a model nothing is known of is given in Settings, unless the user set another.
const ASSUMED_WINDOW: u32 = 32_768;

// Project only the active model and public options. Credentials belong to transport.
impl From<&crate::domain::settings::ModelService> for ModelService {
    fn from(source: &crate::domain::settings::ModelService) -> Self {
        Self {
            provider: source.provider,
            protocol: source.protocol,
            base_url: source.base_url.clone(),
            model: source.model.clone(),
            max_output_tokens: source.max_output_tokens,
            given_output: source
                .request_parameters()
                .ok()
                .flatten()
                .and_then(|parameters| given_output(&parameters)),
            default_output: source.default_output(),
            most_output: source
                .max_output_tokens
                .is_none()
                .then(|| {
                    let listed = source.model_contexts.get(&source.model);
                    claude_output(&source.model, listed.and_then(|context| context.output))
                })
                .flatten(),
            short_output: false,
            window: source.context_window(),
            window_known: !source.auto_context_window
                || source.detected_context().is_some()
                || source.context_window() != ASSUMED_WINDOW,
            wants_thinking: false,
            whole_arguments: false,
            checks_schemas: false,
            taken_level: None,
            reasoning: source
                .reasoning
                .get_key_value(&source.model)
                .map(|(k, v)| (k.clone(), *v))
                .into_iter()
                .collect(),
            reasoning_profiles: source
                .reasoning_profiles
                .get_key_value(&source.model)
                .map(|(k, v)| (k.clone(), v.clone()))
                .into_iter()
                .collect(),
        }
    }
}
impl ModelService {
    /// The output limit the user set, in Settings or among the request parameters.
    pub(crate) fn limit(&self) -> Option<u32> {
        self.given_output.or(self.max_output_tokens)
    }
    /// The protocol to speak. One set in Settings wins. Otherwise a preset speaks its
    /// own, except OpenAI at an address other than OpenAI's: that is a compatible
    /// gateway, and `Auto` detects its protocol from the address and model as before.
    pub(crate) fn protocol(&self) -> ApiProtocol {
        match self.protocol {
            ApiProtocol::Auto if self.google_openai() => ApiProtocol::ChatCompletions,
            ApiProtocol::Auto if self.gateway() => ApiProtocol::Auto,
            ApiProtocol::Auto => self.provider.protocol(),
            pinned => pinned,
        }
    }
    /// An OpenAI-compatible service at an address other than OpenAI's own.
    pub(crate) fn gateway(&self) -> bool {
        self.provider == Provider::OpenAi && !self.official_openai()
    }
    /// Google's OpenAI-compatible address for Gemini, `…/v1beta/openai`, which most
    /// tools give: it speaks Chat Completions, not Gemini's own API at the same host.
    pub(crate) fn google_openai(&self) -> bool {
        reqwest::Url::parse(&self.base_url).is_ok_and(|url| {
            url.host_str() == Some("generativelanguage.googleapis.com")
                && url
                    .path_segments()
                    .is_some_and(|mut parts| parts.any(|part| part == "openai"))
        })
    }
    /// OpenAI itself, also at the address of one of its regions or of a private link to
    /// it, as `eu.api.openai.com`.
    pub(crate) fn official_openai(&self) -> bool {
        self.provider == Provider::OpenAi
            && reqwest::Url::parse(&self.base_url).is_ok_and(|url| {
                url.scheme() == "https"
                    && url.host_str().is_some_and(|host| {
                        host == "api.openai.com" || host.ends_with(".api.openai.com")
                    })
            })
    }
    /// Whether the model labels what it says as commentary on the way or as its final
    /// answer, and is to get earlier messages back with their labels, as OpenAI documents
    /// for its later models. Only OpenAI and Azure are known to take the label.
    pub(crate) fn labels_answers(&self) -> bool {
        let at_azure = || {
            reqwest::Url::parse(&self.base_url).is_ok_and(|url| url.host_str().is_some_and(azure))
        };
        (self.official_openai() || at_azure())
            && crate::inference::protocol::openai_version(&self.model).is_some_and(|version| {
                version >= (5, 4) || version == (5, 3) && self.names(&["codex"])
            })
    }
    /// Alibaba's DashScope, in any of its regions, which has controls of its own for the
    /// models it hosts.
    pub(crate) fn dashscope(&self) -> bool {
        self.provider == Provider::Qwen || self.base_url.contains("dashscope")
    }
    /// Whether the model is one of `names`, whatever surrounds them.
    pub(crate) fn names(&self, names: &[&str]) -> bool {
        let model = self.model.to_ascii_lowercase();
        names.iter().any(|name| model.contains(name))
    }
    /// Zhipu's own service, also as Z.ai.
    pub(crate) fn zhipu(&self) -> bool {
        matches!(self.provider, Provider::Zhipu | Provider::Zai)
            || ["bigmodel.cn", "://api.z.ai"]
                .iter()
                .any(|host| self.base_url.contains(host))
    }
    /// Moonshot's own service, also under the address of its coding plan.
    pub(crate) fn moonshot(&self) -> bool {
        self.provider == Provider::Moonshot
            || ["://api.moonshot.", "://api.kimi.com"]
                .iter()
                .any(|host| self.base_url.contains(host))
    }
    pub(crate) fn api(&self) -> Api {
        let protocol = self.protocol();
        match protocol {
            ApiProtocol::ChatCompletions => return Api::Chat,
            ApiProtocol::Responses => return Api::Responses,
            ApiProtocol::Anthropic => return Api::Anthropic,
            ApiProtocol::Gemini => return Api::Gemini,
            ApiProtocol::Ollama => return Api::Ollama,
            _ => {}
        }
        let host = reqwest::Url::parse(&self.base_url)
            .ok()
            .and_then(|u| u.host_str().map(str::to_owned))
            .unwrap_or_default();
        match host.as_str() {
            "api.anthropic.com" => Api::Anthropic,
            "generativelanguage.googleapis.com" => Api::Gemini,
            "api.openai.com" | "api.x.ai" => Api::Responses,
            _ if anthropic_address(&self.base_url) => Api::Anthropic,
            _ if self.base_url.trim_end_matches('/').ends_with("/api")
                && matches!(host.as_str(), "localhost" | "127.0.0.1" | "[::1]") =>
            {
                Api::Ollama
            }
            _ if self.model.to_ascii_lowercase().contains("codex") => Api::Responses,
            _ if azure(&host) && wants_responses(&self.model) => Api::Responses,
            _ => Api::Chat,
        }
    }
    pub(crate) fn policy(&self) -> Self {
        let mut service = self.clone();
        service.protocol = match self.api() {
            Api::Chat => ApiProtocol::ChatCompletions,
            Api::Responses => ApiProtocol::Responses,
            Api::Anthropic => ApiProtocol::Anthropic,
            Api::Gemini => ApiProtocol::Gemini,
            Api::Ollama => ApiProtocol::Ollama,
        };
        service
    }
}

/// The output limit among request parameters, by the names the formats have for it.
fn given_output(parameters: &serde_json::Map<String, Value>) -> Option<u32> {
    ["max_tokens", "max_completion_tokens", "max_output_tokens"]
        .iter()
        .find_map(|name| parameters.get(*name))
        .or_else(|| parameters.get("generationConfig")?.get("maxOutputTokens"))
        .and_then(Value::as_u64)
        .and_then(|tokens| u32::try_from(tokens).ok())
}

/// The longest reply one of Anthropic's models writes, by its version, within what the
/// service or catalog says of it. None for a model before 4.5: those refuse a limit that
/// together with the request exceeds their window, where later ones stop once it is full.
fn claude_output(model: &str, listed: Option<u32>) -> Option<u32> {
    let model = model.to_ascii_lowercase();
    let (_, name) = model.split_once("claude-")?;
    // Two numbers with a `-` or `.` between them, behind the name of the model's size or, as
    // they were named first, before it; a date after the version has more digits.
    let mut numbers = name
        .split(['-', '.', '@', ':', '['])
        .map(|part| part.parse::<u32>().ok().filter(|number| *number < 100))
        .skip_while(Option::is_none);
    let version = (numbers.next()??, numbers.next().flatten().unwrap_or(0));
    let most = match version {
        (4, 5) => 64_000,
        later if later > (4, 5) => 128_000,
        _ => return None,
    };
    Some(listed.map_or(most, |listed| listed.min(most)))
}

/// Azure's addresses for OpenAI's models.
fn azure(host: &str) -> bool {
    [
        ".openai.azure.com",
        ".services.ai.azure.com",
        ".cognitiveservices.azure.com",
    ]
    .iter()
    .any(|suffix| host.ends_with(suffix))
}

/// OpenAI's models that Chat Completions does not have, the pro ones, or refuses tools
/// while they think, which all the later ones are. Going by the name, which a deployment
/// at Azure usually shares with its model.
fn wants_responses(model: &str) -> bool {
    let model = model.to_ascii_lowercase();
    let name = model.rsplit('/').next().unwrap_or(&model);
    let pro = name.split('-').any(|part| part == "pro");
    if name.starts_with("o1-") || name.starts_with("o3-") {
        return pro;
    }
    crate::inference::protocol::openai_version(name)
        .is_some_and(|version| version >= (5, 4) || version.0 == 5 && pro)
}

/// An address a service gives for Claude's format beside its own, as MiniMax's
/// `…/anthropic/v1`, or DeepSeek's and Kimi's `…/anthropic`, written for Claude's clients.
pub(crate) fn anthropic_address(base_url: &str) -> bool {
    let path = base_url.trim_end_matches('/');
    path.ends_with("/anthropic/v1") || path.ends_with("/anthropic")
}
