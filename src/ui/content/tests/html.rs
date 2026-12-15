//! A reply as HTML for the clipboard: formatted where Markdown formats it, with nothing
//! of its own that would run, load or link somewhere unsafe once pasted.

use super::html;

#[test]
fn a_reply_copies_as_the_formatted_text_it_shows() {
    let reply = "# Plan\n\nSome **bold**, *slanted*, ~~gone~~ and `code`.\n\n\
        3. third\n4. fourth\n\n- [x] done\n- [ ] open\n\n\
        > [!WARNING]\n> Careful\n\n\
        | Name | Size |\n|:-----|-----:|\n| a<br>b | 2 |\n\n\
        ```rust\nif a < b && c > d {}\n```\n\n---\n";
    let copied = html(reply).expect("prose copies as HTML");
    for part in [
        "<h1>Plan</h1>",
        "Some <strong>bold</strong>, <em>slanted</em>, <del>gone</del> and <code>code</code>.",
        "<ol start=\"3\">\n<li>third</li>\n<li>fourth</li>\n</ol>",
        "<ul>\n<li>☑ done</li>\n<li>☐ open</li>\n</ul>",
        "<blockquote>\n<p><strong>警告</strong></p>\n<p>Careful</p>\n</blockquote>",
        "<thead><tr><th style=\"text-align: left\">Name</th><th style=\"text-align: right\">Size</th></tr></thead>",
        "<tr><td style=\"text-align: left\">a<br>b</td><td style=\"text-align: right\">2</td></tr>",
        "<pre><code>if a &lt; b &amp;&amp; c &gt; d {}\n</code></pre>",
        "<hr>",
    ] {
        assert!(copied.contains(part), "{part:?} missing from {copied}");
    }
}

#[test]
fn nothing_copied_as_html_runs_loads_or_links_somewhere_unsafe() {
    let reply = "Look:\n\n<script>alert(1)</script>\n\n\
        Text <img src=x onerror=alert(1)> and <b>bold</b>.\n\n\
        [site](https://example.com/?a=1&b=\"2\") [run](javascript:alert(1)) [file](file:///etc/passwd)\n\n\
        ![chart](https://example.com/c.png?d=secret) ![](https://example.com/x.png)\n";
    let copied = html(reply).expect("prose copies as HTML");
    assert!(!copied.contains("<script"), "{copied}");
    assert!(!copied.contains("<img"), "{copied}");
    assert!(
        copied.contains("&lt;script&gt;alert(1)&lt;/script&gt;"),
        "{copied}"
    );
    assert!(
        copied.contains("Text &lt;img src=x onerror=alert(1)&gt; and bold."),
        "{copied}"
    );
    assert!(
        copied.contains("<a href=\"https://example.com/?a=1&amp;b=&quot;2&quot;\">site</a>"),
        "{copied}"
    );
    assert!(!copied.contains("javascript:"), "{copied}");
    assert!(!copied.contains("file:"), "{copied}");
    assert!(copied.contains(" run file"), "{copied}");
    assert!(
        copied.contains("<a href=\"https://example.com/c.png?d=secret\">chart</a>"),
        "{copied}"
    );
    assert!(
        copied.contains("<a href=\"https://example.com/x.png\">https://example.com/x.png</a>"),
        "{copied}"
    );
}

#[test]
fn a_folded_section_copies_its_title_and_body_without_its_frame() {
    let copied = html("<details>\n<summary>Steps</summary>\n\nRun **it**.\n\n</details>\n")
        .expect("prose copies as HTML");
    assert_eq!(copied, "<p>Steps</p>\n<p>Run <strong>it</strong>.</p>\n");
    // Written without blank lines, as Janus reads it too.
    let copied = html("<details>\n<summary>Steps</summary>\nRun **it**.\n</details>\n")
        .expect("prose copies as HTML");
    assert_eq!(copied, "<p>Steps</p>\n<p>Run <strong>it</strong>.</p>\n");
    // Right after a line of HTML, which Markdown reads as one block with it.
    let copied = html(
        "Intro\n\n<hr>\n<details><summary>Steps</summary>\n\nRun `cargo build` first.\n\n</details>\n",
    )
    .expect("prose copies as HTML");
    assert!(
        copied.contains("<p>Steps</p>\n<p>Run <code>cargo build</code> first.</p>"),
        "{copied}"
    );
}

#[test]
fn prices_chinese_emphasis_and_bracketed_formulas_copy_as_shown() {
    assert_eq!(
        html("价格 $50-$100/月\n").unwrap(),
        "<p>价格 $50-$100/月</p>\n"
    );
    assert_eq!(
        html("**注意：**请先备份\n").unwrap(),
        "<p><strong>注意：</strong>请先备份</p>\n"
    );
    assert_eq!(
        html("\\[ a \\\\ b \\]\n").unwrap(),
        "<pre><code>a \\\\ b</code></pre>\n"
    );
}

