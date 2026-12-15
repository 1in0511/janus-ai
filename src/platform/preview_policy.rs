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

/// The most a page given to WebView2 as text can be (it refuses past 2 MB, counted
/// in UTF-16), with room for the policy and title. WebKitGTK takes any size.
#[cfg_attr(not(any(target_os = "linux", target_os = "windows")), allow(dead_code))]
pub(crate) const MAX_PAGE_BYTES: usize = if cfg!(windows) {
    WEBVIEW2_PAGE_BYTES
} else {
    usize::MAX
};
const WEBVIEW2_PAGE_BYTES: usize = 900 * 1024;

/// The page a wry preview loads: the request's under the policy, or, past `limit`
/// bytes, a note that sends the user to the browser. A page refused outright would
/// leave the last one shown.
#[cfg_attr(not(any(target_os = "linux", target_os = "windows")), allow(dead_code))]
pub(crate) fn page_within(request: &PreviewRequest, limit: usize) -> String {
    let page = sandbox_html(request);
    if page.len() <= limit {
        return page;
    }
    let note = t!(
        "这个页面无法在这里预览，可以点“浏览器”打开它。",
        "This page can't be previewed here; use Browser to open it."
    );
    sandbox_html(&PreviewRequest {
        title: request.title.clone(),
        html: format!("<p style=\"font:14px system-ui,sans-serif;margin:16px\">{note}</p>"),
        region: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_too_large_to_load_is_a_note_instead() {
        let request = |html: String| PreviewRequest {
            title: "page".into(),
            html,
            region: None,
        };
        let small = request("<p>hello</p>".into());
        assert_eq!(page_within(&small, MAX_PAGE_BYTES), sandbox_html(&small));
        let large = request(format!("<p>{}</p>", "x".repeat(WEBVIEW2_PAGE_BYTES)));
        // Only WebView2 is held to a size.
        assert_eq!(
            page_within(&large, MAX_PAGE_BYTES).len() < 4096,
            cfg!(windows)
        );
        let page = page_within(&large, WEBVIEW2_PAGE_BYTES);
        assert!(page.len() < 4096, "{}", page.len());
        assert!(page.contains("无法在这里预览"), "{page}");
        assert!(page.contains("Content-Security-Policy"));
    }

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
