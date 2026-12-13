use crate::domain::settings::Provider;
use eframe::egui::{
    self, Rect,
    load::{SizedTexture, TexturePoll},
};

/// The logos, built in so they show at once and with no network: LobeHub Icons
/// (`@lobehub/icons-static-svg` 1.102.0, MIT, see `assets/licenses`), the color
/// version where there is one.
macro_rules! logos {
    ($($name:literal),* $(,)?) => {
        &[$((
            $name,
            concat!("bytes://model-icon/", $name, ".svg"),
            include_bytes!(concat!("../../../assets/model-icons/", $name, ".svg")),
        )),*]
    };
}
const LOGOS: &[(&str, &str, &[u8])] = logos![
    "claude",
    "cohere",
    "deepseek",
    "doubao",
    "fireworks",
    "gemini",
    "gemma",
    "grok",
    "groq",
    "huggingface",
    "hunyuan",
    "internlm",
    "kimi",
    "meta",
    "microsoft",
    "minimax",
    "mistral",
    "modelscope",
    "nvidia",
    "ollama",
    "openai",
    "openrouter",
    "qwen",
    "siliconcloud",
    "stepfun",
    "together",
    "wenxin",
    "yi",
    "zai",
    "zhipu",
];

/// Brands whose logo has one color, drawn as `currentColor` (black).
const SINGLE_COLOR: [&str; 5] = ["openai", "grok", "groq", "zai", "ollama"];

impl Provider {
    /// The brand of the logo shown for it.
    fn logo(self) -> &'static str {
        match self {
            Self::OpenAi => "openai",
            Self::Anthropic => "claude",
            Self::Gemini => "gemini",
            Self::DeepSeek => "deepseek",
            Self::Qwen => "qwen",
            Self::Moonshot => "kimi",
            Self::Zhipu => "zhipu",
            Self::Zai => "zai",
            Self::MiniMax => "minimax",
            Self::Doubao => "doubao",
            Self::Xai => "grok",
            Self::Mistral => "mistral",
            Self::Groq => "groq",
            Self::Tencent => "hunyuan",
            Self::Qianfan => "wenxin",
            Self::StepFun => "stepfun",
            Self::Together => "together",
            Self::Fireworks => "fireworks",
            Self::Nvidia => "nvidia",
            Self::OpenRouter => "openrouter",
            Self::HuggingFace => "huggingface",
            Self::SiliconFlow => "siliconcloud",
            Self::ModelScope => "modelscope",
            Self::Ollama => "ollama",
        }
    }
}

/// Model names, by their start, and the brand whose logo they show.
const FAMILIES: &[(&str, &[&str])] = &[
    (
        "openai",
        &["gpt", "chatgpt", "codex", "o1", "o3", "o4", "openai"],
    ),
    ("claude", &["claude", "anthropic"]),
    ("deepseek", &["deepseek"]),
    ("gemini", &["gemini", "google"]),
    ("qwen", &["qwen", "qwq", "qvq"]),
    ("meta", &["llama", "codellama", "meta"]),
    (
        "mistral",
        &[
            "mistral",
            "mixtral",
            "codestral",
            "devstral",
            "magistral",
            "pixtral",
            "ministral",
            "voxtral",
        ],
    ),
    ("grok", &["grok", "xai", "x-ai"]),
    ("zhipu", &["glm", "chatglm", "zhipu", "z-ai"]),
    ("kimi", &["kimi", "moonshot"]),
    ("doubao", &["doubao", "seed", "bytedance"]),
    ("cohere", &["command", "aya", "cohere"]),
    ("gemma", &["gemma"]),
    ("microsoft", &["phi", "microsoft"]),
    ("minimax", &["minimax"]),
    ("stepfun", &["step", "stepfun"]),
    ("wenxin", &["ernie", "wenxin", "baidu"]),
    ("hunyuan", &["hunyuan", "tencent"]),
    ("nvidia", &["nemotron", "nvidia"]),
    ("internlm", &["internlm"]),
    ("yi", &["yi", "01-ai"]),
];

fn brand(model: &str) -> Option<&'static str> {
    let normalized = model.trim().to_ascii_lowercase();
    // Prefer the model family over its host, including nested provider namespaces.
    normalized.rsplit('/').find_map(|part| {
        FAMILIES.iter().find_map(|(icon, prefixes)| {
            prefixes
                .iter()
                .any(|prefix| {
                    part.strip_prefix(prefix).is_some_and(|suffix| {
                        suffix.is_empty()
                            || suffix
                                .starts_with(|c: char| c.is_ascii_digit() || "-_.: ".contains(c))
                    })
                })
                .then_some(*icon)
        })
    })
}

/// The address of the logo for `model`, if it has one.
#[cfg(test)]
fn icon_uri(model: &str) -> Option<&'static str> {
    let brand = brand(model)?;
    LOGOS
        .iter()
        .find(|(name, ..)| *name == brand)
        .map(|(_, uri, _)| *uri)
}

pub(crate) enum ModelIcon {
    Hidden,
    Loading,
    Ready(SizedTexture, egui::Color32),
}

impl ModelIcon {
    pub(crate) fn load(context: &egui::Context, model: &str, size: f32) -> Self {
        Self::load_brand(context, brand(model), size)
    }

    pub(crate) fn load_provider(context: &egui::Context, provider: Provider, size: f32) -> Self {
        Self::load_brand(context, Some(provider.logo()), size)
    }

    fn load_brand(context: &egui::Context, brand: Option<&str>, size: f32) -> Self {
        let Some(&(name, uri, svg)) =
            brand.and_then(|brand| LOGOS.iter().find(|(name, ..)| *name == brand))
        else {
            return Self::Hidden;
        };
        let size = egui::Vec2::splat(size);
        let mut tint = egui::Color32::WHITE;
        // A black logo would vanish on a dark background: it is redrawn in white and
        // tinted to the text color.
        let uri = if context.theme() == egui::Theme::Dark && SINGLE_COLOR.contains(&name) {
            tint = crate::ui::theme::palette(context).text;
            let tinted = format!("bytes://tintable/{name}.svg");
            if context.try_load_bytes(&tinted).is_err() {
                let white = String::from_utf8_lossy(svg).replace("currentColor", "#ffffff");
                context.include_bytes(tinted.clone(), white.into_bytes());
            }
            tinted
        } else {
            // Kept once; a later call finds it there.
            context.include_bytes(uri, svg);
            uri.to_owned()
        };
        match egui::Image::new(uri)
            .fit_to_exact_size(size)
            .load_for_size(context, size)
        {
            Ok(TexturePoll::Ready { texture }) => Self::Ready(texture, tint),
            Ok(TexturePoll::Pending { .. }) => Self::Loading,
            Err(_) => Self::Hidden,
        }
    }

    pub(crate) fn is_visible(&self) -> bool {
        !matches!(self, Self::Hidden)
    }

    pub(crate) fn paint(&self, ui: &egui::Ui, rect: Rect) {
        if !ui.is_rect_visible(rect) {
            return;
        }
        match self {
            Self::Ready(texture, tint) => egui::Image::from_texture(*texture)
                .tint(*tint)
                .paint_at(ui, rect),
            Self::Loading => egui::Spinner::new()
                .color(ui.visuals().weak_text_color())
                .paint_at(ui, rect),
            Self::Hidden => {}
        }
    }
}

#[cfg(test)]
mod tests;
