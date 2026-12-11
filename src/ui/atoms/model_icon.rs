use crate::domain::settings::Provider;
use eframe::egui::{
    self, Rect,
    load::{SizedTexture, TexturePoll},
};

const CDN: &str = "https://cdn.jsdelivr.net/npm/@lobehub/icons-static-svg@1.102.0/icons";

/// Brands whose logo has one color, drawn as `currentColor` (black).
const SINGLE_COLOR: [&str; 5] = ["openai", "grok", "groq", "zai", "ollama"];

pub(super) fn brand_icon_url(brand: &str) -> String {
    let variant = if SINGLE_COLOR.contains(&brand) {
        ""
    } else {
        "-color"
    };
    format!("{CDN}/{brand}{variant}.svg")
}

/// A single-color logo redrawn in white, so it can be tinted to the text color.
fn tintable(context: &egui::Context, uri: &str) -> Result<Option<String>, ()> {
    let Some(name) = uri
        .strip_prefix(CDN)
        .and_then(|name| name.strip_prefix('/'))
        .filter(|name| SINGLE_COLOR.contains(&name.trim_end_matches(".svg")))
    else {
        return Ok(None);
    };
    let tinted = format!("bytes://tintable/{name}");
    if context.try_load_bytes(&tinted).is_ok() {
        return Ok(Some(tinted));
    }
    match context.try_load_bytes(uri) {
        Ok(egui::load::BytesPoll::Ready { bytes, .. }) => {
            let svg = String::from_utf8_lossy(&bytes).replace("currentColor", "#ffffff");
            context.include_bytes(tinted.clone(), svg.into_bytes());
            Ok(Some(tinted))
        }
        Ok(egui::load::BytesPoll::Pending { .. }) => Err(()),
        Err(_) => Ok(None),
    }
}

impl Provider {
    pub(crate) fn icon_url(self) -> Option<String> {
        let brand = match self {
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
            Self::Together => "together",
            Self::OpenRouter => "openrouter",
            Self::SiliconFlow => "siliconcloud",
            Self::Ollama => "ollama",
        };
        Some(brand_icon_url(brand))
    }
}

fn brand(model: &str) -> Option<&'static str> {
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
        ("internlm", &["internlm"]),
        ("yi", &["yi", "01-ai"]),
    ];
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

fn icon_uri(model: &str) -> Option<String> {
    brand(model).map(brand_icon_url)
}

pub(crate) enum ModelIcon {
    Hidden,
    Loading,
    Ready(SizedTexture, egui::Color32),
}

impl ModelIcon {
    pub(crate) fn load(context: &egui::Context, model: &str, size: f32) -> Self {
        Self::load_uri(context, icon_uri(model), size)
    }

    pub(crate) fn load_provider(context: &egui::Context, provider: Provider, size: f32) -> Self {
        Self::load_uri(context, provider.icon_url(), size)
    }

    fn load_uri(context: &egui::Context, uri: Option<String>, size: f32) -> Self {
        let Some(uri) = uri else {
            return Self::Hidden;
        };
        let size = egui::Vec2::splat(size);
        let mut tint = egui::Color32::WHITE;
        let mut uri = uri;
        // A black logo would vanish on a dark background; draw it in the text color.
        if context.theme() == egui::Theme::Dark {
            match tintable(context, &uri) {
                Ok(Some(tinted)) => {
                    uri = tinted;
                    tint = crate::ui::theme::palette(context).text;
                }
                Ok(None) => {}
                Err(()) => return Self::Loading,
            }
        }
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
