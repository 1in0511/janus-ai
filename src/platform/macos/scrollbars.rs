use crate::ui::layout::scroll::{self, Region};
use eframe::egui;
use objc2::{ClassType, DeclaredClass, declare_class, msg_send_id, mutability, rc::Retained, sel};
use objc2_app_kit::{
    NSAppearance, NSAppearanceCustomization, NSAppearanceNameAqua, NSAppearanceNameDarkAqua,
    NSBorderType, NSClipView, NSControlSize, NSScrollElasticity, NSScrollView, NSScroller,
    NSScrollerKnobStyle, NSScrollerStyle, NSView, NSViewBoundsDidChangeNotification,
};
use objc2_foundation::{
    MainThreadMarker, NSNotification, NSNotificationCenter, NSObject, NSPoint, NSRect, NSSize,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{cell::Cell, collections::HashMap, error::Error, io};

declare_class!(
    struct ScrollerHost;

    // SAFETY: NSScrollView permits subclassing. Only hit testing is narrowed,
    // so the transparent document never consumes clicks meant for egui.
    unsafe impl ClassType for ScrollerHost {
        type Super = NSScrollView;
        type Mutability = mutability::MainThreadOnly;
        const NAME: &'static str = "JanusScrollerHost";
    }

    impl DeclaredClass for ScrollerHost {
        type Ivars = ();
    }

    unsafe impl ScrollerHost {
        #[method_id(hitTest:)]
        fn hit_test(&self, point: NSPoint) -> Option<Retained<NSView>> {
            // SAFETY: AppKit calls hitTest on the main thread. Let its native
            // overlay visibility and tracking decide whether the bar is hit.
            unsafe {
                let hit: Option<Retained<NSView>> = msg_send_id![super(self), hitTest: point];
                match (hit, self.verticalScroller()) {
                    (Some(hit), Some(scroller)) if hit.isDescendantOf(&scroller) => Some(hit),
                    _ => None,
                }
            }
        }
    }
);

declare_class!(
    struct ScrollDocument;

    // SAFETY: NSView permits subclassing. This view is main-thread-only, has no
    // custom destructor, and changes only the document's coordinate direction.
    unsafe impl ClassType for ScrollDocument {
        type Super = NSView;
        type Mutability = mutability::MainThreadOnly;
        const NAME: &'static str = "JanusScrollDocument";
    }

    impl DeclaredClass for ScrollDocument {
        type Ivars = ();
    }

    unsafe impl ScrollDocument {
        #[method(isFlipped)]
        fn is_flipped(&self) -> bool {
            true
        }
    }
);

struct ObserverState {
    context: egui::Context,
    id: egui::Id,
    clip: Retained<NSClipView>,
    syncing: Cell<bool>,
    scale: Cell<f64>,
    last_origin: Cell<f64>,
}

declare_class!(
    struct ScrollObserver;

    // SAFETY: NSObject has no subclassing requirements. Notifications and all
    // access to the retained clip view stay on AppKit's main thread.
    unsafe impl ClassType for ScrollObserver {
        type Super = NSObject;
        type Mutability = mutability::MainThreadOnly;
        const NAME: &'static str = "JanusScrollObserver";
    }

    impl DeclaredClass for ScrollObserver {
        type Ivars = ObserverState;
    }

    unsafe impl ScrollObserver {
        #[method(boundsChanged:)]
        fn bounds_changed(&self, _notification: &NSNotification) {
            let state = self.ivars();
            let origin = state.clip.bounds().origin.y;
            let previous = state.last_origin.replace(origin);
            if !state.syncing.get() && (origin - previous).abs() > 0.01 {
                let offset = (origin / state.scale.get()) as f32;
                if offset.is_finite() {
                    scroll::request_offset(&state.context, state.id, offset.max(0.));
                }
            }
        }
    }
);

struct NativeScroll {
    view: Retained<ScrollerHost>,
    document: Retained<ScrollDocument>,
    observer: Retained<ScrollObserver>,
    previous_offset: f32,
}

impl NativeScroll {
    fn new(context: &egui::Context, id: egui::Id, mtm: MainThreadMarker) -> Self {
        // SAFETY: All objects are created on the main thread, with initialized
        // Rust ivars. The scroll view owns its native document and clip views.
        unsafe {
            let view = mtm.alloc::<ScrollerHost>().set_ivars(());
            let view: Retained<ScrollerHost> =
                msg_send_id![super(view), initWithFrame: NSRect::ZERO];
            view.setBorderType(NSBorderType::NSNoBorder);
            view.setDrawsBackground(false);
            view.setHasHorizontalScroller(false);
            view.setHasVerticalScroller(true);
            view.setAutohidesScrollers(true);
            view.setScrollsDynamically(true);
            view.setHorizontalScrollElasticity(NSScrollElasticity::None);
            view.setVerticalScrollElasticity(NSScrollElasticity::None);
            view.setAutomaticallyAdjustsContentInsets(false);
            view.setWantsLayer(true);

            let document = mtm.alloc::<ScrollDocument>().set_ivars(());
            let document: Retained<ScrollDocument> =
                msg_send_id![super(document), initWithFrame: NSRect::ZERO];
            view.setDocumentView(Some(&document));
            let clip = view.contentView();
            clip.setDrawsBackground(false);
            clip.setAutomaticallyAdjustsContentInsets(false);
            clip.setPostsBoundsChangedNotifications(true);

            let observer = mtm.alloc::<ScrollObserver>().set_ivars(ObserverState {
                context: context.clone(),
                id,
                clip,
                syncing: Cell::new(true),
                scale: Cell::new(1.),
                last_origin: Cell::new(0.),
            });
            let observer: Retained<ScrollObserver> = msg_send_id![super(observer), init];
            NSNotificationCenter::defaultCenter().addObserver_selector_name_object(
                &observer,
                sel!(boundsChanged:),
                Some(NSViewBoundsDidChangeNotification),
                Some(&observer.ivars().clip),
            );
            Self {
                view,
                document,
                observer,
                previous_offset: f32::NAN,
            }
        }
    }

    fn sync(&mut self, region: &Region, parent: &NSView, context: &egui::Context) {
        let state = self.observer.ivars();
        state.syncing.set(true);
        let bounds = parent.bounds();
        let scale = bounds.size.width / f64::from(context.screen_rect().width().max(1.));
        state.scale.set(scale);

        // SAFETY: This bridge and all its AppKit views live on the main thread.
        // The narrow transparent NSScrollView handles only the scrollbar strip;
        // egui retains layout, wheel handling, and the authoritative scroll offset.
        unsafe {
            let mtm = MainThreadMarker::from(self.view.as_ref());
            let style = NSScroller::preferredScrollerStyle(mtm);
            let width = NSScroller::scrollerWidthForControlSize_scrollerStyle(
                NSControlSize::Regular,
                style,
                mtm,
            ) + 1.;
            self.view.setScrollerStyle(style);
            let (appearance, knobs) = match context.theme() {
                egui::Theme::Light => (NSAppearanceNameAqua, NSScrollerKnobStyle::Dark),
                egui::Theme::Dark => (NSAppearanceNameDarkAqua, NSScrollerKnobStyle::Light),
            };
            let appearance = NSAppearance::appearanceNamed(appearance);
            self.view.setAppearance(appearance.as_deref());
            self.view.setScrollerKnobStyle(knobs);
            self.view.setFrame(native_frame(
                region.rect,
                bounds,
                parent.isFlipped(),
                scale,
                width,
            ));
            self.document.setFrameSize(NSSize::new(
                state.clip.bounds().size.width.max(1.),
                f64::from(region.content_height) * scale,
            ));
            state
                .clip
                .scrollToPoint(NSPoint::new(0., f64::from(region.offset) * scale));
            self.view.reflectScrolledClipView(&state.clip);
            state.last_origin.set(state.clip.bounds().origin.y);
            state.syncing.set(false);
            if style == NSScrollerStyle::Overlay
                && self.previous_offset.is_finite()
                && (self.previous_offset - region.offset).abs() > 0.1
            {
                self.view.flashScrollers();
            }
        }
        self.previous_offset = region.offset;
    }
}

impl Drop for NativeScroll {
    fn drop(&mut self) {
        // SAFETY: Remove the observer before releasing its state, and detach the
        // native strip before its egui region disappears or the app closes.
        unsafe {
            NSNotificationCenter::defaultCenter().removeObserver(&self.observer);
            self.view.removeFromSuperview();
        }
    }
}

fn native_frame(rect: egui::Rect, bounds: NSRect, flipped: bool, scale: f64, width: f64) -> NSRect {
    let y = if flipped {
        bounds.origin.y + f64::from(rect.top()) * scale
    } else {
        bounds.origin.y + bounds.size.height - f64::from(rect.bottom()) * scale
    };
    NSRect::new(
        NSPoint::new(bounds.origin.x + f64::from(rect.right()) * scale - width, y),
        NSSize::new(width, f64::from(rect.height()) * scale),
    )
}

pub struct NativeScrollbars {
    parent: Retained<NSView>,
    context: egui::Context,
    views: HashMap<egui::Id, NativeScroll>,
    mtm: MainThreadMarker,
}

impl NativeScrollbars {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Result<Self, Box<dyn Error + Send + Sync>> {
        let mtm = MainThreadMarker::new()
            .ok_or_else(|| io::Error::other("native scrollbars require the main thread"))?;
        let handle = cc.window_handle()?;
        let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
            return Err(io::Error::other("expected an AppKit view for native scrollbars").into());
        };
        // SAFETY: eframe lends a live NSView. Retaining it keeps the bridge's
        // parent valid until the app drops the bridge; no pointer escapes.
        let parent = unsafe { Retained::retain(handle.ns_view.cast::<NSView>().as_ptr()) }
            .ok_or_else(|| io::Error::other("missing native content view"))?;
        Ok(Self::attach(parent, cc.egui_ctx.clone(), mtm))
    }

    fn attach(parent: Retained<NSView>, context: egui::Context, mtm: MainThreadMarker) -> Self {
        scroll::enable_native(&context, true);
        Self {
            parent,
            context,
            views: HashMap::new(),
            mtm,
        }
    }

    pub fn sync(&mut self, context: &egui::Context, unobstructed: bool) {
        let popup_open = context.memory(|memory| memory.any_popup_open());
        let regions: Vec<_> = scroll::take_regions(context)
            .into_iter()
            .filter(|region| !popup_open || region.layer.order == egui::Order::Foreground)
            .collect();
        self.views
            .retain(|id, _| unobstructed && regions.iter().any(|region| region.id == *id));
        if !unobstructed {
            return;
        }
        for region in regions {
            let view = self.views.entry(region.id).or_insert_with(|| {
                let native = NativeScroll::new(context, region.id, self.mtm);
                // SAFETY: Both views are main-thread AppKit views. The parent
                // retains its subview; NativeScroll detaches it on drop.
                unsafe { self.parent.addSubview(&native.view) };
                native
            });
            view.sync(&region, &self.parent, context);
        }
    }

    pub fn begin_frame(&self, context: &egui::Context) {
        let _ = scroll::take_regions(context);
        // SAFETY: The bridge is main-thread-only. System settings select overlay
        // or persistent scrollers; only the latter need reserved layout space.
        let reserved_width = unsafe {
            let style = NSScroller::preferredScrollerStyle(self.mtm);
            if style == NSScrollerStyle::Legacy {
                let scale = self.parent.bounds().size.width
                    / f64::from(context.screen_rect().width().max(1.));
                ((NSScroller::scrollerWidthForControlSize_scrollerStyle(
                    NSControlSize::Regular,
                    style,
                    self.mtm,
                ) + 1.)
                    / scale) as f32
            } else {
                0.
            }
        };
        scroll::reserve_native_width(context, reserved_width);
    }
}

impl Drop for NativeScrollbars {
    fn drop(&mut self) {
        self.views.clear();
        scroll::enable_native(&self.context, false);
    }
}
