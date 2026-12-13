//! Replies are whatever a model writes: odd Markdown is drawn, finished and while it
//! streams in, without a panic.
use super::*;

const PIECES: &[&str] = &[
    "# ",
    "## ",
    "###### ",
    "- ",
    "* ",
    "1. ",
    "99999999999. ",
    "> ",
    ">> ",
    "```",
    "```rust\n",
    "```diff\n- a\n+ b\n",
    "```mermaid\ngraph TD\nA-->B\n",
    "```html\n<p>x</p>\n",
    "~~~",
    "`",
    "``",
    "**",
    "*",
    "_",
    "__",
    "~~",
    "$",
    "$$",
    "\\(",
    "\\)",
    "\\[",
    "\\]",
    "<details>",
    "<details open>",
    "<summary>",
    "</summary>",
    "</details>",
    "|",
    "| --- |",
    ":---:",
    "| a | b |\n|---|---|\n| 1 | 2 |\n",
    "|---|",
    "[",
    "]",
    "(",
    ")",
    "![",
    "![a](",
    "http://example.com/图",
    "https://a.b/c?d=e&f",
    "<https://x.y>",
    "[^1]",
    "[^1]: ",
    "[^长]: ",
    "- [ ] ",
    "- [x] ",
    "\n",
    "\n\n",
    "\n\n\n",
    "  ",
    "\t",
    "中文",
    "日本語の",
    "한국어",
    "😀",
    "👨‍👩‍👧",
    "🇨🇳",
    "é",
    "\u{301}",
    "\u{200b}",
    "\u{200d}",
    "\r\n",
    "\r",
    "<br>",
    "<",
    ">",
    "&amp;",
    "&#x1F600;",
    "&#0;",
    "&",
    "\\",
    "\\frac{a}{b}",
    "\\begin{matrix}",
    "\\end{matrix}",
    "\\begin{aligned}",
    "\\\\",
    "{",
    "}",
    "^",
    "_",
    "---",
    "***",
    "<!--",
    "-->",
    "<sup>",
    "</sup>",
    "<kbd>",
    "<b>",
    "</b>",
    "<span style=\"color:red\">",
    "</span>",
    "    code",
    "\u{feff}",
    "\u{fffd}",
    "ﬁ",
    "ǅ",
    "\u{202e}",
    "x",
    "word ",
    "1",
    "$1",
    "100$",
    "\\$",
    "a\\",
    "=",
    "Setext\n===",
    "Two\n---",
    "<img src=\"a.png\">",
    "<table><tr><td>",
    "</td></tr></table>",
    "<details><summary>s</summary>\n\nbody\n</details>",
    "$$\n\\sum_{i=0}^n i\n$$",
    "\\text{中}",
    "\\color{red}",
    "\\sqrt[3]{x}",
    "\\left(",
    "\\right)",
    "\\mathbb{R}",
    "\\unknowncommand",
];

#[test]
fn odd_markdown_is_drawn_finished_and_streamed_without_a_panic() {
    let mut state: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    let context = egui::Context::default();
    for _ in 0..120 {
        let count = 1 + next() % 60;
        let mut text = String::new();
        for _ in 0..count {
            text.push_str(PIECES[(next() as usize) % PIECES.len()]);
        }
        frame(&context, &text, vec![]);
        // Streamed as it grows, a few characters at a time, then finished.
        let ends: Vec<usize> = text.char_indices().map(|(at, _)| at).skip(1).collect();
        let mut shown = 0;
        while shown < ends.len() {
            shown += 1 + (next() as usize) % 7;
            let end = ends.get(shown).copied().unwrap_or(text.len());
            content_frame(&context, vec![], |ui, preview| {
                let _ = streaming_message(ui, &text[..end], true, preview);
            });
        }
        content_frame(&context, vec![], |ui, preview| {
            let _ = streaming_message(ui, &text, false, preview);
        });
    }
}
