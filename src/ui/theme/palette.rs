use eframe::egui::{self, Color32};

#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Palette {
    pub main: Color32,
    pub sidebar: Color32,
    pub input: Color32,
    pub text: Color32,
    pub muted: Color32,
    pub border: Color32,
    pub hover: Color32,
    pub pressed: Color32,
    pub accent: Color32,
    pub radius: u8,
    pub customized: bool,
}

impl Default for Palette {
    fn default() -> Self {
        Self {
            main: super::MAIN_FILL,
            sidebar: super::SIDEBAR_FILL,
            input: super::INPUT_FILL,
            text: Color32::from_gray(60),
            muted: Color32::from_gray(130),
            border: super::CONTENT_LINE,
            hover: super::CONTROL_HOVER_FILL,
            pressed: super::CONTROL_PRESSED_FILL,
            accent: Color32::BLACK,
            radius: super::BUTTON_CORNER_RADIUS,
            customized: false,
        }
    }
}

impl Palette {
    pub(crate) fn of(theme: egui::Theme) -> Self {
        match theme {
            egui::Theme::Light => Self::default(),
            egui::Theme::Dark => Self::dark(),
        }
    }

    /// Dark grays, with the light palette's tonal steps mapped onto them.
    fn dark() -> Self {
        Self {
            main: Color32::from_gray(33),
            sidebar: Color32::from_gray(24),
            input: Color32::from_gray(47),
            text: Color32::from_gray(228),
            muted: Color32::from_gray(150),
            border: Color32::from_gray(62),
            // Premultiplied in gamma space, as egui blends; `from_white_alpha`
            // goes through linear space and comes out several times brighter.
            hover: Color32::from_rgba_premultiplied(10, 10, 10, 10),
            pressed: Color32::from_rgba_premultiplied(18, 18, 18, 18),
            accent: Color32::from_gray(236),
            radius: super::BUTTON_CORNER_RADIUS,
            customized: true,
        }
    }

    /// Preserve the built-in tonal hierarchy while using the extension's colors.
    pub(crate) fn neutral(self, shade: u8) -> Color32 {
        if !self.customized {
            return Color32::from_gray(shade);
        }
        let stops = [
            (0, self.text),
            (60, self.text),
            (130, self.muted),
            (232, self.border),
            (245, self.input),
            (249, self.sidebar),
            (255, self.main),
        ];
        let pair = stops.windows(2).find(|pair| shade <= pair[1].0).unwrap();
        let amount = f32::from(shade - pair[0].0) / f32::from(pair[1].0 - pair[0].0);
        pair[0].1.lerp_to_gamma(pair[1].1, amount)
    }

    pub(crate) fn on_accent(self) -> Color32 {
        let contrast = |color| contrast(self.accent, color);
        let foreground = if contrast(self.main) >= contrast(self.text) {
            self.main
        } else {
            self.text
        };
        if contrast(foreground) >= 4.5 {
            foreground
        } else if luminance(self.accent) > 0.179 {
            Color32::BLACK
        } else {
            Color32::WHITE
        }
    }

    pub(crate) fn accent_fill(self, pressed: bool, highlighted: bool) -> Color32 {
        let amount = if pressed {
            55. / 255.
        } else if highlighted {
            35. / 255.
        } else {
            0.
        };
        self.accent.lerp_to_gamma(self.on_accent(), amount)
    }

    pub(crate) fn energy(self, ratio: f32) -> Color32 {
        let (low, high) = if self.customized {
            (self.muted, self.accent)
        } else {
            (
                Color32::from_rgb(167, 174, 180),
                Color32::from_rgb(42, 49, 57),
            )
        };
        low.lerp_to_gamma(high, ratio.clamp(0., 1.))
    }

    pub(crate) fn error_text(self) -> Color32 {
        self.semantic(super::ERROR_TEXT)
    }

    pub(crate) fn success_text(self) -> Color32 {
        self.semantic(super::SUCCESS_TEXT)
    }

    pub(crate) fn diff_added_text(self) -> Color32 {
        self.semantic(super::DIFF_ADDED_TEXT)
    }

    pub(crate) fn diff_removed_text(self) -> Color32 {
        self.semantic(super::DIFF_REMOVED_TEXT)
    }

    fn semantic(self, color: Color32) -> Color32 {
        if !self.customized || contrast(color, self.main) >= 4.5 {
            return color;
        }
        let target = if luminance(self.main) > 0.179 {
            Color32::BLACK
        } else {
            Color32::WHITE
        };
        // Retain the status hue, adjusting only as far as needed for legibility.
        (1..=20)
            .map(|step| color.lerp_to_gamma(target, step as f32 / 20.))
            .find(|color| contrast(*color, self.main) >= 4.5)
            .unwrap_or(target)
    }

    pub(crate) fn code_background(self) -> Color32 {
        if self.customized {
            self.main.lerp_to_gamma(self.input, 0.5)
        } else {
            Color32::from_gray(248)
        }
    }

    pub(crate) fn diff_added_background(self) -> Color32 {
        if self.customized {
            self.main.lerp_to_gamma(self.diff_added_text(), 0.1)
        } else {
            super::DIFF_ADDED_BACKGROUND
        }
    }

    pub(crate) fn diff_removed_background(self) -> Color32 {
        if self.customized {
            self.main.lerp_to_gamma(self.diff_removed_text(), 0.1)
        } else {
            super::DIFF_REMOVED_BACKGROUND
        }
    }

    /// Behind text that the find bar matched; the text keeps its own color on it.
    pub(crate) fn find_match(self) -> Color32 {
        let yellow = Color32::from_rgb(255, 200, 0);
        if self.customized {
            self.main.lerp_to_gamma(yellow, 0.35)
        } else {
            self.main.lerp_to_gamma(yellow, 0.45)
        }
    }
}

fn luminance(color: Color32) -> f32 {
    let color = egui::Rgba::from(color);
    0.2126 * color.r() + 0.7152 * color.g() + 0.0722 * color.b()
}

fn contrast(a: Color32, b: Color32) -> f32 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

pub(crate) fn palette(context: &egui::Context) -> Palette {
    Palette::of(context.theme())
}
