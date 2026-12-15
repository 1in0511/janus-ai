use super::JanusApp;
use crate::{
    agent::Event,
    ui::pages::settings::{DataAction, DataInfo},
};
use eframe::egui;

impl JanusApp {
    pub(super) fn data_info(&mut self, context: &egui::Context) -> DataInfo {
        let path = self
            .store
            .as_ref()
            .or(self.unreadable.as_ref())
            .map(|s| s.path.clone());
        let database_bytes = path
            .as_ref()
            .map(|path| {
                ["", "-journal"]
                    .into_iter()
                    .map(|suffix| {
                        std::fs::metadata(format!("{}{suffix}", path.display()))
                            .map(|m| m.len())
                            .unwrap_or(0)
                    })
                    .sum()
            })
            .unwrap_or(0);
        let showing = crate::ui::pages::settings::showing_data(context);
        let (backups, backup_bytes) = match &path {
            Some(path) if showing => backups(path),
            _ => (0, 0),
        };
        let loaders = context.loaders();
        let image_bytes = loaders
            .bytes
            .lock()
            .iter()
            .map(|l| l.byte_size())
            .sum::<usize>()
            + loaders
                .image
                .lock()
                .iter()
                .map(|l| l.byte_size())
                .sum::<usize>()
            + loaders
                .texture
                .lock()
                .iter()
                .map(|l| l.byte_size())
                .sum::<usize>();
        DataInfo {
            path,
            database_bytes,
            backups,
            backup_bytes,
            image_bytes,
            conversations: self.state.chats.len(),
            busy: self.data_busy,
            kept_files: showing
                && std::fs::read_dir(crate::workspace::tools::kept::folder()).is_ok_and(
                    // A folder of copies, not a file such as Finder's .DS_Store.
                    |entries| {
                        entries
                            .flatten()
                            .any(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
                    },
                ),
            usage: if showing { self.usage() } else { Vec::new() },
        }
    }

    /// What model calls used, month by month: the steps of every chat's replies,
    /// earlier versions of a reply included, worked out again only when a chat or a
    /// price has changed. A chat writing a reply changes with every piece of text, so
    /// it is counted again once the reply ends, not on every frame while it is written.
    fn usage(&mut self) -> Vec<crate::domain::execution::MonthSpend> {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        for chat in &self.state.chats {
            if self.active.contains_key(&chat.id) {
                (chat.id, "writing").hash(&mut hasher);
            } else {
                (chat.id, chat.revision()).hash(&mut hasher);
            }
        }
        for service in self.state.settings.services() {
            (
                service.id,
                service.model_contexts_updated_at,
                service.model_contexts.len(),
            )
                .hash(&mut hasher);
        }
        let signature = hasher.finish();
        if let Some((cached, months)) = &self.usage_cache
            && *cached == signature
        {
            return months.clone();
        }
        let steps = self.state.chats.iter().flat_map(|chat| {
            let shown = chat.traces.iter().flat_map(|trace| &trace.steps);
            let earlier = chat
                .versions
                .values()
                .flat_map(|versions| &versions.others)
                .flat_map(|version| &version.steps);
            shown.chain(earlier)
        });
        let months = crate::domain::execution::monthly(steps, |model| {
            self.state.settings.model_price(model)
        });
        self.usage_cache = Some((signature, months.clone()));
        months
    }

    pub(super) fn data_action(&mut self, context: &egui::Context, action: DataAction) {
        if matches!(action, DataAction::ClearImages) {
            context.forget_all_images();
            self.show_toast(t!("图片缓存已清理", "Image cache cleared"), false);
            return;
        }
        if matches!(action, DataAction::OpenKept) {
            if let Err(error) = open_folder(&crate::workspace::tools::kept::folder()) {
                self.show_toast(error, true);
            }
            return;
        }
        if matches!(action, DataAction::OpenDirectory) {
            if let Some(directory) = self
                .store
                .as_ref()
                .or(self.unreadable.as_ref())
                .and_then(|s| s.path.parent())
            {
                let result = open_folder(directory);
                if let Err(error) = result {
                    self.show_toast(error, true);
                }
            }
            return;
        }
        if matches!(action, DataAction::ExportSettings) {
            match crate::platform::dialogs::choose_save(
                t!("导出设置", "Export settings"),
                "Janus-settings.json",
                ("JSON", "json"),
            ) {
                Ok(Some(path)) => self.export_settings_to(&path),
                Ok(None) => {}
                Err(error) => self.show_toast(error, true),
            }
            return;
        }
        if matches!(action, DataAction::ImportSettings) {
            match crate::platform::dialogs::choose_open(
                t!("导入设置", "Import settings"),
                ("JSON", &["json"]),
            ) {
                Ok(Some(path)) => self.import_settings_from(&path),
                Ok(None) => {}
                Err(error) => self.show_toast(error, true),
            }
            return;
        }
        if self.data_busy {
            return;
        }
        let path = match action {
            DataAction::Export => crate::platform::dialogs::choose_export(),
            DataAction::Import => crate::platform::dialogs::choose_import(),
            _ => unreachable!(),
        };
        let path = match path {
            Ok(Some(path)) => path,
            Ok(None) => return,
            Err(error) => {
                self.show_toast(error, true);
                return;
            }
        };
        self.data_busy = true;
        let emit = self.emit.clone();
        match action {
            DataAction::Export => {
                let chats = self.state.chats.clone();
                std::thread::spawn(move || {
                    emit(Event::DataExported {
                        result: crate::crash::guarded(
                            || crate::storage::archive::export(&path, chats),
                            || Err(crate::crash::internal_error()),
                        ),
                    })
                });
            }
            DataAction::Import => {
                let database = self
                    .store
                    .as_ref()
                    .map(|s| s.path.clone())
                    .unwrap_or_else(crate::storage::Store::default_path);
                std::thread::spawn(move || {
                    emit(Event::DataImported {
                        result: crate::crash::guarded(
                            || crate::storage::archive::import_into(&path, &database),
                            || Err(crate::crash::internal_error()),
                        ),
                    })
                });
            }
            _ => unreachable!(),
        }
    }

    /// Writes the settings, edits still waiting to be saved included, to `path`.
    pub(super) fn export_settings_to(&mut self, path: &std::path::Path) {
        self.save_settings();
        match crate::storage::settings_file::export(path, &self.state.settings) {
            Ok(()) => self.show_toast(
                t!(
                    "设置已导出；文件里有 API 密钥，请妥善保管",
                    "Settings exported. The file holds your API keys: keep it safe"
                ),
                false,
            ),
            Err(error) => self.show_toast(error, true),
        }
    }

    /// Reads settings exported from Janus; they replace the current ones once the user
    /// confirms.
    pub(super) fn import_settings_from(&mut self, path: &std::path::Path) {
        match crate::storage::settings_file::import(path) {
            Ok(settings) => {
                self.confirm = Some(super::confirm::Pending::ImportSettings(Box::new(settings)))
            }
            Err(error) => self.show_toast(error, true),
        }
    }

    /// Puts `settings` in place of the current ones, as if they had been edited and saved
    /// in the settings page: servers restart and models are listed again as needed.
    pub(super) fn replace_settings(&mut self, settings: crate::domain::Settings) {
        self.state
            .settings
            .chat_model
            .clone_from(&settings.chat_model);
        // The interface takes the imported language at once, as when it is picked.
        let language = settings.preferences.language;
        let relabel = language != self.state.settings.preferences.language;
        self.settings_draft = settings;
        if relabel {
            crate::i18n::apply(language);
            self.settings_draft.localize_default_names();
        }
        self.settings_changed_at = Some(std::time::Instant::now());
        self.store_settings(true);
        if !self.toast.as_ref().is_some_and(|toast| toast.error) {
            self.show_toast(t!("设置已导入", "Settings imported"), false);
        }
    }

    #[cfg(test)]
    pub(super) fn import_chats(&mut self, chats: Vec<crate::domain::Chat>) {
        self.import(crate::storage::archive::ImportedChats { chats, older: 0 });
    }

    pub(super) fn import(&mut self, imported: crate::storage::archive::ImportedChats) {
        let crate::storage::archive::ImportedChats { chats, older } = imported;
        // A chat whose messages are all in one already here, as when a backup is imported
        // twice or after its chats went on, is not added again; nor one a file holds twice.
        // A shorter one beside it in the file is a branch made from it, and is kept.
        let before = self.state.chats.len();
        let mut here: std::collections::HashMap<u64, Vec<usize>> = Default::default();
        for (index, chat) in self.state.chats.iter().enumerate() {
            if let Some(first) = opening(chat) {
                here.entry(first).or_default().push(index);
            }
        }
        let (mut count, mut skipped) = (0, 0);
        // Attachments a backup left out come with neither a file nor their bytes.
        let mut missing = std::collections::BTreeSet::new();
        for mut chat in chats {
            chat.mend();
            if let Some(first) = opening(&chat) {
                let candidates = here.entry(first).or_default();
                if candidates.iter().any(|&index| {
                    let held = &self.state.chats[index];
                    holds(held, &chat)
                        && (index < before || held.messages.len() == chat.messages.len())
                }) {
                    skipped += 1;
                    continue;
                }
                candidates.push(self.state.chats.len());
            }
            count += 1;
            missing.extend(
                chat.messages
                    .iter()
                    .flat_map(|message| &message.attachments)
                    .chain(&chat.draft_attachments)
                    .filter(|attachment| attachment.path.is_none() && attachment.data.is_none())
                    .map(|attachment| attachment.id.clone()),
            );
            chat.id = self.next_chat;
            self.next_chat += 1;
            // Imported text is history, never a live command or terminal session.
            let stopped = t!(
                "从备份导入，执行已停止",
                "Imported from a backup; execution stopped"
            );
            chat.finish_steps(crate::domain::execution::StepStatus::Stopped, stopped);
            for trace in &mut chat.traces {
                self.next_request += 1;
                trace.request = self.next_request;
            }
            chat.error = None;
            // A folder named in a file is not one the user chose here: the chat asks for
            // its workspace again, and the file changes it records are never undone.
            chat.workspace = None;
            // The steps of earlier replies too, which come back with their reply.
            let earlier = chat
                .versions
                .values_mut()
                .flat_map(|versions| &mut versions.others)
                .flat_map(|reply| &mut reply.steps);
            for step in chat
                .traces
                .iter_mut()
                .flat_map(|trace| &mut trace.steps)
                .chain(earlier)
            {
                step.imported = true;
                if step.status == crate::domain::execution::StepStatus::Running {
                    step.finish(crate::domain::execution::StepStatus::Stopped, stopped);
                }
            }
            if chat.title.chars().count() > 200 {
                chat.title = chat.title.chars().take(200).collect();
            }
            // A time from the future, or one too large to save, would keep the chat on
            // top for good or every later save from going through; steps, commands and
            // earlier replies of a message the chat does not hold belong to nothing, and
            // the database refuses the last two.
            chat.updated_at = chat.updated_at.min(crate::domain::now());
            let count = chat.messages.len();
            chat.traces.retain(|trace| trace.message < count);
            chat.commands.retain(|position, _| *position < count);
            chat.versions.retain(|position, _| *position < count);
            chat.touch();
            self.state.chats.push(chat);
        }
        // Saved in the background like any change: thousands of chats written on the
        // window's own thread would freeze it, and a failed save says so then.
        if count > 0 {
            self.dirty = true;
        }
        let missing = missing.len();
        let mut message = if count == 0 && skipped > 0 {
            t!(
                "这些对话都已经在 Janus 里了",
                "These chats are all here already"
            )
            .to_owned()
        } else {
            let chats = crate::i18n::count(count, "chat", "chats");
            tf!("已导入 {count} 个对话", "Imported {chats}")
        };
        if count > 0 && skipped > 0 {
            message.push_str(&tf!(
                "；{skipped} 个已经在这里，没有再导入",
                "; {skipped} already here, not imported again"
            ));
        }
        if missing > 0 {
            let attachments = crate::i18n::count(missing, "attachment", "attachments");
            message.push_str(&tf!(
                "；备份里没有其中 {missing} 个附件",
                "; {attachments} missing from the backup"
            ));
        }
        if older > 0 {
            let most = crate::storage::archive::MAX_CHATS;
            let chats = crate::i18n::count(older, "older chat", "older chats");
            message.push_str(&tf!(
                "；一次最多导入最新的 {most} 个，文件里更早的 {older} 个对话没有导入",
                "; one import takes the newest {most}, so {chats} in the file were not imported"
            ));
        }
        self.show_toast(message, false);
    }
}

/// A key for a chat's first message, to find the chats that may hold another; none for a
/// chat with no messages.
fn opening(chat: &crate::domain::Chat) -> Option<u64> {
    use std::hash::{Hash, Hasher};
    let first = chat.messages.first()?;
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    (&first.role, &first.content).hash(&mut hasher);
    Some(hasher.finish())
}

/// Whether `chat` holds every message of `other`, in order, and maybe more after them.
/// Its instructions, such as a role to play, the same attachments with each message, and
/// at least as many earlier replies kept, count too: a chat that has more is not held.
fn holds(chat: &crate::domain::Chat, other: &crate::domain::Chat) -> bool {
    let files = |message: &crate::domain::Message| {
        message
            .attachments
            .iter()
            .map(|attachment| (attachment.name.clone(), attachment.byte_len))
            .collect::<Vec<_>>()
    };
    chat.messages.len() >= other.messages.len()
        && chat.instructions == other.instructions
        && chat.messages.iter().zip(&other.messages).all(|(one, two)| {
            one.role == two.role && one.content == two.content && files(one) == files(two)
        })
        && other.versions.iter().all(|(position, kept)| {
            chat.versions
                .get(position)
                .is_some_and(|here| here.others.len() >= kept.others.len())
        })
}

/// How many copies of the data file at `path` are in `backups/` beside it, and their size.
fn backups(path: &std::path::Path) -> (usize, u64) {
    let Ok(entries) = std::fs::read_dir(path.with_file_name("backups")) else {
        return (0, 0);
    };
    entries
        .filter_map(Result::ok)
        .filter(|entry| entry.file_name().to_string_lossy().ends_with(".sqlite3"))
        .filter_map(|entry| entry.metadata().ok())
        .filter(std::fs::Metadata::is_file)
        .fold((0, 0), |(count, bytes), file| {
            (count + 1, bytes + file.len())
        })
}

/// Shows `directory` in the system's file manager, creating it first.
pub(super) fn open_folder(directory: &std::path::Path) -> Result<(), &'static str> {
    std::fs::create_dir_all(directory)
        .map_err(|_| t!("无法创建数据目录", "Could not create the data folder"))?;
    show_folder(directory)
}

