use super::language::{markup_language, normalize_language};
use eframe::egui;

#[derive(Clone)]
pub(crate) struct PreviewRequest {
    pub title: String,
    pub html: String,
    pub region: Option<PreviewRegion>,
}

#[derive(Clone)]
pub(crate) struct PreviewRegion {
    pub rect: egui::Rect,
    pub clip: egui::Rect,
}

pub(super) fn preview_request(language: &str, code: &str, title: &str) -> Option<PreviewRequest> {
    let language = normalize_language(language);
    let kind = match language.as_str() {
        "html" => "html",
        "svg" => "svg",
        "xml" | "text" => markup_language(code)?,
        _ => return None,
    };
    if code.trim().is_empty() {
        return None;
    }
    let html = if kind == "svg" {
        let svg = code
            .trim()
            .strip_prefix("<?xml")
            .and_then(|source| source.split_once("?>").map(|(_, svg)| svg))
            .unwrap_or(code);
        format!(
            "<!doctype html><html><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width, initial-scale=1\"><style>html,body{{margin:0;min-height:100%;background:white}}body{{display:grid;place-items:center;min-height:100vh}}svg{{max-width:100%;height:auto}}</style></head><body>{svg}</body></html>"
        )
    } else {
        code.to_owned()
    };
    Some(PreviewRequest {
        title: title.into(),
        html,
        region: None,
    })
}

/// Where the browser page for a Mermaid diagram loads Mermaid from: the same pinned
/// file from each, tried in turn, as one CDN may not be reachable everywhere (jsDelivr
/// at times from mainland China, where npmmirror is).
const MERMAID_SOURCES: [&str; 3] = [
    "https://cdn.jsdelivr.net/npm/mermaid@11.17.2/dist/mermaid.min.js",
    "https://unpkg.com/mermaid@11.17.2/dist/mermaid.min.js",
    "https://registry.npmmirror.com/mermaid/11.17.2/files/dist/mermaid.min.js",
];
/// The hash of that file, so a CDN that served anything else is refused.
const MERMAID_INTEGRITY: &str =
    "sha384-EOXBFmc3gx5mb+vn0vPvvGqACToJD24hhacX5Yx+8NUUQrHIle/Qi5Bg9o3zKwW2";

/// A page that draws the code block in the browser, for languages the preview inside
/// Janus cannot draw because they need a library from the network: Mermaid diagrams.
pub(super) fn browser_page(language: &str, code: &str) -> Option<String> {
    if normalize_language(language) != "mermaid" || code.trim().is_empty() {
        return None;
    }
    let diagram = code
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    let sources = serde_json::to_string(&MERMAID_SOURCES).unwrap_or_default();
    let failed = t!(
        "无法加载 Mermaid，下面是图的源码。",
        "Mermaid could not be loaded; the diagram's source is below."
    );
    Some(format!(
        r#"<!doctype html><html><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1"><title>Mermaid</title><style>body{{margin:0;padding:24px;background:white;font-family:system-ui,sans-serif}}pre.mermaid{{display:flex;justify-content:center;margin:0}}#failed{{color:#b00020}}</style></head><body><p id="failed" hidden>{failed}</p><pre class="mermaid">{diagram}</pre><script>
(function () {{
  var sources = {sources};
  function load(index) {{
    if (index >= sources.length) {{
      document.getElementById("failed").hidden = false;
      return;
    }}
    var script = document.createElement("script");
    script.src = sources[index];
    script.integrity = "{MERMAID_INTEGRITY}";
    script.crossOrigin = "anonymous";
    script.onload = function () {{
      mermaid.initialize({{ startOnLoad: false, securityLevel: "strict" }});
      mermaid.run();
    }};
    script.onerror = function () {{
      script.remove();
      load(index + 1);
    }};
    document.head.appendChild(script);
  }}
  load(0);
}})();
</script></body></html>"#
    ))
}
