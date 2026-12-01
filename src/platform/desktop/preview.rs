use crate::ui::content::PreviewRequest;
use eframe::egui;
use raw_window_handle::{HandleError, HasWindowHandle, RawWindowHandle, WindowHandle};
#[cfg(target_os = "linux")]
use std::time::Duration;
use wry::{
    NewWindowResponse, Rect, WebView, WebViewBuilder,
    dpi::{PhysicalPosition, PhysicalSize},
};

const UNAVAILABLE: &str = "janus-native-preview-unavailable";

pub(crate) struct InlinePreview {
    parent: Option<ParentWindow>,
    view: Option<WebView>,
    html: String,
}

struct ParentWindow(RawWindowHandle);

impl HasWindowHandle for ParentWindow {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        // SAFETY: Janus owns this adapter only for the lifetime of the eframe window.
        Ok(unsafe { WindowHandle::borrow_raw(self.0) })
    }
}

impl InlinePreview {
    pub(crate) fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let parent = cc.window_handle().ok().and_then(|handle| {
            let raw = handle.as_raw();
            #[cfg(target_os = "linux")]
            let supported = matches!(raw, RawWindowHandle::Xlib(_));
            #[cfg(target_os = "windows")]
            let supported = matches!(raw, RawWindowHandle::Win32(_));
            supported.then_some(ParentWindow(raw))
        });
        cc.egui_ctx
            .data_mut(|data| data.insert_temp(egui::Id::new(UNAVAILABLE), parent.is_none()));
        Self {
            parent,
            view: None,
            html: String::new(),
        }
    }

    pub(crate) fn sync(&mut self, request: Option<&PreviewRequest>, context: &egui::Context) {
        let Some(parent) = &self.parent else {
            return;
        };
        let visible = request.and_then(|request| {
            let region = request.region.as_ref()?;
            let rect = region.rect.intersect(region.clip);
            (rect.width() > 1. && rect.height() > 1.).then_some((request, rect))
        });
        let Some((request, rect)) = visible else {
            if let Some(view) = &self.view {
                let _ = view.set_visible(false);
            }
            self.pump(context, false);
            return;
        };
        let scale = context.pixels_per_point();
        let bounds = Rect {
            position: PhysicalPosition::new(
                (rect.left() * scale).round() as i32,
                (rect.top() * scale).round() as i32,
            )
            .into(),
            size: PhysicalSize::new(
                (rect.width() * scale).round() as u32,
                (rect.height() * scale).round() as u32,
            )
            .into(),
        };
        if let Some(view) = &self.view {
            let _ = view.set_bounds(bounds);
            let _ = view.set_visible(true);
            if self.html != request.html && view.load_html(&sandbox_html(request)).is_ok() {
                self.html.clone_from(&request.html);
            }
        } else {
            match create(parent, bounds, request) {
                Ok(view) => {
                    self.html.clone_from(&request.html);
                    self.view = Some(view);
                }
                Err(error) => {
                    eprintln!("Janus preview: {error}");
                    self.parent = None;
                    context.data_mut(|data| data.insert_temp(egui::Id::new(UNAVAILABLE), true));
                    context.request_repaint();
                }
            }
        }
        self.pump(context, true);
    }

    fn pump(&self, context: &egui::Context, visible: bool) {
        #[cfg(target_os = "linux")]
        if self.view.is_some() {
            for _ in 0..8 {
                if !gtk::events_pending() {
                    break;
                }
                gtk::main_iteration_do(false);
            }
            context.request_repaint_after(Duration::from_millis(if visible { 16 } else { 250 }));
        }
        #[cfg(target_os = "windows")]
        let _ = (context, visible);
    }
}

fn create(
    parent: &ParentWindow,
    bounds: Rect,
    request: &PreviewRequest,
) -> Result<WebView, Box<dyn std::error::Error>> {
    #[cfg(target_os = "linux")]
    if !gtk::is_initialized() {
        gtk::gdk::set_allowed_backends("x11");
        gtk::init()?;
    }
    Ok(WebViewBuilder::new()
        .with_incognito(true)
        .with_bounds(bounds)
        .with_html(sandbox_html(request))
        .with_navigation_handler(|url| url == "about:blank")
        .with_new_window_req_handler(|_, _| NewWindowResponse::Deny)
        .build_as_child(parent)?)
}

fn sandbox_html(request: &PreviewRequest) -> String {
    let title = request
        .title
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    format!(
        "<!doctype html><meta charset=\"utf-8\"><meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; img-src data: blob:; media-src data: blob:; style-src 'unsafe-inline'; script-src 'unsafe-inline'; frame-src 'none'; form-action 'none'; base-uri 'none'\"><title>{title}</title>{}",
        request.html
    )
}

pub(crate) fn fallback_needed(context: &egui::Context) -> bool {
    context
        .data(|data| data.get_temp::<bool>(egui::Id::new(UNAVAILABLE)))
        .unwrap_or(false)
}

pub(crate) fn fallback(ui: &mut egui::Ui, source: &str, html: &str, svg: bool) {
    if svg {
        let svg = source.trim();
        let mut hash = std::hash::DefaultHasher::new();
        std::hash::Hash::hash(svg, &mut hash);
        let uri = format!(
            "bytes://janus-preview-{:x}.svg",
            std::hash::Hasher::finish(&hash)
        );
        ui.add(
            egui::Image::from_bytes(uri, svg.as_bytes().to_vec())
                .max_width(ui.available_width())
                .max_height(320.),
        );
    } else {
        let document = scraper::Html::parse_document(html);
        let selector =
            scraper::Selector::parse("style, script, head, template").expect("static selector");
        let mut text = String::new();
        for node in document.tree.nodes() {
            let Some(content) = node.value().as_text() else {
                continue;
            };
            if node
                .ancestors()
                .filter_map(scraper::ElementRef::wrap)
                .any(|element| selector.matches(&element))
            {
                continue;
            }
            let content = content.trim();
            if content.is_empty() {
                continue;
            }
            if text.len() + content.len() > 65_536 {
                break;
            }
            text.push_str(content);
            text.push('\n');
        }
        ui.weak("HTML 静态预览");
        ui.add(egui::Label::new(text).wrap());
    }
}
