//! A reply as HTML, put on the clipboard beside its Markdown when it is copied: pasted
//! into a document, a mail or a chat that keeps formatting, it reads as Janus shows it,
//! with headings, lists, tables and code, instead of `**` and `#`. Text, code and HTML
//! the reply holds are all escaped; links keep web and mail addresses only, and pictures
//! go as links to them, so pasting loads nothing on its own.

use super::markdown::shown_as_code;
use pulldown_cmark::{Alignment, BlockQuoteKind, Event, LinkType, Tag, TagEnd};

/// The reply as HTML, or none when Janus shows it as code (a JSON document, a page of
/// markup), which pastes best as the text it is.
pub(crate) fn html(markdown: &str) -> Option<String> {
    if shown_as_code(markdown) {
        return None;
    }
    let mut writer = Writer::default();
    for event in super::prose::shown_events(markdown) {
        writer.event(event);
    }
    // What a formula on lines of its own leaves where it took a paragraph apart.
    let out = writer
        .out
        .replace("<p></p>\n", "")
        .replace("<p><br>\n", "<p>")
        .replace("<br>\n</p>", "</p>");
    Some(out)
}

#[derive(Default)]
struct Writer {
    out: String,
    /// The table being written: how its columns align, whether its head row is, and the
    /// cell of the row.
    columns: Vec<Alignment>,
    head: bool,
    cell: usize,
    /// For each link or picture open, whether it became an `<a>` to close, where its
    /// text starts and the address to show when it has none.
    links: Vec<(bool, usize, String)>,
    /// HTML of a block, gathered to be shown as text once the block ends.
    raw: Option<String>,
    paragraph: bool,
}

impl Writer {
    fn code(&mut self, text: &str) {
        self.out.push_str("<code>");
        self.out.push_str(&escape(text));
        self.out.push_str("</code>");
    }

    fn event(&mut self, event: Event<'_>) {
        if let Some(raw) = &mut self.raw {
            match event {
                Event::Html(text) | Event::Text(text) => raw.push_str(&text),
                Event::End(TagEnd::HtmlBlock) => {
                    let raw = self.raw.take().unwrap_or_default();
                    let shown = shown_html(&raw);
                    let shown = shown.trim();
                    if !shown.is_empty() {
                        self.out.push_str("<p>");
                        self.out.push_str(&escape(shown).replace('\n', "<br>"));
                        self.out.push_str("</p>\n");
                    }
                }
                _ => {}
            }
            return;
        }
        match event {
            Event::Start(tag) => self.start(tag),
            Event::End(tag) => self.end(tag),
            Event::Text(text) => self.out.push_str(&escape(&text)),
            Event::Code(text) => self.code(&text),
            Event::InlineMath(text) => self.code(super::prose::written_formula(&text)),
            // A block of its own, which a paragraph cannot hold: the one it is in is
            // closed around it.
            Event::DisplayMath(text) => {
                if self.paragraph {
                    self.out.push_str("</p>\n");
                }
                self.out.push_str("<pre><code>");
                self.out.push_str(&escape(text.trim()));
                self.out.push_str("</code></pre>\n");
                if self.paragraph {
                    self.out.push_str("<p>");
                }
            }
            Event::Html(text) | Event::InlineHtml(text) => {
                self.out
                    .push_str(&escape(&shown_html(&text)).replace('\n', "<br>"));
            }
            Event::FootnoteReference(name) => {
                self.out.push_str("<sup>[");
                self.out.push_str(&escape(&name));
                self.out.push_str("]</sup>");
            }
            // A single line break is meant, as Janus shows it: in a poem or an address,
            // and between lines of Chinese, which a space would set apart.
            Event::SoftBreak | Event::HardBreak => self.out.push_str("<br>\n"),
            Event::Rule => self.out.push_str("<hr>\n"),
            Event::TaskListMarker(done) => self.out.push_str(if done { "☑ " } else { "☐ " }),
        }
    }

