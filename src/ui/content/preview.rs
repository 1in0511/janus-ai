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
