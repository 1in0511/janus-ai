use block2::RcBlock;
use eframe::egui;
use objc2::rc::Retained;
use objc2_app_kit::{
    NSView, NSWindow, NSWindowDidEndLiveResizeNotification, NSWindowDidEnterFullScreenNotification,
    NSWindowDidExitFullScreenNotification, NSWindowDidResizeNotification,
    NSWindowWillEnterFullScreenNotification, NSWindowWillExitFullScreenNotification,
    NSWindowWillStartLiveResizeNotification,
};
use objc2_foundation::{NSNotificationCenter, NSObject};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{
    io,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

/// Wakes the existing eframe renderer during AppKit's resize transactions.
/// Tokens are removed before eframe destroys its view; no delegate is replaced.
pub struct ResizeRepaint {
    observers: Vec<Retained<NSObject>>,
    animation: Arc<Mutex<Option<Instant>>>,
    window: Retained<NSWindow>,
    theme: std::cell::Cell<Option<egui::Theme>>,
}

impl ResizeRepaint {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
    ) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        let RawWindowHandle::AppKit(handle) = cc.window_handle()?.as_raw() else {
            return Err(io::Error::other("expected AppKit view").into());
        };
        // SAFETY: Called by eframe on the main thread. Borrowed native objects
        // remain owned by eframe; notification callbacks capture only Rust state.
        let view = unsafe { handle.ns_view.cast::<NSView>().as_ref() };
        let window = view
            .window()
            .ok_or_else(|| io::Error::other("missing native window"))?;
        let animation = Arc::new(Mutex::new(None));
        let mut observers = Vec::new();
        unsafe {
            let center = NSNotificationCenter::defaultCenter();
            for (name, running) in [
                (NSWindowWillEnterFullScreenNotification, Some(true)),
                (NSWindowWillExitFullScreenNotification, Some(true)),
                (NSWindowWillStartLiveResizeNotification, Some(true)),
                (NSWindowDidEnterFullScreenNotification, Some(false)),
                (NSWindowDidExitFullScreenNotification, Some(false)),
                (NSWindowDidEndLiveResizeNotification, Some(false)),
                (NSWindowDidResizeNotification, None),
            ] {
                let state = animation.clone();
                let context = cc.egui_ctx.clone();
                let block = RcBlock::new(move |_| {
                    if let Some(running) = running {
                        *state.lock().unwrap() = running.then(Instant::now);
                    }
                    context.request_repaint();
                });
                observers.push(center.addObserverForName_object_queue_usingBlock(
                    Some(name),
                    Some(&window),
                    None,
                    &block,
                ));
            }
        }
        Ok(Self {
            observers,
            animation,
            window,
            theme: std::cell::Cell::new(None),
        })
    }

    pub fn repaint(&self, context: &egui::Context) {
        let theme = context.theme();
        if self.theme.replace(Some(theme)) != Some(theme) {
            super::window::set_background(&self.window, context);
        }
        // A failed/cancelled system transition must not leave an endless redraw.
        if self
            .animation
            .lock()
            .unwrap()
            .is_some_and(|start| start.elapsed() < Duration::from_secs(3))
        {
            context.request_repaint_after(Duration::from_millis(16));
        }
    }
}

impl Drop for ResizeRepaint {
    fn drop(&mut self) {
        // SAFETY: App and tokens are created/dropped on the main thread.
        unsafe {
            let center = NSNotificationCenter::defaultCenter();
            for observer in &self.observers {
                center.removeObserver(observer);
            }
        }
    }
}
