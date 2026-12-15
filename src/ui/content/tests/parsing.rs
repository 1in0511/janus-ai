use super::*;

#[test]
fn code_blocks_keep_unicode_nested_fences_and_unfinished_streams() {
    let context = egui::Context::default();
    let source = "前文\n\n````html\n<div>你好</div>\n```\n````\n\n后文";
    let (output, _) = frame(&context, source, vec![]);
    assert!(output.shapes.iter().any(|shape| matches!(&shape.shape,
        egui::Shape::Text(text) if text.galley.job.text == "<div>你好</div>\n```\n"
    )));
    for label in ["前文", "后文", "html"] {
        position(&output, label);
    }
    let (output, _) = frame(&context, "说明\n\n```rust\nfn main() {\n", vec![]);
    position(&output, "rust");
    assert!(output.shapes.iter().any(|shape| matches!(&shape.shape,
        egui::Shape::Text(text) if text.galley.job.text == "fn main() {\n"
    )));
}

#[test]
fn nested_tool_payload_code_is_highlighted_copied_and_previewable() {
    let context = egui::Context::default();
    let html = "<h1 style=\"color:blue\">Hello</h1>";
    let payload = serde_json::json!({"arguments":serde_json::json!({"path":"page.html","content":html}).to_string()}).to_string();
    let mut render = |ui: &mut egui::Ui, preview: &mut Option<PreviewRequest>| {
        parameters(ui, &payload, None, preview);
    };
    content_frame(&context, vec![], &mut render);
    let (output, _) = content_frame(&context, vec![], &mut render);
    let rendered = output
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.job.text == html => Some(&text.galley.job),
            _ => None,
        })
        .expect("unescaped HTML code");
    let colors: std::collections::HashSet<_> = rendered
        .sections
        .iter()
        .map(|section| section.format.color)
        .collect();
    assert!(colors.len() > 1, "HTML syntax must be highlighted");
    let preview_button = position(&output, "预览");
    let copy_button = position(&output, "复制代码");
    let (_, preview) = content_frame(&context, click(preview_button), &mut render);
    let preview = preview.unwrap();
    assert_eq!(preview.title, "page.html");
    assert_eq!(preview.html, html);
    let (output, _) = content_frame(&context, click(copy_button), &mut render);
    assert!(
        output
            .platform_output
            .commands
            .iter()
            .any(|command| matches!(command, egui::OutputCommand::CopyText(text) if text == html))
    );
}

#[test]
fn ordinary_json_replies_preserve_every_field_and_copy_the_original_data() {
    for payload in [
        r#"{"command":"npm test","result":"测试结果"}"#,
        r#"{"stdout":"输出","exit_code":1,"metadata":{"text":"保留"}}"#,
        r#"{"arguments":{"content":"代码"},"explanation":"说明"}"#,
        r#"[{"questions":[],"other":"完整数据"}]"#,
    ] {
        let context = egui::Context::default();
        let (output, _) = frame(&context, payload, vec![]);
        position(&output, payload);
        let (copied, _) = frame(&context, payload, click(position(&output, "复制代码")));
        assert!(copied.platform_output.commands.iter().any(|command| {
            matches!(command, egui::OutputCommand::CopyText(text) if text == payload)
        }));
    }
}

#[test]
fn common_fence_names_and_file_types_are_highlighted() {
    let context = egui::Context::default();
    context.set_theme(egui::Theme::Light);
    for (fence, code) in [
        ("rust", "fn main() { let x = 1; }\n"),
        ("rs", "fn main() { let x = 1; }\n"),
        ("python", "def main():\n    return 1\n"),
        ("py", "def main():\n    return 1\n"),
        ("javascript", "const x = function () { return 1; };\n"),
        ("typescript", "const x = function () { return 1; };\n"),
        ("tsx", "const x = function () { return 1; };\n"),
        ("bash", "if [ -f x ]; then echo \"hi\"; fi\n"),
        ("shell", "if [ -f x ]; then echo \"hi\"; fi\n"),
        ("sh", "if [ -f x ]; then echo \"hi\"; fi\n"),
        ("yaml", "name: value\nlist:\n  - 1\n"),
        ("markdown", "# Title\n\n**bold** text\n"),
        ("csharp", "public class A { int x = 1; }\n"),
        ("golang", "func main() { var x = 1 }\n"),
        ("ruby", "def main\n  return 1\nend\n"),
        ("json", "{\"a\": 1, \"b\": true}\n"),
        ("go", "func main() { var x = 1 }\n"),
        ("cpp", "int main() { return 1; }\n"),
        ("java", "public class A { int x = 1; }\n"),
        ("sql", "SELECT a FROM b WHERE c = 1;\n"),
        ("css", "a { color: red; }\n"),
        ("svg", "<svg width=\"1\"><rect/></svg>\n"),
    ] {
        let source = format!("```{fence}\n{code}```\n");
        let (output, _) = frame(&context, &source, vec![]);
        let job = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.job.text == code => Some(&text.galley.job),
                _ => None,
            })
            .unwrap_or_else(|| panic!("{fence}: code not drawn"));
        let colors: std::collections::HashSet<_> = job
            .sections
            .iter()
            .map(|section| section.format.color)
            .collect();
        assert!(colors.len() > 1, "{fence} is not highlighted");
    }
}