    fn start(&mut self, tag: Tag<'_>) {
        match tag {
            Tag::Paragraph => {
                self.paragraph = true;
                self.out.push_str("<p>");
            }
            Tag::Heading { level, .. } => self.out.push_str(&format!("<{level}>")),
            Tag::BlockQuote(kind) => {
                self.out.push_str("<blockquote>\n");
                let title = match kind {
                    None => None,
                    Some(BlockQuoteKind::Note) => Some(t!("注意", "Note")),
                    Some(BlockQuoteKind::Tip) => Some(t!("提示", "Tip")),
                    Some(BlockQuoteKind::Important) => Some(t!("重要", "Important")),
                    Some(BlockQuoteKind::Warning) => Some(t!("警告", "Warning")),
                    Some(BlockQuoteKind::Caution) => Some(t!("小心", "Caution")),
                };
                if let Some(title) = title {
                    self.out
                        .push_str(&format!("<p><strong>{title}</strong></p>\n"));
                }
            }
            Tag::CodeBlock(_) => self.out.push_str("<pre><code>"),
            Tag::HtmlBlock => self.raw = Some(String::new()),
            Tag::List(Some(1)) => self.out.push_str("<ol>\n"),
            Tag::List(Some(start)) => self.out.push_str(&format!("<ol start=\"{start}\">\n")),
            Tag::List(None) => self.out.push_str("<ul>\n"),
            Tag::Item => self.out.push_str("<li>"),
            Tag::FootnoteDefinition(name) => {
                self.out.push_str("<div><sup>");
                self.out.push_str(&escape(&name));
                self.out.push_str("</sup> ");
            }
            Tag::Table(columns) => {
                self.columns = columns;
                self.out.push_str(
                    "<table border=\"1\" cellpadding=\"4\" style=\"border-collapse: collapse\">\n",
                );
            }
            Tag::TableHead => {
                self.head = true;
                self.cell = 0;
                self.out.push_str("<thead><tr>");
            }
            Tag::TableRow => {
                self.cell = 0;
                self.out.push_str("<tr>");
            }
            Tag::TableCell => {
                let name = if self.head { "th" } else { "td" };
                let align = match self.columns.get(self.cell) {
                    Some(Alignment::Left) => " style=\"text-align: left\"",
                    Some(Alignment::Center) => " style=\"text-align: center\"",
                    Some(Alignment::Right) => " style=\"text-align: right\"",
                    _ => "",
                };
                self.out.push_str(&format!("<{name}{align}>"));
            }
            Tag::Emphasis => self.out.push_str("<em>"),
            Tag::Strong => self.out.push_str("<strong>"),
            Tag::Strikethrough => self.out.push_str("<del>"),
            Tag::Link {
                link_type,
                dest_url,
                ..
            }
            | Tag::Image {
                link_type,
                dest_url,
                ..
            } => {
                let address = match link_type {
                    LinkType::Email => format!("mailto:{dest_url}"),
                    _ => dest_url.to_string(),
                };
                // A picture in a link, as a badge is, goes as the link it is in: links
                // do not nest.
                let inside = self.links.iter().any(|(opens, ..)| *opens);
                let opens = addressable(&address) && !inside;
                if opens {
                    self.out.push_str("<a href=\"");
                    self.out.push_str(&escape(&address));
                    self.out.push_str("\">");
                }
                self.links
                    .push((opens, self.out.len(), dest_url.into_string()));
            }
            Tag::DefinitionList
            | Tag::DefinitionListTitle
            | Tag::DefinitionListDefinition
            | Tag::MetadataBlock(_) => {}
        }
    }

    fn end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Paragraph => {
                self.paragraph = false;
                self.out.push_str("</p>\n");
            }
            TagEnd::Heading(level) => self.out.push_str(&format!("</{level}>\n")),
            TagEnd::BlockQuote(_) => self.out.push_str("</blockquote>\n"),
            TagEnd::CodeBlock => self.out.push_str("</code></pre>\n"),
            TagEnd::HtmlBlock => {}
            TagEnd::List(ordered) => self
                .out
                .push_str(if ordered { "</ol>\n" } else { "</ul>\n" }),
            TagEnd::Item => self.out.push_str("</li>\n"),
            TagEnd::FootnoteDefinition => self.out.push_str("</div>\n"),
            TagEnd::Table => self.out.push_str("</tbody></table>\n"),
            TagEnd::TableHead => {
                self.head = false;
                self.out.push_str("</tr></thead><tbody>\n");
            }
            TagEnd::TableRow => self.out.push_str("</tr>\n"),
            TagEnd::TableCell => {
                self.out.push_str(if self.head { "</th>" } else { "</td>" });
                self.cell += 1;
            }
            TagEnd::Emphasis => self.out.push_str("</em>"),
            TagEnd::Strong => self.out.push_str("</strong>"),
            TagEnd::Strikethrough => self.out.push_str("</del>"),
            TagEnd::Link | TagEnd::Image => {
                if let Some((opens, start, address)) = self.links.pop() {
                    if self.out.len() == start {
                        self.out.push_str(&escape(&address));
                    }
                    if opens {
                        self.out.push_str("</a>");
                    }
                }
            }
            TagEnd::DefinitionList
            | TagEnd::DefinitionListTitle
            | TagEnd::DefinitionListDefinition
            | TagEnd::MetadataBlock(_) => {}
        }
    }
}

