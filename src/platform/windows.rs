use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows_sys::Win32::{
    System::LibraryLoader::GetModuleHandleW,
    UI::WindowsAndMessaging::{
        ICON_BIG, IMAGE_ICON, LR_SHARED, LoadImageW, SendMessageW, WM_SETICON,
    },
};

pub(crate) fn set_taskbar_icon(window: &impl HasWindowHandle) {
    let Ok(handle) = window.window_handle() else {
        return;
    };
    if let RawWindowHandle::Win32(handle) = handle.as_raw() {
        // eframe supplies ICON_SMALL. Keep ICON_BIG valid for the window's
        // lifetime by loading the shared icon from our executable's resources.
        unsafe {
            let module = GetModuleHandleW(std::ptr::null());
            let icon = LoadImageW(
                module,
                std::ptr::without_provenance(1),
                IMAGE_ICON,
                256,
                256,
                LR_SHARED,
            );
            if !icon.is_null() {
                SendMessageW(handle.hwnd.get() as _, WM_SETICON, ICON_BIG as _, icon as _);
            }
        }
    }
}
