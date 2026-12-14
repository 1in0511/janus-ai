//! The interface language. Text is written where it is used, in both languages and
//! Chinese first: `t!("设置", "Settings")` for fixed text and
//! `tf!("已删除 {count} 项", "Deleted {count} items")` for text with values in it.
//! Until `apply` runs, as in tests, the interface is Chinese.
use crate::domain::settings::Language;
use std::sync::atomic::{AtomicBool, Ordering};

static ENGLISH: AtomicBool = AtomicBool::new(false);

/// Whether the interface is in English.
pub(crate) fn english() -> bool {
    #[cfg(test)]
    if let Some(english) = THIS_THREAD.with(std::cell::Cell::get) {
        return english;
    }
    ENGLISH.load(Ordering::Relaxed)
}

#[cfg(test)]
thread_local! {
    static THIS_THREAD: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Draws this test thread's interface in English or Chinese, leaving tests on other
/// threads in Chinese.
#[cfg(test)]
pub(crate) fn english_on_this_thread(english: bool) {
    THIS_THREAD.with(|this| this.set(Some(english)));
}

/// Switches the interface to `language`; the next frame is drawn in it.
pub(crate) fn apply(language: Language) {
    ENGLISH.store(resolve(language, system_language), Ordering::Relaxed);
}

/// Whether `language` means English. The system's language is looked up only when it
/// is followed: Chinese when its first preferred language is, English otherwise.
fn resolve(language: Language, system: impl FnOnce() -> Option<String>) -> bool {
    match language {
        Language::Chinese => false,
        Language::English => true,
        Language::System => !system().is_some_and(|tag| tag.to_ascii_lowercase().starts_with("zh")),
    }
}

#[cfg(target_os = "macos")]
fn system_language() -> Option<String> {
    use core_foundation::{
        array::{CFArray, CFArrayRef},
        base::TCFType,
        string::CFString,
    };
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFLocaleCopyPreferredLanguages() -> CFArrayRef;
    }
    // SAFETY: the function returns a new array of strings, owned by the caller.
    let languages = unsafe { CFLocaleCopyPreferredLanguages() };
    if languages.is_null() {
        return None;
    }
    let languages: CFArray<CFString> = unsafe { CFArray::wrap_under_create_rule(languages) };
    languages.iter().next().map(|language| language.to_string())
}

#[cfg(target_os = "windows")]
fn system_language() -> Option<String> {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetUserDefaultUILanguage() -> u16;
    }
    // SAFETY: takes nothing and returns a language identifier.
    let language = unsafe { GetUserDefaultUILanguage() };
    // The low ten bits are the primary language; 0x04 is Chinese.
    Some(
        if language & 0x3ff == 0x04 {
            "zh"
        } else {
            "other"
        }
        .into(),
    )
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn system_language() -> Option<String> {
    ["LANGUAGE", "LC_ALL", "LC_MESSAGES", "LANG"]
        .into_iter()
        .filter_map(|key| std::env::var(key).ok())
        .find(|value| !value.is_empty())
        .map(|value| value.split(':').next().unwrap_or_default().to_owned())
}

/// Fixed text in both languages: `t!("设置", "Settings")`.
macro_rules! t {
    ($zh:literal, $en:literal $(,)?) => {
        if $crate::i18n::english() { $en } else { $zh }
    };
}

/// Formatted text in both languages, as `format!` takes it:
/// `tf!("已删除 {count} 项", "Deleted {count} items")`.
macro_rules! tf {
    ($zh:literal, $en:literal $(, $($argument:tt)*)?) => {
        if $crate::i18n::english() {
            format!($en $(, $($argument)*)?)
        } else {
            format!($zh $(, $($argument)*)?)
        }
    };
}

/// `count` with the English word for that many of a thing: "1 file", "3 files".
pub(crate) fn count(count: usize, one: &str, many: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { many })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn english_counts_say_one_thing_and_many_things() {
        assert_eq!(count(1, "file", "files"), "1 file");
        assert_eq!(count(0, "file", "files"), "0 files");
        assert_eq!(count(3, "other file", "other files"), "3 other files");
        english_on_this_thread(true);
        let folder = "/tmp/gone";
        assert_eq!(
            tf!(
                "“{}”的工作目录 {} 不存在",
                "The working folder {1} of \"{0}\" does not exist",
                "github",
                folder
            ),
            "The working folder /tmp/gone of \"github\" does not exist"
        );
    }

    #[test]
    fn the_system_language_is_followed_only_when_asked_and_chinese_only_when_first() {
        let never = || -> Option<String> { panic!("the system language was looked up") };
        assert!(!resolve(Language::Chinese, never));
        assert!(resolve(Language::English, never));
        for (system, english) in [
            (Some("zh-Hans-CN"), false),
            (Some("zh_TW.UTF-8"), false),
            (Some("ZH"), false),
            (Some("en-US"), true),
            (Some("ja-JP"), true),
            (Some("C.UTF-8"), true),
            (None, true),
        ] {
            assert_eq!(
                resolve(Language::System, || system.map(str::to_owned)),
                english,
                "{system:?}"
            );
        }
    }

    #[test]
    fn text_is_chinese_until_a_language_is_applied() {
        let count = 3;
        assert_eq!(t!("设置", "Settings"), "设置");
        assert_eq!(
            tf!("已删除 {count} 项", "Deleted {count} items"),
            "已删除 3 项"
        );
        assert_eq!(tf!("{} / {}", "{} of {}", 1, 2), "1 / 2");
    }
}
