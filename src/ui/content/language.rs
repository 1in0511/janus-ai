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

/// The file extension code in `language` is saved with: the language's own where it is
/// a plain word, and `txt` for text or anything else.
pub(super) fn extension(language: &str) -> &str {
    match language {
        "rust" => "rs",
        "python" | "python3" => "py",
        "javascript" | "node" => "js",
        "typescript" => "ts",
        "bash" | "shell" | "sh" | "zsh" | "console" | "shellscript" | "shell-session" => "sh",
        "markdown" => "md",
        "csharp" | "c#" => "cs",
        "cpp" => "cpp",
        "objective-c" | "objectivec" | "objc" => "m",
        "golang" => "go",
        "ruby" => "rb",
        "haskell" => "hs",
        "perl" => "pl",
        "latex" => "tex",
        "erlang" => "erl",
        "clojure" => "clj",
        "ocaml" => "ml",
        "kotlin" => "kt",
        "powershell" | "pwsh" => "ps1",
        "batch" | "cmd" => "bat",
        "yaml" => "yaml",
        "mermaid" => "mmd",
        "text" | "" => "txt",
        other
            if other.len() <= 12
                && other
                    .chars()
                    .all(|character| character.is_ascii_alphanumeric()) =>
        {
            other
        }
        _ => "txt",
    }
}

/// The name syntect knows a language by. egui_extras matches a syntax only by
/// its exact name ("Rust") or a file extension ("rs"), so the names shown on
/// code blocks ("rust") need translating.
pub(super) fn syntax_token(language: &str) -> &str {
    match language {
        "rust" => "rs",
        "python" | "python3" => "py",
        // syntect ships no TypeScript syntax; JavaScript's covers most of it.
        "javascript" | "typescript" | "node" => "js",
        "bash" | "shell" | "console" | "shellscript" | "shell-session" => "sh",
        "markdown" => "md",
        "csharp" | "c#" => "cs",
        "objective-c" | "objectivec" | "objc" => "m",
        "golang" => "go",
        "ruby" => "rb",
        "haskell" => "hs",
        "perl" => "pl",
        "latex" => "tex",
        "erlang" => "erl",
        "clojure" => "clj",
        "ocaml" => "ml",
        "batch" | "cmd" => "bat",
        "jsonc" => "json",
        "svg" => "xml",
        other => other,
    }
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