/// HTML a reply holds, as Janus shows it: `<br>` as a line break, formatting tags and
/// the `<details>` frame left out, anything else as written.
fn shown_html(text: &str) -> String {
    static FRAME: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"(?i)</?(?:details|summary)\b[^<>]*>").expect("valid pattern")
    });
    super::markdown::html(&FRAME.replace_all(text, ""))
}

/// Only web and mail addresses become links: a paste is no place for `javascript:`
/// or a file on this computer.
fn addressable(url: &str) -> bool {
    url.split_once(':').is_some_and(|(scheme, _)| {
        ["http", "https", "mailto"]
            .iter()
            .any(|allowed| scheme.eq_ignore_ascii_case(allowed))
    })
}

fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            other => out.push(other),
        }
    }
    out
}

/// A chat as a page of its own, to read in a browser, print or send: the title, the
/// chat's instructions, then each message under who wrote it, as `Chat::markdown` has
/// them. Messages are written as Janus shows them: the user's as typed, replies as
/// formatted Markdown, each on its own, so a fence one leaves open runs into no other.
pub(crate) fn page(chat: &crate::domain::Chat) -> String {
    use crate::domain::Role;
    let title = escape(chat.title.trim());
    let mut body = format!("<h1>{title}</h1>\n");
    let instructions = kept(&chat.instructions);
    if !instructions.is_empty() {
        body.push_str(&format!(
            "<blockquote class=\"instructions\"><p><strong>{}</strong></p>\n<p class=\"typed\">{}</p></blockquote>\n",
            t!("对话指令", "Chat instructions"),
            escape(instructions)
        ));
    }
    for message in &chat.messages {
        let (author, class) = match message.role {
            Role::User => (t!("你", "You"), "user"),
            Role::Assistant => ("Janus", "assistant"),
            Role::System => continue,
        };
        body.push_str(&format!("<section class=\"{class}\">\n<h2>{author}</h2>\n"));
        let text = kept(&message.content);
        if !text.is_empty() {
            match message.role {
                Role::User => body.push_str(&format!("<p class=\"typed\">{}</p>\n", escape(text))),
                _ => body.push_str(
                    &html(text)
                        .unwrap_or_else(|| format!("<pre><code>{}</code></pre>\n", escape(text))),
                ),
            }
        }
        if !message.attachments.is_empty() {
            body.push_str("<ul class=\"attachments\">\n");
            for attachment in &message.attachments {
                body.push_str(&format!(
                    "<li>{}{}</li>\n",
                    t!("附件：", "Attachment: "),
                    escape(&attachment.name)
                ));
            }
            body.push_str("</ul>\n");
        }
        body.push_str("</section>\n");
    }
    format!(
        "<!DOCTYPE html>\n<html lang=\"{}\">\n<head>\n<meta charset=\"utf-8\">\n\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
         <title>{title}</title>\n<style>{STYLE}</style>\n</head>\n<body>\n{body}</body>\n</html>\n",
        t!("zh-CN", "en"),
    )
}

/// `text` without blank lines around it, its first line still indented as typed.
fn kept(text: &str) -> &str {
    let text = text.trim_end();
    let blank = text.len() - text.trim_start().len();
    let start = text[..blank].rfind('\n').map_or(0, |end| end + 1);
    &text[start..]
}

/// A plain, readable page that follows the system's light or dark look and prints well.
const STYLE: &str = "
:root { color-scheme: light dark; }
body { max-width: 46rem; margin: 2.5rem auto; padding: 0 1.25rem;
  font: 16px/1.6 -apple-system, BlinkMacSystemFont, 'Segoe UI', 'PingFang SC',
  'Microsoft YaHei', 'Noto Sans CJK SC', sans-serif; }
h1 { font-size: 1.6rem; margin-bottom: 1.5rem; }
section { border-top: 1px solid #8884; padding: 0.5rem 0 1rem; }
section h2 { font-size: 0.85rem; text-transform: uppercase; letter-spacing: 0.04em;
  opacity: 0.6; margin: 0.75rem 0 0.25rem; }
pre { padding: 0.75rem 1rem; overflow-x: auto; border-radius: 6px; background: #8881; }
code { font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace; font-size: 0.9em; }
blockquote { margin: 0.75rem 0; padding: 0 1rem; border-left: 3px solid #8886; }
table { border-collapse: collapse; }
th, td { border: 1px solid #8886; padding: 0.3rem 0.6rem; }
ul.attachments { opacity: 0.7; font-size: 0.9rem; }
.typed { white-space: pre-wrap; }
@media print { body { margin: 0; max-width: none; } pre { white-space: pre-wrap; } }
";