/// A reply nested thousands of levels deep renders its text instead of overflowing the
/// stack, which would abort Janus every time the chat holding it is opened.
#[test]
fn deeply_nested_markdown_renders_without_exhausting_the_stack() {
    let cases = [
        format!("{}quoted-end", "> ".repeat(5000)),
        (0..1000)
            .map(|i| format!("{}- item{i}\n", "  ".repeat(i)))
            .collect(),
        format!("{}stressed-end{}", "*".repeat(20_000), "*".repeat(20_000)),
    ];
    let ends = ["quoted-end", "item999", "stressed-end"];
    for (text, end) in cases.into_iter().zip(ends) {
        let context = egui::Context::default();
        let (output, _) = frame(&context, &text, vec![]);
        let shown = output.shapes.iter().any(|shape| {
            matches!(&shape.shape, egui::Shape::Text(text) if text.galley.job.text.contains(end))
        });
        assert!(shown, "{end} is not shown");
    }
}

#[test]
fn find_looks_for_the_text_a_reply_shows_not_its_markdown() {
    let shown = shown_text(
        "## Plan\n\n**Bold** text with [a link](https://example.com/hidden) and `code`.\n\n| A | B |\n|---|---|\n| x<br>y | z |\n\n```rust\nfn main() {}\n```",
    );
    assert!(shown.contains("Plan\n"), "{shown}");
    assert!(shown.contains("Bold text with a link and code."), "{shown}");
    assert!(!shown.contains("example.com"), "{shown}");
    assert!(!shown.contains("**") && !shown.contains("```"), "{shown}");
    assert!(
        shown.contains("x\ny") && shown.contains("fn main() {}"),
        "{shown}"
    );
    let json = "{\"a\": \"**raw**\"}";
    assert_eq!(shown_text(json), json);
}

#[test]
fn a_long_block_keeps_its_highlighting_after_frames_without_it() {
    let context = egui::Context::default();
    context.set_theme(egui::Theme::Light);
    let code = "fn main() { let x = \"text\"; }\n".repeat(120);
    let source = format!("```rust\n{code}```\n");
    let colors = |output: &egui::FullOutput| {
        let job = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.job.text == code => Some(&text.galley.job),
                _ => None,
            })
            .expect("code drawn");
        job.sections
            .iter()
            .map(|section| (section.byte_range.clone(), section.format.color))
            .collect::<Vec<_>>()
    };
    let first = colors(&frame(&context, &source, vec![]).0);
    assert!(first.len() > 100);
    // Frames that draw other text let egui forget its own copy.
    frame(&context, "Other text", vec![]);
    frame(&context, "Other text", vec![]);
    assert_eq!(first, colors(&frame(&context, &source, vec![]).0));
}

#[test]
fn a_file_moved_shows_where_from_and_where_to_together() {
    let context = egui::Context::default();
    let payload = serde_json::json!({"source": "old/dir", "destination": "new/dir"}).to_string();
    let mut render = |ui: &mut egui::Ui, preview: &mut Option<PreviewRequest>| {
        parameters(ui, &payload, None, preview);
    };
    content_frame(&context, vec![], &mut render);
    let (output, _) = content_frame(&context, vec![], &mut render);
    let texts: Vec<&str> = output
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            egui::Shape::Text(text) => Some(text.galley.job.text.as_str()),
            _ => None,
        })
        .collect();
    assert!(
        texts
            .iter()
            .any(|text| text.contains("\"source\": \"old/dir\"") && text.contains("new/dir")),
        "{texts:?}"
    );
    assert!(
        !texts.iter().any(|text| text.trim() == "old/dir"),
        "{texts:?}"
    );
}
