//! The document readers of Janus, as a Rattle crate: `src/office` and `src/pdf` of the
//! app, and the few other files of it that they use.
//!
//! `build.sh` puts those files beside this one, unchanged, so the app and this crate
//! always have the same readers. This is a `.rs` file since only below such a root may
//! `cfg!(test)` change a constant, as the PDF reader's limits do.

#[cfg(test)]
#[macro_use]
mod fixtures;
#[macro_use]
mod i18n;

mod domain {
    pub(crate) mod date;

    pub(crate) fn now() -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs()
    }
}
mod office;
mod pdf;
mod platform {
    pub(crate) mod encoding;
}
mod workspace {
    pub(crate) mod tools;
}

pub use i18n::english_text;

/// The text of a file, going by its name and what is in it, about `budget` bytes at most;
/// `None` if it is not a document or cannot be read.
pub fn text(name: &str, data: &[u8], budget: usize) -> Option<String> {
    if name.to_ascii_lowercase().ends_with(".pdf") {
        return pdf::text(data, budget).ok();
    }
    office::text(office::kind(name)?, data, budget).ok()
}