#[test]
fn a_reply_shown_as_code_copies_as_its_text_alone() {
    assert_eq!(html("{\"a\": [1, 2]}"), None);
    assert_eq!(html("<html><body><p>Page</p></body></html>"), None);
    // A page whose stylesheet has a blank line between its indented rules is a page
    // still, and so is one with no blank line.
    let page = "<!DOCTYPE html>\n<html>\n<head>\n    <style>\n        body { margin: 0; }\n\n        \
        .card { padding: 8px; }\n    </style>\n</head>\n<body></body>\n</html>\n";
    assert_eq!(html(page), None);
    // A script read from a file without an extension is code, a fence is Markdown.
    let script = "def main():\n    x = 1\n\n    return x\n";
    assert!(!super::super::markdown::has_code(script));
    assert!(super::super::markdown::has_code(&format!(
        "Run:\n\n```\n{script}```\n"
    )));
}

#[test]
fn line_breaks_badges_formulas_and_mail_addresses_copy_as_they_read() {
    assert_eq!(
        html("地址：北京\n电话：123\n").unwrap(),
        "<p>地址：北京<br>\n电话：123</p>\n"
    );
    assert_eq!(
        html("[![CI](https://example.com/ci.svg)](https://example.com/runs)\n").unwrap(),
        "<p><a href=\"https://example.com/runs\">CI</a></p>\n"
    );
    assert_eq!(
        html("Energy:\n$$\nE = mc^2\n$$\nso it goes.\n").unwrap(),
        "<p>Energy:</p>\n<pre><code>E = mc^2</code></pre>\n<p>so it goes.</p>\n"
    );
    assert_eq!(
        html("$$\nx^2\n$$\n").unwrap(),
        "<pre><code>x^2</code></pre>\n"
    );
    // As DeepSeek, Qwen and GPT write inline formulas.
    assert_eq!(
        html("see \\( a_1 \\) and \\({a} + {b}\\) here\n").unwrap(),
        "<p>see <code>a_1</code> and <code>{a} + {b}</code> here</p>\n"
    );
    assert_eq!(
        html("Write to <help@example.com>.\n").unwrap(),
        "<p>Write to <a href=\"mailto:help@example.com\">help@example.com</a>.</p>\n"
    );
}

#[test]
fn a_chat_saves_as_a_page_that_reads_like_janus_shows_it_and_runs_nothing() {
    use crate::domain::{Chat, Message, Role};
    let mut chat = Chat::new(1);
    chat.title = " <b>Plan</b> & co ".into();
    chat.instructions = "Be brief.\nNo <tables>.".into();
    chat.messages.push(Message::text(Role::System, "hidden"));
    let mut question = Message::text(
        Role::User,
        "\n\n    fn main() {}\nLine one\n  <script>alert(1)</script> **as typed**\n\n",
    );
    question
        .attachments
        .push(crate::domain::attachment::Attachment {
            id: "a".into(),
            name: "road<map>.pdf".into(),
            media_type: "application/pdf".into(),
            byte_len: 3,
            path: None,
            data: None,
        });
    chat.messages.push(question);
    chat.messages.push(Message::text(
        Role::Assistant,
        "Use **bold**.\n\n```\nleft open",
    ));
    chat.messages.push(Message::text(Role::User, "next"));
    chat.messages
        .push(Message::text(Role::Assistant, "{\"a\": \"<1>\"}"));
    let page = super::page(&chat);
    assert!(
        page.starts_with(
            "<!DOCTYPE html>\n<html lang=\"zh-CN\">\n<head>\n<meta charset=\"utf-8\">"
        ),
        "{page}"
    );
    for part in [
        "<title>&lt;b&gt;Plan&lt;/b&gt; &amp; co</title>",
        "<h1>&lt;b&gt;Plan&lt;/b&gt; &amp; co</h1>",
        "<p><strong>对话指令</strong></p>\n<p class=\"typed\">Be brief.\nNo &lt;tables&gt;.</p>",
        // As typed, indented, where the page keeps every space and line break.
        ".typed { white-space: pre-wrap; }",
        "<section class=\"user\">\n<h2>你</h2>\n<p class=\"typed\">    fn main() {}\nLine one\n  \
         &lt;script&gt;alert(1)&lt;/script&gt; **as typed**</p>\n\
         <ul class=\"attachments\">\n<li>附件：road&lt;map&gt;.pdf</li>\n</ul>\n</section>",
        "<section class=\"assistant\">\n<h2>Janus</h2>\n<p>Use <strong>bold</strong>.</p>\n\
         <pre><code>left open</code></pre>\n</section>\n<section class=\"user\">\n<h2>你</h2>\n<p class=\"typed\">next</p>",
        "<pre><code>{&quot;a&quot;: &quot;&lt;1&gt;&quot;}</code></pre>\n</section>\n</body>\n</html>\n",
    ] {
        assert!(page.contains(part), "{part:?} missing from {page}");
    }
    assert!(!page.contains("hidden"), "{page}");
    assert!(!page.contains("<script"), "{page}");
    assert_eq!(page.matches("<section").count(), 4, "{page}");

    crate::i18n::english_on_this_thread(true);
    let page = super::page(&chat);
    crate::i18n::english_on_this_thread(false);
    assert!(page.contains("<html lang=\"en\">"), "{page}");
    assert!(
        page.contains("<h2>You</h2>") && page.contains("Attachment: road"),
        "{page}"
    );
    assert_eq!(chat.file_name("html"), "-b-Plan--b- & co.html");
}
