use crate::ui::content::PreviewRequest;
use block2::Block;
use eframe::egui;
use objc2::{
    ClassType, DeclaredClass, class, declare_class, msg_send, msg_send_id, mutability,
    rc::{Allocated, Retained},
    runtime::AnyObject,
};
use objc2_app_kit::{NSAppearance, NSAppearanceCustomization, NSAppearanceNameAqua, NSView};
use objc2_foundation::{MainThreadMarker, NSObject, NSPoint, NSRect, NSSize, NSString, NSURL};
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
    /// The web view holds its navigation delegate weakly.
    _navigation: Retained<PreviewNavigation>,
    html: String,
    visible: bool,
}

declare_class!(
    /// Keeps the preview on the page it was given, as the Linux and Windows previews
    /// do: a link, a `<meta http-equiv="refresh">` or a script setting `location` would
    /// otherwise load any address inside Janus, with whatever the page put in it.
    struct PreviewNavigation;

    // SAFETY: NSObject permits subclassing. The delegate holds no state, so any thread
    // may hold it; WebKit asks its questions on the main thread.
    unsafe impl ClassType for PreviewNavigation {
        type Super = NSObject;
        type Mutability = mutability::InteriorMutable;
        const NAME: &'static str = "JanusPreviewNavigation";
    }

    impl DeclaredClass for PreviewNavigation {
        type Ivars = ();
    }

    unsafe impl PreviewNavigation {
        #[method(webView:decidePolicyForNavigationAction:decisionHandler:)]
        fn decide(&self, _web: &AnyObject, action: &AnyObject, handler: &Block<dyn Fn(isize)>) {
            // SAFETY: WebKit passes a live WKNavigationAction, whose request and URL are
            // read with their public getters.
            let scheme = unsafe {
                let request: Option<Retained<AnyObject>> = msg_send_id![action, request];
                let url: Option<Retained<NSURL>> =
                    request.and_then(|request| msg_send_id![&*request, URL]);
                url.map(|url| url.scheme().map(|scheme| scheme.to_string()))
            };
            // The page loaded from a string is about:blank, and a link to one of its own
            // anchors adds a fragment to it, spelt differently by macOS versions; no
            // about: page reaches the network.
            let allowed = scheme.is_none_or(|scheme| {
                scheme.is_some_and(|scheme| scheme.eq_ignore_ascii_case("about"))
            });
            // WKNavigationActionPolicyCancel is 0, WKNavigationActionPolicyAllow 1.
            handler.call((isize::from(allowed),));
        }
    }
);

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
                // network, and the navigation delegate keeps it on this page.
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
            let navigation: Retained<PreviewNavigation> =
                msg_send_id![PreviewNavigation::alloc(), init];
            let _: () = msg_send![&*web, setNavigationDelegate: &*navigation];
            host.addSubview(&web);
            parent.addSubview(&host);
            Self {
                host,
                web,
                _navigation: navigation,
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

#[cfg(test)]
mod tests {
    use super::*;
    use block2::RcBlock;
    use std::{cell::Cell, rc::Rc};

    declare_class!(
        /// A navigation action as WebKit passes one, with only its request.
        struct Action;

        // SAFETY: NSObject permits subclassing; the URL is set once, at creation.
        unsafe impl ClassType for Action {
            type Super = NSObject;
            type Mutability = mutability::InteriorMutable;
            const NAME: &'static str = "JanusTestNavigationAction";
        }

        impl DeclaredClass for Action {
            type Ivars = Retained<NSURL>;
        }

        unsafe impl Action {
            #[method_id(request)]
            fn request(&self) -> Retained<AnyObject> {
                // SAFETY: NSURLRequest makes a request from any URL.
                unsafe { msg_send_id![class!(NSURLRequest), requestWithURL: &**self.ivars()] }
            }
        }
    );

    fn decision(address: &str) -> isize {
        // SAFETY: plain allocations and the delegate's own selector, with arguments of
        // the types WebKit passes.
        unsafe {
            let navigation: Retained<PreviewNavigation> =
                msg_send_id![PreviewNavigation::alloc(), init];
            let url = NSURL::URLWithString(&NSString::from_str(address)).unwrap();
            let action: Retained<Action> =
                msg_send_id![super(Action::alloc().set_ivars(url)), init];
            let decided = Rc::new(Cell::new(-1));
            let block = RcBlock::new({
                let decided = decided.clone();
                move |policy: isize| decided.set(policy)
            });
            let _: () = msg_send![&*navigation, webView: &*action, decidePolicyForNavigationAction: &*action, decisionHandler: &*block];
            decided.get()
        }
    }

    #[test]
    fn the_preview_stays_on_its_own_page() {
        assert_eq!(decision("about:blank"), 1);
        assert_eq!(decision("about:blank#results"), 1);
        assert_eq!(decision("https://example.com/collect?data=secret"), 0);
        assert_eq!(decision("file:///etc/passwd"), 0);
        assert_eq!(decision("javascript:alert(1)"), 0);
    }
}
