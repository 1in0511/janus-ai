//! The window's size from the last run, so it opens the way it was left.
use serde::{Deserialize, Serialize};
use std::{fs, io, path::Path};

const FILE: &str = "window.json";
/// The smallest window the layout supports.
pub(crate) const MIN_SIZE: [f32; 2] = [900., 608.];
pub(crate) const DEFAULT_SIZE: [f32; 2] = [900., 650.];
/// Larger than any display; a size past it is not a real one.
const MAX_SIDE: f32 = 16_384.;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct WindowState {
    /// The inner size in points, while neither maximized nor full screen.
    pub size: [f32; 2],
    #[serde(default)]
    pub maximized: bool,
}

impl Default for WindowState {
    fn default() -> Self {
        Self {
            size: DEFAULT_SIZE,
            maximized: false,
        }
    }
}

impl WindowState {
    /// What the data folder remembers, or the default for a first start or a file
    /// that cannot be used.
    pub(crate) fn load(directory: &Path) -> Self {
        fs::read(directory.join(FILE))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Self>(&bytes).ok())
            .map(Self::bounded)
            .unwrap_or_default()
    }

    pub(crate) fn save(self, directory: &Path) -> io::Result<()> {
        fs::create_dir_all(directory)?;
        let path = directory.join(FILE);
        let partial = directory.join(format!("{FILE}.partial"));
        fs::write(
            &partial,
            serde_json::to_vec(&self.bounded()).map_err(io::Error::other)?,
        )?;
        fs::rename(partial, path)
    }

    fn bounded(self) -> Self {
        let side = |value: f32, min: f32, default: f32| {
            if value.is_finite() {
                value.clamp(min, MAX_SIDE)
            } else {
                default
            }
        };
        Self {
            size: [
                side(self.size[0], MIN_SIZE[0], DEFAULT_SIZE[0]),
                side(self.size[1], MIN_SIZE[1], DEFAULT_SIZE[1]),
            ],
            maximized: self.maximized,
        }
    }

    /// Follows the window as it is now: its size only while it is neither maximized nor
    /// full screen, so leaving either goes back to the size it had.
    ///
    /// `screen` is the content area in points, for systems that do not report where the
    /// window is (Wayland); `zoom` is the interface zoom, which points are divided by but
    /// the next launch does not start with.
    pub(crate) fn follow(
        &mut self,
        viewport: &eframe::egui::ViewportInfo,
        screen: eframe::egui::Vec2,
        zoom: f32,
    ) {
        // A minimized window reports neither its size nor, on Windows, being maximized.
        if viewport.minimized == Some(true) {
            return;
        }
        // macOS reports this only when the window opens, so a window that opened zoomed
        // would stay "maximized" for good; there its size is remembered as it is.
        let maximized = !cfg!(target_os = "macos") && viewport.maximized.unwrap_or(false);
        let fullscreen = viewport.fullscreen.unwrap_or(false);
        if !fullscreen {
            self.maximized = maximized;
        }
        let size = match viewport.inner_rect {
            Some(rect) => Some(rect.size()),
            None if cfg!(target_os = "linux") && screen.x > 0. && screen.y > 0. => Some(screen),
            None => None,
        };
        if let Some(size) = size
            && !maximized
            && !fullscreen
        {
            // Never remember more than the display holds.
            let size = match viewport.monitor_size {
                Some(monitor) => size.min(monitor),
                None => size,
            };
            let zoom = if zoom.is_finite() && zoom > 0. {
                zoom
            } else {
                1.
            };
            self.size = [size.x * zoom, size.y * zoom];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui;

    #[test]
    fn the_window_opens_as_it_was_left_within_sensible_bounds() {
        let directory = std::env::temp_dir().join(format!(
            "janus-window-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        assert_eq!(WindowState::load(&directory), WindowState::default());
        let mut state = WindowState::default();
        let screen = egui::vec2(1400., 900.);
        let mut viewport = egui::ViewportInfo {
            inner_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, screen)),
            monitor_size: Some(egui::vec2(1512., 982.)),
            maximized: Some(false),
            minimized: Some(false),
            fullscreen: Some(false),
            ..Default::default()
        };
        state.follow(&viewport, screen, 1.);
        assert_eq!(state.size, [1400., 900.]);
        // Zoomed in, the same window measures fewer points; the size is kept unzoomed.
        state.follow(
            &egui::ViewportInfo {
                inner_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1000., 600.),
                )),
                ..viewport.clone()
            },
            egui::vec2(1000., 600.),
            1.5,
        );
        assert_eq!(state.size, [1500., 900.]);
        // A window that does not say where it is (Wayland) is measured by its content.
        state.follow(
            &egui::ViewportInfo {
                inner_rect: None,
                ..viewport.clone()
            },
            screen,
            1.,
        );
        if cfg!(target_os = "linux") {
            assert_eq!(state.size, [1400., 900.]);
        }
        state.size = [1400., 900.];
        // Minimized: nothing it reports then is remembered.
        state.follow(
            &egui::ViewportInfo {
                inner_rect: None,
                minimized: Some(true),
                maximized: Some(false),
                ..viewport.clone()
            },
            egui::Vec2::ZERO,
            1.,
        );
        assert_eq!(state.size, [1400., 900.]);
        // Maximized or full screen: remembered as such, the size before it is kept.
        // macOS only says whether a window is zoomed when it opens, so there it is not.
        let maximized = !cfg!(target_os = "macos");
        viewport.maximized = Some(true);
        viewport.inner_rect = Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1512., 950.),
        ));
        state.follow(&viewport, screen, 1.);
        let expected = WindowState {
            size: if maximized {
                [1400., 900.]
            } else {
                [1512., 950.]
            },
            maximized,
        };
        assert_eq!(state, expected);
        state.follow(
            &egui::ViewportInfo {
                minimized: Some(true),
                maximized: Some(false),
                ..viewport.clone()
            },
            egui::Vec2::ZERO,
            1.,
        );
        assert_eq!(state, expected);
        viewport.maximized = Some(false);
        viewport.fullscreen = Some(true);
        state.follow(&viewport, screen, 1.);
        assert_eq!(state, expected);
        state.save(&directory).unwrap();
        assert_eq!(WindowState::load(&directory), state);
        // Too small, absurd or broken values fall back to what the layout supports.
        WindowState {
            size: [200., f32::NAN],
            maximized: false,
        }
        .save(&directory)
        .unwrap();
        assert_eq!(
            WindowState::load(&directory).size,
            [MIN_SIZE[0], DEFAULT_SIZE[1]]
        );
        fs::write(directory.join(FILE), "not json").unwrap();
        assert_eq!(WindowState::load(&directory), WindowState::default());
        fs::remove_dir_all(directory).unwrap();
    }
}
