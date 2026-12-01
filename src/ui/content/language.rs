use std::path::Path;

pub(super) fn language_for_path(path: &str) -> String {
    normalize_language(
        Path::new(path)
            .extension()
            .and_then(|extension| extension.to_str())
            .unwrap_or(""),
    )
}

pub(super) fn normalize_language(language: &str) -> String {
    match language.to_ascii_lowercase().as_str() {
        "rs" => "rust",
        "py" => "python",
        "js" | "mjs" | "cjs" | "jsx" => "javascript",
        "ts" | "tsx" => "typescript",
        "htm" => "html",
        "svg" => "svg",
        "sh" | "zsh" => "bash",
        "yml" => "yaml",
        "md" => "markdown",
        "c++" => "cpp",
        "patch" => "diff",
        "" | "text" | "plaintext" => "text",
        other => return other.to_owned(),
    }
    .into()
}

pub(super) fn markup_language(code: &str) -> Option<&'static str> {
    let code = code
        .trim_start()
        .trim_start_matches('\u{feff}')
        .to_ascii_lowercase();
    if code.starts_with("<svg") || (code.starts_with("<?xml") && code.contains("<svg")) {
        Some("svg")
    } else if [
        "<!doctype html",
        "<html",
        "<head",
        "<body",
        "<div",
        "<main",
        "<section",
        "<button",
        "<canvas",
        "<style",
        "<script",
        "<h1",
        "<h2",
        "<h3",
        "<span",
        "<p>",
        "<p ",
        "<form",
        "<input",
        "<table",
        "<ul",
        "<ol",
        "<article",
        "<header",
        "<footer",
    ]
    .iter()
    .any(|tag| code.starts_with(tag))
    {
        Some("html")
    } else {
        None
    }
}
