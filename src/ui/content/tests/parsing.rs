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
