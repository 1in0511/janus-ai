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

#[test]
fn a_mermaid_diagram_is_drawn_in_the_browser_from_a_pinned_checked_library() {
    let context = egui::Context::default();
    let source = "```mermaid\ngraph TD\n  A[\"<img src=x onerror=alert(1)>\"] --> B & C\n```";
    frame(&context, source, vec![]);
    let (output, preview) = frame(&context, source, vec![]);
    // Nothing to draw here: the preview inside Janus reaches no network.
    assert!(preview.is_none());
    assert!(preview_request("mermaid", "graph TD\n A-->B", "").is_none());
    let (output, _) = frame(&context, source, click(position(&output, "浏览器")));
    let url = output
        .platform_output
        .commands
        .iter()
        .find_map(|command| match command {
            egui::OutputCommand::OpenUrl(url) => Some(url.url.clone()),
            _ => None,
        })
        .unwrap();
    let path = reqwest::Url::parse(&url).unwrap().to_file_path().unwrap();
    let page = std::fs::read_to_string(&path).unwrap();
    std::fs::remove_file(path).unwrap();
    assert!(page.contains("A[\"&lt;img src=x onerror=alert(1)&gt;\"] --&gt; B &amp; C"));
    assert!(!page.contains("<img"));
    assert!(page.contains("securityLevel: \"strict\""));
    assert!(page.contains("sha384-"));
    for host in ["cdn.jsdelivr.net", "unpkg.com", "registry.npmmirror.com"] {
        assert!(page.contains(&format!("https://{host}/")), "{host}");
    }
    assert!(browser_page("mermaid", " \n").is_none());
    assert!(browser_page("rust", "fn main() {}").is_none());
}
