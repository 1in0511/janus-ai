pub(crate) use crate::domain::settings::{ApiProtocol, Provider};
use crate::inference::native::reasoning::{ReasoningEffort, ReasoningProfile};
use serde::{Deserialize, Serialize};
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
    /// What to ask for where no limit is set and the service's own default may be short.
    pub default_output: Option<u32>,
    /// Set once the service asked for the thinking behind every answer handed back to it.
    pub wants_thinking: bool,
    pub reasoning: BTreeMap<String, ReasoningEffort>,
    pub reasoning_profiles: BTreeMap<String, ReasoningProfile>,
}
// Project only the active model and public options. Credentials belong to transport.
impl From<&crate::domain::settings::ModelService> for ModelService {
    fn from(source: &crate::domain::settings::ModelService) -> Self {
        Self {
            provider: source.provider,
            protocol: source.protocol,
            base_url: source.base_url.clone(),
            model: source.model.clone(),
            max_output_tokens: source.max_output_tokens,
            default_output: source.default_output(),
            wants_thinking: false,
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
    /// Moonshot's own service.
    pub(crate) fn moonshot(&self) -> bool {
        self.provider == Provider::Moonshot || self.base_url.contains("://api.moonshot.")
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
    let Some(version) = name.strip_prefix("gpt-") else {
        return false;
    };
    let number = version.split('-').next().unwrap_or(version);
    let (major, minor) = number.split_once('.').unwrap_or((number, "0"));
    let (Ok(major), Ok(minor)) = (major.parse::<u32>(), minor.parse::<u32>()) else {
        return false;
    };
    (major, minor) >= (5, 4) || major == 5 && pro
}

/// An address a service gives for Claude's format beside its own, as MiniMax's
/// `…/anthropic/v1`, or DeepSeek's and Kimi's `…/anthropic`, written for Claude's clients.
pub(crate) fn anthropic_address(base_url: &str) -> bool {
    let path = base_url.trim_end_matches('/');
    path.ends_with("/anthropic/v1") || path.ends_with("/anthropic")
}
