use super::{
    code_block::code,
    language::{language_for_path, markup_language},
    preview::PreviewRequest,
    streaming::Stream,
};
use eframe::egui;
use pulldown_cmark::{Event, Options, Parser, Tag};

pub(super) fn has_code(markdown: &str) -> bool {
    Parser::new_ext(markdown, Options::all())
        .any(|event| matches!(event, Event::Start(Tag::CodeBlock(_))))
}

pub(crate) fn message(ui: &mut egui::Ui, text: &str, preview: &mut Option<PreviewRequest>) {
    render(ui, text, preview, None);
}

pub(crate) fn streaming_message(
    ui: &mut egui::Ui,
    text: &str,
    animate: bool,
    preview: &mut Option<PreviewRequest>,
) -> (Option<egui::Rect>, f64) {
    let end = std::cell::Cell::new(None);
    let settles_at = std::cell::Cell::new(0.);
    render(
        ui,
        text,
        preview,
        Some(Stream {
            animate,
            end: &end,
            settles_at: &settles_at,
        }),
    );
    (end.get(), settles_at.get())
}

fn render(
    ui: &mut egui::Ui,
    text: &str,
    preview: &mut Option<PreviewRequest>,
    stream: Option<Stream<'_>>,
) {
    if serde_json::from_str::<serde_json::Value>(text)
        .is_ok_and(|value| value.is_object() || value.is_array())
    {
        code(ui, text, "json", None, preview);
        if let Some(stream) = stream {
            stream.block_tail(ui.min_rect());
        }
        return;
    }
    if let Some(language) = markup_language(text).filter(|_| !has_code(text)) {
        let response = ui.scope(|ui| code(ui, text, language, None, preview));
        if let Some(stream) = stream {
            stream.block_tail(response.response.rect);
        }
    } else {
        ui.push_id(("prose-block", 0usize), |ui| {
            super::prose::show_streamed(ui, text, stream, preview);
        });
    }
}

pub(super) fn embedded(
    ui: &mut egui::Ui,
    text: &str,
    path: Option<&str>,
    preview: &mut Option<PreviewRequest>,
) {
    let language = path.map(language_for_path).unwrap_or_default();
    if language == "markdown" || ((language.is_empty() || language == "text") && has_code(text)) {
        message(ui, text, preview);
    } else {
        let language = if language.is_empty() || language == "text" {
            markup_language(text).unwrap_or("text")
        } else {
            &language
        };
        code(ui, text, language, path, preview);
    }
}
