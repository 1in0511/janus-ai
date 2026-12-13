use crate::domain::settings::Provider as ProviderKind;
pub(crate) fn catalog_id(
    service: &crate::inference::native::model::ModelService,
) -> Option<&'static str> {
    use ProviderKind::*;
    // A gateway serves whichever provider its address belongs to, if any.
    let kind = if service.gateway() {
        ProviderKind::ALL
            .into_iter()
            .find(|p| p.base_url() == service.base_url.trim_end_matches('/'))?
    } else {
        service.provider
    };
    Some(match kind {
        // Not in models.dev's catalog.
        Ollama | Qianfan => return None,
        OpenAi => "openai",
        Anthropic => "anthropic",
        Gemini => "google",
        DeepSeek => "deepseek",
        Qwen => "alibaba-cn",
        Moonshot => "moonshotai",
        Zhipu => "zhipuai",
        Zai => "zai",
        MiniMax => "minimax",
        Doubao => "volcengine",
        Xai => "xai",
        Mistral => "mistral",
        Groq => "groq",
        Tencent => "tencent-tokenhub",
        StepFun => "stepfun",
        Together => "togetherai",
        Fireworks => "fireworks-ai",
        Nvidia => "nvidia",
        OpenRouter => "openrouter",
        HuggingFace => "huggingface",
        SiliconFlow => "siliconflow-cn",
        ModelScope => "modelscope",
    })
}
