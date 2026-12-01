use objc2_app_kit::{
    NSAppearance, NSAppearanceCustomization, NSAppearanceNameAqua, NSColor, NSToolbar,
    NSToolbarDisplayMode, NSView, NSViewLayerContentsPlacement, NSViewLayerContentsRedrawPolicy,
    NSWindowStyleMask, NSWindowTitleVisibility, NSWindowToolbarStyle,
};
use objc2_foundation::{MainThreadMarker, ns_string};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{error::Error, io};

pub fn apply_window_style(
    context: &eframe::CreationContext<'_>,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let main_thread = MainThreadMarker::new()
        .ok_or_else(|| io::Error::other("macOS window styling requires the main thread"))?;
    let window_handle = context.window_handle()?;
    let RawWindowHandle::AppKit(handle) = window_handle.as_raw() else {
        return Err(io::Error::other("expected an AppKit window handle").into());
    };

    // SAFETY: eframe lends us its live NSView for the duration of the creation
    // callback. AppKit access stays on the main thread and no raw pointer escapes.
    let view = unsafe { handle.ns_view.cast::<NSView>().as_ref() };
    // glutin already owns a layer-backed OpenGL view. AppKit's default layer
    // placement stretches the last drawable while fullscreen changes its bounds.
    // Keep that drawable at native scale until the next frame replaces it.
    unsafe {
        view.setLayerContentsRedrawPolicy(
            NSViewLayerContentsRedrawPolicy::NSViewLayerContentsRedrawDuringViewResize,
        );
        view.setLayerContentsPlacement(NSViewLayerContentsPlacement::TopLeft);
    }
    let window = view
        .window()
        .ok_or_else(|| io::Error::other("the native view is not attached to a window"))?;

    if !window.styleMask().contains(NSWindowStyleMask::FullScreen) {
        window.setStyleMask(
            NSWindowStyleMask::Titled
                | NSWindowStyleMask::Closable
                | NSWindowStyleMask::Miniaturizable
                | NSWindowStyleMask::Resizable
                | NSWindowStyleMask::FullSizeContentView
                | NSWindowStyleMask::UnifiedTitleAndToolbar,
        );
    }

    // SAFETY: These typed AppKit selectors are available on the app's macOS 12+
    // deployment target. All objects belong to the main thread. NSWindow retains
    // its toolbar; we leave ownership of the window and rendering view to eframe.
    unsafe {
        let appearance = NSAppearance::appearanceNamed(NSAppearanceNameAqua);
        window.setAppearance(appearance.as_deref());
        let toolbar = window.toolbar().unwrap_or_else(|| {
            NSToolbar::initWithIdentifier(main_thread.alloc(), ns_string!("MainToolbar"))
        });
        toolbar.setDisplayMode(NSToolbarDisplayMode::IconOnly);
        toolbar.setShowsBaselineSeparator(false);
        window.setToolbar(Some(&toolbar));
        window.setToolbarStyle(NSWindowToolbarStyle::Unified);
        let [red, green, blue, _] = context
            .egui_ctx
            .style()
            .visuals
            .panel_fill
            .to_normalized_gamma_f32();
        let background = NSColor::colorWithSRGBRed_green_blue_alpha(
            f64::from(red),
            f64::from(green),
            f64::from(blue),
            1.,
        );
        window.setBackgroundColor(Some(&background));
    }
    window.setOpaque(true);
    window.setTitleVisibility(NSWindowTitleVisibility::NSWindowTitleHidden);
    window.setTitlebarAppearsTransparent(true);
    window.setMovableByWindowBackground(false);
    window.setHasShadow(true);
    Ok(())
}
