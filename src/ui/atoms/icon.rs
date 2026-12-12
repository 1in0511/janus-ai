use eframe::egui::{self, Color32, Pos2, Rect, Vec2};

macro_rules! icon_svg {
    ($paths:literal) => {
        concat!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24"
viewBox="0 0 24 24" fill="none" stroke="white" stroke-width="1.8"
stroke-linecap="round" stroke-linejoin="round">"#,
            $paths,
            "</svg>"
        )
        .as_bytes()
    };
}

#[derive(Clone, Copy)]
pub(crate) enum Icon {
    Attach,
    ChevronLeft,
    ChevronRight,
    ChevronUp,
    ChevronDown,
    Sidebar,
    New,
    Settings,
    Send,
    Stop,
    Copy,
    Check,
    Edit,
    Trash,
    Retry,
    Undo,
    Folder,
    Close,
    Terminal,
    Document,
    ImageFile,
    TextFile,
    CodeFile,
    PdfFile,
    Sparkle,
    Pin,
    Branch,
    Globe,
    Eye,
    Clock,
}

impl Icon {
    pub(crate) fn svg(self) -> (&'static str, &'static [u8]) {
        match self {
            Self::ChevronLeft => (
                "bytes://icons/chevron-left.svg",
                icon_svg!(r#"<path d="m14.5 6-6 6 6 6"/>"#),
            ),
            Self::ChevronRight => (
                "bytes://icons/chevron-right.svg",
                icon_svg!(r#"<path d="m9.5 6 6 6-6 6"/>"#),
            ),
            Self::ChevronUp => (
                "bytes://icons/chevron-up.svg",
                icon_svg!(r#"<path d="m6 14.5 6-6 6 6"/>"#),
            ),
            Self::ChevronDown => (
                "bytes://icons/chevron-down.svg",
                icon_svg!(r#"<path d="m6 9.5 6 6 6-6"/>"#),
            ),
            Self::Attach => (
                "bytes://icons/attach.svg",
                icon_svg!(
                    r#"<path d="m8 12 6.8-6.8a3.4 3.4 0 0 1 4.8 4.8L10 19.6a5 5 0 0 1-7-7L13 2.6M6.5 13.5l8.2-8.2"/>"#
                ),
            ),
            Self::Trash => (
                "bytes://icons/trash.svg",
                icon_svg!(
                    r#"<path d="M3 6h18M9 6V4a1 1 0 0 1 1-1h4a1 1 0 0 1 1 1v2M5 6l1 14a1 1 0 0 0 1 1h10a1 1 0 0 0 1-1l1-14M10 10v7M14 10v7"/>"#
                ),
            ),
            Self::Terminal => (
                "bytes://icons/terminal.svg",
                icon_svg!(r#"<path d="m4 7 6 5-6 5M12 19h8"/>"#),
            ),
            Self::Document => (
                "bytes://icons/document.svg",
                icon_svg!(
                    r#"<path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8Z"/><path d="M14 2v6h6"/>"#
                ),
            ),
            Self::ImageFile => (
                "bytes://icons/image-file.svg",
                icon_svg!(
                    r#"<rect x="3" y="3" width="18" height="18" rx="3"/><circle cx="8" cy="8" r="1.5"/><path d="m3 16 5-5 4 4 3-3 6 6"/>"#
                ),
            ),
            Self::TextFile => (
                "bytes://icons/text-file.svg",
                icon_svg!(
                    r#"<path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8Z"/><path d="M14 2v6h6M8 12h8M8 16h8M8 19h5"/>"#
                ),
            ),
            Self::CodeFile => (
                "bytes://icons/code-file.svg",
                icon_svg!(
                    r#"<path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8Z"/><path d="M14 2v6h6m-10 5-3 3 3 3m4-6 3 3-3 3"/>"#
                ),
            ),
            Self::PdfFile => (
                "bytes://icons/pdf-file.svg",
                icon_svg!(
                    r#"<path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8Z"/><path d="M14 2v6h6"/><path d="M6.5 18v-5h1.3a1.3 1.3 0 0 1 0 2.6H6.5m4.8 2.4v-5h.6a2.5 2.5 0 0 1 0 5h-.6m5.2 0v-5H19m-2.5 2.5h2" stroke-width="1.2"/>"#
                ),
            ),
            Self::Sparkle => (
                "bytes://icons/sparkle.svg",
                icon_svg!(
                    r#"<path d="m12 2 2.4 7.2L22 12l-7.6 2.8L12 22l-2.4-7.2L2 12l7.6-2.8Z" fill="white" stroke="none"/>"#
                ),
            ),
            Self::Pin => (
                "bytes://icons/pin.svg",
                icon_svg!(r#"<path d="M12 16v6M8 3h8M9.5 3v6L6 13v3h12v-3l-3.5-4V3"/>"#),
            ),
            Self::Branch => (
                "bytes://icons/branch.svg",
                icon_svg!(
                    r#"<circle cx="6" cy="5" r="2"/><circle cx="6" cy="19" r="2"/><circle cx="18" cy="6" r="2"/><path d="M6 7v10M18 8v1a5 5 0 0 1-5 5H9a3 3 0 0 0-3 3"/>"#
                ),
            ),
            Self::Globe => (
                "bytes://icons/globe.svg",
                icon_svg!(
                    r#"<circle cx="12" cy="12" r="9"/><path d="M3 12h18M12 3a14 14 0 0 1 0 18M12 3a14 14 0 0 0 0 18"/>"#
                ),
            ),
            Self::Eye => (
                "bytes://icons/eye.svg",
                icon_svg!(
                    r#"<path d="M2.5 12S6 5.5 12 5.5 21.5 12 21.5 12 18 18.5 12 18.5 2.5 12 2.5 12z"/><circle cx="12" cy="12" r="3"/>"#
                ),
            ),
            Self::Clock => (
                "bytes://icons/clock.svg",
                icon_svg!(r#"<circle cx="12" cy="12" r="8.5"/><path d="M12 7.5V12l3 2"/>"#),
            ),
            Self::Check => (
                "bytes://icons/check.svg",
                icon_svg!(r#"<path d="m5 12 4.5 4.5L19 7"/>"#),
            ),
            Self::Close => (
                "bytes://icons/close.svg",
                icon_svg!(r#"<path d="m8 8 8 8M16 8l-8 8"/>"#),
            ),
            Self::Folder => (
                "bytes://icons/folder.svg",
                icon_svg!(
                    r#"<path d="M3 7a2 2 0 0 1 2-2h5l2 2h7a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2Z"/>"#
                ),
            ),
            Self::Sidebar => (
                "bytes://icons/sidebar.svg",
                icon_svg!(
                    r#"<rect x="3" y="4.75" width="18" height="14.5" rx="2.75"/><path d="M9.25 5.5v13"/>"#
                ),
            ),
            Self::New => (
                "bytes://icons/new.svg",
                icon_svg!(
                    r#"<path d="M11.25 4.5H6.5A2.5 2.5 0 0 0 4 7v10.5A2.5 2.5 0 0 0 6.5 20H17a2.5 2.5 0 0 0 2.5-2.5v-5"/><path d="M15.7 4.4a1.9 1.9 0 0 1 2.7 2.7l-7.4 7.4-3.8 1.1 1.1-3.8Z"/><path d="m14.5 5.6 2.7 2.7"/>"#
                ),
            ),
            Self::Settings => (
                "bytes://icons/settings.svg",
                icon_svg!(
                    r#"<path d="M12.00 2.75C12.72 2.75 13.54 3.43 14.17 3.89C14.80 4.34 15.15 5.10 15.77 5.46C16.40 5.82 17.23 5.74 17.94 6.06C18.65 6.38 19.65 6.75 20.01 7.38C20.37 8.00 20.19 9.06 20.11 9.83C20.04 10.60 19.55 11.28 19.55 12.00C19.55 12.72 20.04 13.40 20.11 14.17C20.19 14.94 20.37 16.00 20.01 16.63C19.65 17.25 18.65 17.62 17.94 17.94C17.23 18.26 16.40 18.18 15.77 18.54C15.15 18.90 14.80 19.66 14.17 20.11C13.54 20.57 12.72 21.25 12.00 21.25C11.28 21.25 10.46 20.57 9.83 20.11C9.20 19.66 8.85 18.90 8.23 18.54C7.60 18.18 6.77 18.26 6.06 17.94C5.35 17.62 4.35 17.25 3.99 16.63C3.63 16.00 3.81 14.94 3.89 14.17C3.96 13.40 4.45 12.72 4.45 12.00C4.45 11.28 3.96 10.60 3.89 9.83C3.81 9.06 3.63 8.00 3.99 7.37C4.35 6.75 5.35 6.38 6.06 6.06C6.77 5.74 7.60 5.82 8.22 5.46C8.85 5.10 9.20 4.34 9.83 3.89C10.46 3.43 11.28 2.75 12.00 2.75Z"/><circle cx="12" cy="12" r="3.1"/>"#
                ),
            ),
            Self::Send => (
                "bytes://icons/send.svg",
                icon_svg!(r#"<path d="M12 18.75V5.25M6.25 10.75 12 5l5.75 5.75"/>"#),
            ),
            Self::Stop => (
                "bytes://icons/stop.svg",
                icon_svg!(
                    r#"<rect x="6.5" y="6.5" width="11" height="11" rx="2" fill="white" stroke="none"/>"#
                ),
            ),
            Self::Copy => (
                "bytes://icons/copy.svg",
                icon_svg!(
                    r#"<rect x="8.25" y="8.25" width="12.5" height="12.5" rx="2.25"/><path d="M15.75 5.25v-.5a2 2 0 0 0-2-2h-9a2 2 0 0 0-2 2v9a2 2 0 0 0 2 2h.5"/>"#
                ),
            ),
            Self::Edit => (
                "bytes://icons/edit.svg",
                icon_svg!(
                    r#"<path d="m15.75 4.25 4 4M4 20l4.5-1 11-11a2.83 2.83 0 0 0-4-4l-11 11Z"/>"#
                ),
            ),
            Self::Undo => (
                "bytes://icons/undo.svg",
                icon_svg!(
                    r#"<path d="M9 14 4 9l5-5"/><path d="M4 9h10.5a5.5 5.5 0 0 1 0 11H11"/>"#
                ),
            ),
            Self::Retry => (
                "bytes://icons/retry.svg",
                icon_svg!(
                    r#"<path d="M20 4.5v5.75h-5.75"/><path d="M19.4 9a7.75 7.75 0 1 0 .2 6.5"/>"#
                ),
            ),
        }
    }
}

pub(crate) fn draw_icon(ui: &egui::Ui, icon: Icon, center: Pos2, color: Color32) {
    draw_icon_sized(ui, icon, center, color, 20.);
}

pub(super) fn draw_icon_sized(ui: &egui::Ui, icon: Icon, center: Pos2, color: Color32, size: f32) {
    let (uri, svg) = icon.svg();
    egui::Image::from_bytes(uri, svg)
        .tint(color)
        .paint_at(ui, Rect::from_center_size(center, Vec2::splat(size)));
}
