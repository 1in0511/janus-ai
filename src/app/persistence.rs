use super::JanusApp;
use std::time::Instant;

impl JanusApp {
    pub(super) fn autosave_state(&mut self, context: &eframe::egui::Context) {
        if let Some(store) = &self.store {
            match store.poll() {
                Ok(true) => {
                    self.save_failures = 0;
                    // A window left open for days still makes each day's copy.
                    store.back_up_on_a_new_day();
                }
                Ok(false) => {}
                Err(error) => {
                    self.dirty = true;
                    self.save_failures += 1;
                    self.show_toast(tf!("保存失败：{error}", "Could not save: {error}"), true);
                }
            }
        }
        // While saving keeps failing, as on a full disk or a folder made read-only, it
        // is tried less often: each try after a failure saves every chat again.
        let wait = std::time::Duration::from_secs(1 << self.save_failures.min(6));
        if self.dirty && self.last_save.elapsed() >= wait {
            self.last_save = Instant::now();
            if let Some(store) = &self.store {
                if store.save_background(&self.state) {
                    self.dirty = false;
                }
            } else {
                // Nothing can be saved; the notice at the bottom of the window says why
                // and how to start saving again, so this does not repeat it every second.
                self.dirty = false;
                self.unsaved_changes = true;
            }
        }
        if self.store.as_ref().is_some_and(|store| store.is_saving()) {
            context.request_repaint_after(std::time::Duration::from_millis(50));
        }
    }

    /// Set the database that could not be read aside and start saving again, beginning
    /// with what this session already holds.
    pub(super) fn set_aside_unreadable(&mut self) {
        let Some(store) = self.unreadable.take() else {
            return;
        };
        match store.set_aside() {
            Ok(backup) => {
                self.store = Some(store);
                self.notice = None;
                self.dirty = true;
                match self.save_state() {
                    Ok(()) => self.show_toast(
                        tf!(
                            "原数据已移到 {}，之后的修改会正常保存",
                            "The old data was moved to {}. Later changes will be saved normally.",
                            backup.display()
                        ),
                        false,
                    ),
                    Err(error) => self.show_toast(error, true),
                }
            }
            Err(error) => {
                self.unreadable = Some(store);
                self.show_toast(
                    tf!(
                        "无法移走原数据：{error}",
                        "Could not move the old data: {error}"
                    ),
                    true,
                );
            }
        }
    }

    /// Puts the newest daily copy in place of the database that could not be read.
    /// What this session holds is not the copy's, so nothing is saved until Janus
    /// opens again and reads it.
    pub(super) fn restore_backup(&mut self) {
        let Some(store) = &self.unreadable else {
            return;
        };
        let Some(offered) = store.latest_backup() else {
            return;
        };
        match store.restore_latest() {
            Ok(backup) => {
                self.unreadable = None;
                let mut notice = tf!(
                    "已换上 {} 的副本。重新打开 Janus 即可看到其中的对话；在此之前的修改不会保存。",
                    "The copy from {} is in place. Reopen Janus to see its chats; changes made until then are not saved.",
                    backup_day(&backup)
                );
                if backup != offered {
                    notice.push_str(&tf!(
                        "（{} 的副本也读不出，已改用更早的一份。）",
                        " (The copy from {} could not be read either, so an earlier one was used.)",
                        backup_day(&offered)
                    ));
                }
                self.notice = Some(notice);
            }
            Err(error) => self.show_toast(
                tf!(
                    "无法换上这份副本：{error}",
                    "Could not restore this copy: {error}"
                ),
                true,
            ),
        }
    }

    /// Saves now what is not saved yet. A save still running in the background counts:
    /// its result is not known, and closing on a failure no one heard of loses it.
    pub(super) fn save_state(&mut self) -> Result<(), String> {
        if self.dirty || self.store.as_ref().is_some_and(|store| store.is_saving()) {
            self.last_save = Instant::now();
            let Some(store) = &self.store else {
                self.dirty = false;
                self.unsaved_changes = true;
                return Err(t!(
                    "本地存储不可用，本次修改仅在当前会话生效",
                    "Local storage is unavailable. This change applies only to the current session."
                )
                .into());
            };
            if let Err(error) = store.save(&self.state) {
                self.dirty = true;
                return Err(tf!("保存失败：{error}", "Could not save: {error}"));
            }
            self.dirty = false;
            self.save_failures = 0;
        }
        Ok(())
    }
}

/// The day a daily copy was made, from its name, such as `state-2026-12-12.sqlite3`.
pub(super) fn backup_day(backup: &std::path::Path) -> String {
    let stem = backup
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default();
    stem.strip_prefix("state-").unwrap_or(&stem).to_owned()
}
