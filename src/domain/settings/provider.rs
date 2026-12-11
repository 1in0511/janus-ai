use super::ApiProtocol;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Provider {
    #[default]
    OpenAi,
    Anthropic,
    Gemini,
    DeepSeek,
    Qwen,
    Moonshot,
    Zhipu,
    Zai,
    MiniMax,
    Doubao,
    Xai,
    Mistral,
    Groq,
    Together,
    OpenRouter,
    SiliconFlow,
    Ollama,
}

impl Provider {
    /// The providers offered in Settings. A compatible gateway uses the preset whose
    /// protocol it speaks, with its own address.
    pub(crate) const ALL: [Self; 17] = [
        Self::OpenAi,
        Self::Anthropic,
        Self::Gemini,
        Self::DeepSeek,
        Self::Qwen,
        Self::Moonshot,
        Self::Zhipu,
        Self::Zai,
        Self::MiniMax,
        Self::Doubao,
        Self::Xai,
        Self::Mistral,
        Self::Groq,
        Self::Together,
        Self::OpenRouter,
        Self::SiliconFlow,
        Self::Ollama,
    ];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::OpenAi => "OpenAI",
            Self::Anthropic => "Anthropic / Claude",
            Self::Gemini => "Google / Gemini",
            Self::DeepSeek => "DeepSeek",
            Self::Qwen => t!("通义千问 / 百炼", "Qwen / Model Studio"),
            Self::Moonshot => "Moonshot / Kimi",
            Self::Zhipu => t!("智谱 / GLM", "Zhipu / GLM"),
            Self::Zai => "Z.AI",
            Self::MiniMax => "MiniMax",
            Self::Doubao => t!("豆包 / 火山方舟", "Doubao / Volcano Ark"),
            Self::Xai => "xAI / Grok",
            Self::Mistral => "Mistral",
            Self::Groq => "Groq",
            Self::Together => "Together AI",
            Self::OpenRouter => "OpenRouter",
            Self::SiliconFlow => t!("硅基流动", "SiliconFlow"),
            Self::Ollama => "Ollama",
        }
    }

    pub(crate) fn base_url(self) -> &'static str {
        match self {
            Self::OpenAi => "https://api.openai.com/v1",
            Self::Anthropic => "https://api.anthropic.com/v1",
            Self::Gemini => "https://generativelanguage.googleapis.com/v1beta",
            Self::DeepSeek => "https://api.deepseek.com/v1",
            Self::Qwen => "https://dashscope.aliyuncs.com/compatible-mode/v1",
            Self::Moonshot => "https://api.moonshot.ai/v1",
            Self::Zhipu => "https://open.bigmodel.cn/api/paas/v4",
            Self::Zai => "https://api.z.ai/api/paas/v4",
            Self::MiniMax => "https://api.minimax.io/anthropic/v1",
            Self::Doubao => "https://ark.cn-beijing.volces.com/api/v3",
            Self::Xai => "https://api.x.ai/v1",
            Self::Mistral => "https://api.mistral.ai/v1",
            Self::Groq => "https://api.groq.com/openai/v1",
            Self::Together => "https://api.together.ai/v1",
            Self::OpenRouter => "https://openrouter.ai/api/v1",
            Self::SiliconFlow => "https://api.siliconflow.cn/v1",
            Self::Ollama => "http://127.0.0.1:11434/api",
        }
    }

    pub(crate) fn protocol(self) -> ApiProtocol {
        match self {
            Self::OpenAi | Self::Xai => ApiProtocol::Responses,
            Self::Anthropic | Self::MiniMax => ApiProtocol::Anthropic,
            Self::Gemini => ApiProtocol::Gemini,
            Self::Ollama => ApiProtocol::Ollama,
            _ => ApiProtocol::ChatCompletions,
        }
    }

    pub(crate) fn catalog(self) -> &'static [&'static str] {
        // These APIs do not document an authenticated model-list endpoint.
        match self {
            Self::MiniMax => &["MiniMax-M3.1-Flash", "MiniMax-M3"],
            Self::Zhipu | Self::Zai => &[
                "glm-5.3", "glm-5.2", "glm-5.1", "glm-5", "glm-4.7", "glm-4.6",
            ],
            _ => &[],
        }
    }
}
