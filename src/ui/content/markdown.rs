use super::{
    code_block::code,
    language::{language_for_path, markup_language},
    preview::PreviewRequest,
    streaming::Stream,
};
use eframe::egui;
use pulldown_cmark::{Event, Options, Parser, Tag};

/// The Markdown that replies use: tables, footnotes, strikethrough, task lists, math and
/// GitHub's note blocks. Not smart punctuation, which turns `--release` into a dash and
/// quotes in commands into curly ones; not metadata blocks, which take a section between
/// two `---` rules for YAML and hide it; nor heading attributes, which take `{1, 2, 3}` at
/// the end of a heading; nor `~sub~` and `^sup^`, which take "~5 to ~10" apart; nor
/// definition lists, which models hardly write and which pulldown-cmark panics on in a
/// quote, as in `> Term` then `> : Definition`, closing the window on every start that
/// shows the chat.
pub(crate) fn options() -> Options {
    Options::ENABLE_TABLES
        | Options::ENABLE_FOOTNOTES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_MATH
        | Options::ENABLE_GFM
}

/// HTML in a reply as it reads: `<br>` as a line break, as tables often have it;
/// comments and the formatting tags models use, such as `<sup>`, `<kbd>` or `<span>`,
/// left out; anything else shown as written.
pub(super) fn html(text: &str) -> String {
    static TAG: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(
            r"(?is)<!--.*?-->|<(/?)([a-z][a-z0-9]*)\b(?:[^<>\x22']|\x22[^\x22]*\x22|'[^']*')*?/?>",
        )
        .expect("valid pattern")
    });
    const FORMATTING: [&str; 17] = [
        "b", "i", "u", "s", "em", "strong", "sup", "sub", "kbd", "mark", "span", "small", "big",
        "font", "center", "ins", "del",
    ];
    TAG.replace_all(text, |found: &regex::Captures| {
        let Some(name) = found.get(2) else {
            return String::new();
        };
        let name = name.as_str().to_ascii_lowercase();
        if name == "br" {
            "\n".into()
        } else if FORMATTING.contains(&name.as_str()) {
            String::new()
        } else {
            found[0].to_owned()
        }
    })
    .into_owned()
}

/// Whether `markdown` holds a fenced block of code. Indented lines after a blank one,
/// as in a page's stylesheet or a script's function, are code of the page or script
/// itself, not a block Markdown was written with.
pub(super) fn has_code(markdown: &str) -> bool {
    Parser::new_ext(markdown, options()).any(|event| {
        matches!(
            event,
            Event::Start(Tag::CodeBlock(pulldown_cmark::CodeBlockKind::Fenced(_)))
        )
    })
}

/// The text a reply shows, as the find bar looks for it: without Markdown's marks, link
/// addresses or fences, one line per block, so what it counts is what it marks.
pub(crate) fn shown_text(text: &str) -> std::borrow::Cow<'_, str> {
    if shown_as_code(text) {
        return text.into();
    }
    super::prose::shown_text(text).into()
}

/// Whether a reply is shown as one block of code, as a JSON document or a page of
/// markup is, rather than read as Markdown.
pub(super) fn shown_as_code(text: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(text)
        .is_ok_and(|value| value.is_object() || value.is_array())
        || markup_language(text).is_some_and(|_| !has_code(text))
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
