//! The policy every native HTML preview loads its page under: no network, no
//! frames, no forms; inline styles and scripts only. Shared by the WKWebView preview
//! on macOS and the wry preview on Linux and Windows.
use crate::ui::content::PreviewRequest;

pub(crate) const CONTENT_SECURITY_POLICY: &str = "default-src 'none'; img-src data: blob:; media-src data: blob:; style-src 'unsafe-inline'; script-src 'unsafe-inline'; frame-src 'none'; form-action 'none'; base-uri 'none'";

pub(crate) fn sandbox_html(request: &PreviewRequest) -> String {
    let title = request
        .title
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    format!(
        "<!doctype html><meta charset=\"utf-8\"><meta http-equiv=\"Content-Security-Policy\" content=\"{CONTENT_SECURITY_POLICY}\"><title>{title}</title>{}",
        request.html
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_policy_comes_first_and_the_title_cannot_close_it() {
        let html = sandbox_html(&PreviewRequest {
            title: "</title><script>x()</script>".into(),
            html: "<img src=\"https://example.com/a.png\">".into(),
            region: None,
        });
        let policy = html.find("Content-Security-Policy").unwrap();
        assert!(policy < html.find("<img").unwrap());
        assert!(html.contains("default-src 'none'"));
        assert!(!html.contains("</title><script>"));
    }
}
