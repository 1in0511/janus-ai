use super::*;

#[test]
fn svg_and_markdown_html_blocks_have_preview_actions() {
    let context = egui::Context::default();
    let source = "示例\n\n```html\n<button onclick=\"this.textContent='OK'\">Click</button>\n```\n";
    frame(&context, source, vec![]);
    let (output, _) = frame(&context, source, vec![]);
    let (_, preview) = frame(&context, source, click(position(&output, "预览")));
    assert!(preview.unwrap().html.contains("onclick="));
    let svg = "<?xml version=\"1.0\"?><svg xmlns=\"http://www.w3.org/2000/svg\" width=\"128\" height=\"128\"><circle cx=\"64\" cy=\"64\" r=\"10\"/></svg>";
    let preview = preview_request("svg", svg, "icon.svg").unwrap();
    assert!(preview.html.contains("<svg"));
    assert!(!preview.html.contains("<?xml"));
    assert!(preview_request("rust", "fn main() {}", "main.rs").is_none());
}

#[test]
fn html_previews_are_embedded_and_can_switch_back_to_code() {
    let context = egui::Context::default();
    let source = "```html\n<h1>Hello</h1>\n```";
    frame(&context, source, vec![]);
    let (output, _) = frame(&context, source, vec![]);
    frame(&context, source, click(position(&output, "预览")));
    let (output, preview) = frame(&context, source, vec![]);
    let preview = preview.unwrap();
    let region = preview.region.unwrap();
    assert!(region.rect.intersect(region.clip).is_positive());
    assert!(region.rect.width() <= 600. && region.rect.left() < 24.);
    assert!(output.shapes.iter().all(|shape| !matches!(&shape.shape,
        egui::Shape::Text(text) if text.galley.job.text.contains("<h1>"))));
    frame(&context, source, click(position(&output, "代码")));
    let (output, preview) = frame(&context, source, vec![]);
    assert!(preview.is_none());
    assert!(output.shapes.iter().any(|shape| matches!(&shape.shape,
        egui::Shape::Text(text) if text.galley.job.text.contains("<h1>Hello</h1>"))));
}