/// Shows `file` chosen in its folder in the system's file manager, which opens nothing:
/// on Linux, where file managers have no one way to be told which file to choose, the
/// folder it is in.
pub(super) fn show_file(file: &std::path::Path) -> Result<(), &'static str> {
    if file.symlink_metadata().is_err() {
        return Err(t!("这个文件已经不在了", "The file is no longer there"));
    }
    #[cfg(test)]
    {
        SHOWN.with(|shown| shown.borrow_mut().push(file.to_path_buf()));
        Ok(())
    }
    #[cfg(all(not(test), target_os = "macos"))]
    {
        let mut command = std::process::Command::new("/usr/bin/open");
        command.arg("-R").arg(file);
        run(command)
    }
    #[cfg(all(not(test), target_os = "windows"))]
    {
        use std::os::windows::process::CommandExt;
        // Explorer takes the file after `/select,` in quotes of its own, and not
        // Windows' long-path form, `\\?\C:\…`.
        let mut command = std::process::Command::new("explorer");
        command.raw_arg(format!(
            "/select,\"{}\"",
            janus::paths::plain(file).display()
        ));
        run(command)
    }
    #[cfg(all(not(test), not(any(target_os = "macos", target_os = "windows"))))]
    {
        show_folder(file.parent().unwrap_or(file))
    }
}

#[cfg(all(not(test), any(target_os = "macos", target_os = "windows")))]
fn run(mut command: std::process::Command) -> Result<(), &'static str> {
    let mut child = command
        .spawn()
        .map_err(|_| t!("无法打开文件夹", "Could not open the folder"))?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

#[cfg(test)]
thread_local! {
    /// The files tests have asked to show: they never open a file manager.
    pub(super) static SHOWN: std::cell::RefCell<Vec<std::path::PathBuf>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// Shows `directory`, which is there, in the system's file manager. A folder is only
/// ever opened, never a file, which the system might run.
pub(super) fn show_folder(directory: &std::path::Path) -> Result<(), &'static str> {
    if !directory.is_dir() {
        return Err(t!("文件夹不存在", "The folder is not there"));
    }
    #[cfg(target_os = "macos")]
    let program = "/usr/bin/open";
    #[cfg(target_os = "windows")]
    let program = "explorer";
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let program = "xdg-open";
    // Explorer does not take Windows' long-path form, `\\?\C:\…`, which a workspace's
    // folder is kept in.
    let mut child = std::process::Command::new(program)
        .arg(janus::paths::plain(directory))
        .spawn()
        .map_err(|_| t!("无法打开文件夹", "Could not open the folder"))?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}
