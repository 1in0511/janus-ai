use super::JanusApp;
use crate::{
    agent::Event,
    ui::pages::settings::{DataAction, DataInfo},
};
use eframe::egui;

impl JanusApp {
    pub(super) fn data_info(&self, context: &egui::Context) -> DataInfo {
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
            image_bytes,
            conversations: self.state.chats.len(),
            busy: self.data_busy,
            usage: if crate::ui::pages::settings::showing_data(context) {
                crate::domain::execution::monthly(
                    self.state
                        .chats
                        .iter()
                        .flat_map(|chat| &chat.traces)
                        .flat_map(|trace| &trace.steps),
                    |model| self.state.settings.model_price(model),
                )
            } else {
                Vec::new()
            },
        }
    }

    pub(super) fn data_action(&mut self, context: &egui::Context, action: DataAction) {
        if matches!(action, DataAction::ClearImages) {
            context.forget_all_images();
            self.show_toast(t!("图片缓存已清理", "Image cache cleared"), false);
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
                        result: crate::storage::archive::export(&path, chats),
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
                        result: crate::storage::archive::import_into(&path, &database)
                            .map(crate::storage::archive::ImportedChats),
                    })
                });
            }
            _ => unreachable!(),
        }
    }

    pub(super) fn import_chats(&mut self, chats: Vec<crate::domain::Chat>) {
        let count = chats.len();
        for mut chat in chats {
            chat.id = self.next_chat;
            self.next_chat += 1;
            // Imported text is history, never a live command or terminal session.
            chat.finish_steps(
                crate::domain::execution::StepStatus::Stopped,
                t!(
                    "从备份导入，执行已停止",
                    "Imported from a backup; execution stopped"
                ),
            );
            for trace in &mut chat.traces {
                self.next_request += 1;
                trace.request = self.next_request;
            }
            chat.error = None;
            chat.touch();
            self.state.chats.push(chat);
        }
        if count > 0 {
            self.dirty = true;
        }
        match self.save_state() {
            Ok(()) => self.show_toast(
                tf!("已导入 {count} 个对话", "Imported {count} chats"),
                false,
            ),
            Err(error) => self.show_toast(error, true),
        }
    }
}

/// Shows `directory` in the system's file manager, creating it first.
pub(super) fn open_folder(directory: &std::path::Path) -> Result<(), &'static str> {
    std::fs::create_dir_all(directory)
        .map_err(|_| t!("无法创建数据目录", "Could not create the data folder"))?;
    #[cfg(target_os = "macos")]
    let program = "/usr/bin/open";
    #[cfg(target_os = "windows")]
    let program = "explorer";
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let program = "xdg-open";
    let mut child = std::process::Command::new(program)
        .arg(directory)
        .spawn()
        .map_err(|_| t!("无法打开数据目录", "Could not open the data folder"))?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}
