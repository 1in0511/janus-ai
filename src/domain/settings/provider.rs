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
    Tencent,
    Qianfan,
    StepFun,
    Xai,
    Mistral,
    Groq,
    Together,
    Fireworks,
    Nvidia,
    OpenRouter,
    HuggingFace,
    SiliconFlow,
    ModelScope,
    Ollama,
}

impl Provider {
    /// The providers offered in Settings. A compatible gateway uses the preset whose
    /// protocol it speaks, with its own address.
    pub(crate) const ALL: [Self; 24] = [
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
        Self::Tencent,
        Self::Qianfan,
        Self::StepFun,
        Self::Xai,
        Self::Mistral,
        Self::Groq,
        Self::Together,
        Self::Fireworks,
        Self::Nvidia,
        Self::OpenRouter,
        Self::HuggingFace,
        Self::SiliconFlow,
        Self::ModelScope,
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
            Self::Tencent => t!("腾讯云 TokenHub / 混元", "Tencent TokenHub / Hunyuan"),
            Self::Qianfan => t!("百度千帆 / 文心", "Baidu Qianfan / ERNIE"),
            Self::StepFun => t!("阶跃星辰", "StepFun"),
            Self::Together => "Together AI",
            Self::Fireworks => "Fireworks AI",
            Self::Nvidia => "NVIDIA NIM",
            Self::OpenRouter => "OpenRouter",
            Self::HuggingFace => "Hugging Face",
            Self::SiliconFlow => t!("硅基流动", "SiliconFlow"),
            Self::ModelScope => t!("魔搭 ModelScope", "ModelScope"),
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
            Self::Tencent => "https://tokenhub.tencentmaas.com/v1",
            Self::Qianfan => "https://qianfan.baidubce.com/v2",
            Self::StepFun => "https://api.stepfun.com/v1",
            Self::Fireworks => "https://api.fireworks.ai/inference/v1",
            Self::Nvidia => "https://integrate.api.nvidia.com/v1",
            Self::OpenRouter => "https://openrouter.ai/api/v1",
            Self::HuggingFace => "https://router.huggingface.co/v1",
            Self::SiliconFlow => "https://api.siliconflow.cn/v1",
            Self::ModelScope => "https://api-inference.modelscope.cn/v1",
            Self::Ollama => "http://127.0.0.1:11434/api",
        }
    }

    /// The usual address of the same service in its other region, for providers whose
    /// accounts and API keys in mainland China and elsewhere are kept apart: a key from
    /// one is refused at the other's address. Zhipu and Z.ai are one such pair, with the
    /// same API under two presets, and Doubao's international side is BytePlus ModelArk.
    pub(crate) fn other_region(self) -> Option<&'static str> {
        Some(match self {
            Self::Qwen => "https://dashscope-intl.aliyuncs.com/compatible-mode/v1",
            Self::Moonshot => "https://api.moonshot.cn/v1",
            Self::MiniMax => "https://api.minimaxi.com/anthropic/v1",
            Self::SiliconFlow => "https://api.siliconflow.com/v1",
            Self::StepFun => "https://api.stepfun.ai/v1",
            Self::Zhipu => Self::Zai.base_url(),
            Self::Zai => Self::Zhipu.base_url(),
            Self::Doubao => "https://ark.ap-southeast.bytepluses.com/api/v3",
            _ => return None,
        })
    }

    /// The environment variables the provider's own SDKs and tools read an API key
    /// from, the usual one first; none for local services.
    pub(crate) fn key_variables(self) -> &'static [&'static str] {
        match self {
            Self::OpenAi => &["OPENAI_API_KEY"],
            Self::Anthropic => &["ANTHROPIC_API_KEY"],
            Self::Gemini => &["GEMINI_API_KEY", "GOOGLE_API_KEY"],
            Self::DeepSeek => &["DEEPSEEK_API_KEY"],
            Self::Qwen => &["DASHSCOPE_API_KEY"],
            Self::Moonshot => &["MOONSHOT_API_KEY"],
            Self::Zhipu => &["ZHIPUAI_API_KEY"],
            Self::Zai => &["ZAI_API_KEY"],
            Self::MiniMax => &["MINIMAX_API_KEY"],
            Self::Doubao => &["ARK_API_KEY"],
            Self::Xai => &["XAI_API_KEY"],
            Self::Mistral => &["MISTRAL_API_KEY"],
            Self::Groq => &["GROQ_API_KEY"],
            Self::Together => &["TOGETHER_API_KEY"],
            Self::Tencent => &["TENCENT_TOKENHUB_API_KEY"],
            Self::Qianfan => &["QIANFAN_API_KEY"],
            Self::StepFun => &["STEPFUN_API_KEY"],
            Self::Fireworks => &["FIREWORKS_API_KEY"],
            Self::Nvidia => &["NVIDIA_API_KEY"],
            Self::OpenRouter => &["OPENROUTER_API_KEY"],
            Self::HuggingFace => &["HF_TOKEN"],
            Self::SiliconFlow => &["SILICONFLOW_API_KEY"],
            Self::ModelScope => &["MODELSCOPE_API_KEY"],
            Self::Ollama => &[],
        }
    }

    /// Where an account at the provider gets an API key; none for local services.
    pub(crate) fn key_page(self) -> Option<&'static str> {
        Some(match self {
            Self::OpenAi => "https://platform.openai.com/api-keys",
            Self::Anthropic => "https://platform.claude.com/settings/keys",
            Self::Gemini => "https://aistudio.google.com/apikey",
            Self::DeepSeek => "https://platform.deepseek.com/api_keys",
            Self::Qwen => "https://bailian.console.aliyun.com/?tab=model#/api-key",
            Self::Moonshot => "https://platform.kimi.ai/console/api-keys",
            Self::Zhipu => "https://bigmodel.cn/usercenter/proj-mgmt/apikeys",
            Self::Zai => "https://z.ai/manage-apikey/apikey-list",
            Self::MiniMax => {
                "https://www.minimax.io/platform/user-center/basic-information/interface-key"
            }
            Self::Doubao => "https://console.volcengine.com/ark/region:ark+cn-beijing/apiKey",
            Self::Xai => "https://console.x.ai/",
            Self::Mistral => "https://console.mistral.ai/api-keys",
            Self::Groq => "https://console.groq.com/keys",
            Self::Together => "https://api.together.ai/settings/api-keys",
            Self::Tencent => "https://console.cloud.tencent.com/tokenhub/apikey",
            Self::Qianfan => "https://console.bce.baidu.com/iam/#/iam/apikey/list",
            Self::StepFun => "https://platform.stepfun.com/interface-key",
            Self::Fireworks => "https://app.fireworks.ai/settings/users/api-keys",
            Self::Nvidia => "https://build.nvidia.com/settings/api-keys",
            Self::OpenRouter => "https://openrouter.ai/settings/keys",
            Self::HuggingFace => "https://huggingface.co/settings/tokens",
            Self::SiliconFlow => "https://cloud.siliconflow.cn/account/ak",
            Self::ModelScope => "https://modelscope.cn/my/myaccesstoken",
            Self::Ollama => return None,
        })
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

