use crate::ui::content::PreviewRequest;
use eframe::egui;
use objc2::{
    class, msg_send, msg_send_id,
    rc::{Allocated, Retained},
    runtime::AnyObject,
};
use objc2_app_kit::{NSAppearance, NSAppearanceCustomization, NSAppearanceNameAqua, NSView};
use objc2_foundation::{MainThreadMarker, NSPoint, NSRect, NSSize, NSString, NSURL};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{error::Error, io};

#[link(name = "WebKit", kind = "framework")]
unsafe extern "C" {}

pub struct InlinePreview {
    parent: Retained<NSView>,
    content: Option<WebContent>,
    main: MainThreadMarker,
}

struct WebContent {
    host: Retained<NSView>,
    web: Retained<NSView>,
    html: String,
    visible: bool,
}

impl InlinePreview {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Result<Self, Box<dyn Error + Send + Sync>> {
        let main = MainThreadMarker::new()
            .ok_or_else(|| io::Error::other("HTML preview requires the main thread"))?;
        let handle = cc.window_handle()?;
        let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
            return Err(io::Error::other("expected an AppKit view for HTML preview").into());
        };
        // SAFETY: eframe lends a live NSView. The bridge retains its parent and
        // detaches its own views before releasing them, all on the main thread.
        let parent = unsafe { Retained::retain(handle.ns_view.cast::<NSView>().as_ptr()) }
            .ok_or_else(|| io::Error::other("missing native content view"))?;
        Ok(Self {
            parent,
            content: None,
            main,
        })
    }

    pub fn sync(&mut self, request: Option<&PreviewRequest>, context: &egui::Context) {
        let region = request.and_then(|request| request.region.as_ref());
        let visible = region.map(|region| region.rect.intersect(region.clip));
        let Some((request, region, visible)) = request
            .zip(region)
            .zip(visible)
            .map(|((request, region), visible)| (request, region, visible))
            .filter(|(_, _, visible)| visible.is_positive())
        else {
            self.hide();
            return;
        };
        let content = self
            .content
            .get_or_insert_with(|| WebContent::new(&self.parent, self.main));
        let bounds = self.parent.bounds();
        let scale = bounds.size.width / f64::from(context.screen_rect().width().max(1.));
        // The host clips the web view to the conversation's viewport, including
        // partial visibility while scrolling. It never covers the composer or sidebar.
        unsafe {
            content.host.setFrame(native_frame(
                visible,
                bounds,
                self.parent.isFlipped(),
                scale,
            ));
            content.web.setFrame(NSRect::new(
                NSPoint::new(
                    f64::from(region.rect.left() - visible.left()) * scale,
                    f64::from(visible.bottom() - region.rect.bottom()) * scale,
                ),
                NSSize::new(
                    f64::from(region.rect.width()) * scale,
                    f64::from(region.rect.height()) * scale,
                ),
            ));
            let _: () = msg_send![&*content.web, setAccessibilityLabel: &*NSString::from_str(&tf!("预览 · {}", "Preview · {}", request.title))];
            if content.html != request.html {
                // The same content policy as on Linux and Windows: the page reaches no
                // network. (Navigation by script or link is not blocked here: that needs
                // a navigation delegate.)
                let html = crate::platform::preview_policy::sandbox_html(request);
                let _: Option<Retained<AnyObject>> = msg_send_id![&*content.web,
                    loadHTMLString: &*NSString::from_str(&html) baseURL: Option::<&NSURL>::None];
                content.html.clone_from(&request.html);
            }
            content.host.setHidden(false);
        }
        content.visible = true;
    }

    fn hide(&mut self) {
        if let Some(content) = &mut self.content {
            if content.visible {
                content.host.setHidden(true);
                if let Some(window) = self.parent.window() {
                    let _ = window.makeFirstResponder(Some(&self.parent));
                }
                content.visible = false;
            }
        }
    }
}

impl WebContent {
    fn new(parent: &NSView, main: MainThreadMarker) -> Self {
        // SAFETY: WKWebView is an NSView subclass. Only public WebKit selectors
        // are used, with retained ownership, an ephemeral store, and no host bridge.
        unsafe {
            let configuration: Retained<AnyObject> =
                msg_send_id![class!(WKWebViewConfiguration), new];
            let data_store: Retained<AnyObject> =
                msg_send_id![class!(WKWebsiteDataStore), nonPersistentDataStore];
            let _: () = msg_send![&*configuration, setWebsiteDataStore: &*data_store];
            let allocated: Allocated<NSView> = msg_send_id![class!(WKWebView), alloc];
            let web: Retained<NSView> =
                msg_send_id![allocated, initWithFrame: NSRect::ZERO configuration: &*configuration];
            web.setAppearance(NSAppearance::appearanceNamed(NSAppearanceNameAqua).as_deref());
            let host = NSView::initWithFrame(main.alloc(), NSRect::ZERO);
            host.setWantsLayer(true);
            let layer: Option<Retained<AnyObject>> = msg_send_id![&*host, layer];
            if let Some(layer) = layer {
                let _: () = msg_send![&*layer, setMasksToBounds: true];
            }
            host.addSubview(&web);
            parent.addSubview(&host);
            Self {
                host,
                web,
                html: String::new(),
                visible: false,
            }
        }
    }
}

impl Drop for InlinePreview {
    fn drop(&mut self) {
        self.content.take();
    }
}

impl Drop for WebContent {
    fn drop(&mut self) {
        unsafe {
            self.host.removeFromSuperview();
        }
    }
}

fn native_frame(rect: egui::Rect, bounds: NSRect, flipped: bool, scale: f64) -> NSRect {
    NSRect::new(
        NSPoint::new(
            bounds.origin.x + f64::from(rect.left()) * scale,
            if flipped {
                bounds.origin.y + f64::from(rect.top()) * scale
            } else {
                bounds.origin.y + bounds.size.height - f64::from(rect.bottom()) * scale
            },
        ),
        NSSize::new(
            f64::from(rect.width()) * scale,
            f64::from(rect.height()) * scale,
        ),
    )
}
