use super::JanusApp;
use std::{
    fs,
    path::{Path, PathBuf},
    time::Instant,
};

/// How a file of chats Janus could not save as it quit is named, as `<start><time>.json`,
/// and with `.new` before `.json` until the next start has pointed it out.
const UNSAVED: &str = "unsaved-chats-";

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
    /// The folder the history is kept in, where it could be read or not.
    pub(super) fn data_folder(&self) -> PathBuf {
        self.store
            .as_ref()
            .or(self.unreadable.as_ref())
            .and_then(|store| store.path.parent().map(Path::to_path_buf))
            .unwrap_or_else(janus::paths::data_directory)
    }

    /// The last save, as Janus quits. Should it fail, the chats go to a file in `folder`
    /// that the next start points out and Import in Settings → Data reads back: Cmd+Q
    /// on macOS quits without the question closing the window asks, and what was not
    /// saved would be gone. Returns the file.
    pub(super) fn save_before_quit(&mut self, folder: &Path) -> Option<PathBuf> {
        // With no history to save to, only changes made in this run are worth a file.
        let changed = self.store.is_some() || self.dirty || self.unsaved_changes;
        self.dirty = true;
        let error = self.save_state().err()?;
        eprintln!("janus: {error}");
        if !changed {
            return None;
        }
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_millis());
        let path = folder.join(format!("{UNSAVED}{stamp}.new.json"));
        match crate::storage::archive::export_newest(&path, self.state.chats.clone()) {
            Ok(older) => {
                if older > 0 {
                    eprintln!(
                        "janus: {older} older chats were left out of {}",
                        path.display()
                    );
                }
                Some(path)
            }
            Err(error) => {
                eprintln!("janus: {error}");
                None
            }
        }
    }

    pub(super) fn save_state(&mut self) -> Result<(), String> {
        if self.dirty || self.store.as_ref().is_some_and(|store| store.is_saving()) {
            self.last_save = Instant::now();
            let Some(store) = &self.store else {
                self.dirty = false;
                self.unsaved_changes = true;
                return Err(t!(
                    "本地存储不可用，本次修改只在 Janus 关闭前有效",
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

/// The files of chats a quit could not save that no start has pointed out yet, which
/// lose their `.new` so each is pointed out once.
pub(super) fn unsaved_at_quit(folder: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(folder) else {
        return Vec::new();
    };
    let mut found: Vec<PathBuf> = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let stamp = name.strip_prefix(UNSAVED)?.strip_suffix(".new.json")?;
            let shown = folder.join(format!("{UNSAVED}{stamp}.json"));
            fs::rename(entry.path(), &shown).ok().map(|()| shown)
        })
        .collect();
    found.sort();
    found
}

/// What the start says about `files`, chats a quit could not save.
pub(super) fn unsaved_notice(files: &[PathBuf]) -> Option<String> {
    let newest = files.last()?;
    Some(tf!(
        "上次退出时有改动没能保存，那时的全部对话已存到 {}。可以在“设置 → 数据”中用“导入对话”读回，已有的对话不会被覆盖。",
        "Some changes could not be saved when Janus last quit; all chats as they were then are in {}. Read them back with Import chats in Settings → Data; chats already here are not overwritten.",
        newest.display()
    ))
}

/// The day a daily copy was made, from its name, such as `state-2026-12-12.sqlite3`.
pub(super) fn backup_day(backup: &std::path::Path) -> String {
    let stem = backup
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default();
    stem.strip_prefix("state-").unwrap_or(&stem).to_owned()
}