/// A model server that may be running on this computer, which a first start without a
/// model service looks for and offers to use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LocalServer {
    Ollama,
    LmStudio,
    /// llama.cpp's own server, `llama-server`.
    LlamaCpp,
    Vllm,
    SgLang,
}

impl LocalServer {
    /// In the order they are looked for.
    pub(crate) const ALL: [Self; 5] = [
        Self::Ollama,
        Self::LmStudio,
        Self::LlamaCpp,
        Self::Vllm,
        Self::SgLang,
    ];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Ollama => "Ollama",
            Self::LmStudio => "LM Studio",
            Self::LlamaCpp => "llama.cpp",
            Self::Vllm => "vLLM",
            Self::SgLang => "SGLang",
        }
    }

    /// The preset it is set up with: all but Ollama speak OpenAI's API.
    pub(crate) fn provider(self) -> Provider {
        match self {
            Self::Ollama => Provider::Ollama,
            _ => Provider::OpenAi,
        }
    }

    /// Its usual local address.
    pub(crate) fn base_url(self) -> &'static str {
        match self {
            Self::Ollama => Provider::Ollama.base_url(),
            Self::LmStudio => "http://localhost:1234/v1",
            Self::LlamaCpp => "http://localhost:8080/v1",
            Self::Vllm => "http://localhost:8000/v1",
            Self::SgLang => "http://localhost:30000/v1",
        }
    }

    /// All but Ollama are spoken to through Chat Completions, which every version of
    /// them has.
    pub(crate) fn protocol(self) -> ApiProtocol {
        match self {
            Self::Ollama => ApiProtocol::Auto,
            _ => ApiProtocol::ChatCompletions,
        }
    }

    /// Whether a model list whose models all name `owner` as theirs is this server's.
    /// llama.cpp, vLLM and SGLang listen on ports many other programs use, 8080 and
    /// 8000 above all, so only a list that names them is taken for them.
    pub(crate) fn serves(self, owner: Option<&str>) -> bool {
        match self {
            Self::Ollama | Self::LmStudio => true,
            Self::LlamaCpp => owner == Some("llamacpp"),
            Self::Vllm => owner == Some("vllm"),
            Self::SgLang => owner == Some("sglang"),
        }
    }
}
