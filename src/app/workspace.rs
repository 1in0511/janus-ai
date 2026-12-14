use super::JanusApp;
use crate::workspace::Workspace;

impl JanusApp {
    pub(super) fn change_workspace(&mut self, path: Option<&std::path::Path>) {
        let Some(index) = self.current_index() else {
            return;
        };
        if self.active.contains_key(&self.state.chats[index].id) {
            self.show_toast(
                t!(
                    "回复进行中，结束后才能更换工作区",
                    "A reply is being written; the workspace can change once it ends"
                ),
                true,
            );
            return;
        }
        match path.map(Workspace::open).transpose() {
            Ok(workspace) => {
                let new_root = workspace.as_ref().map(|workspace| &workspace.root);
                if self.state.chats[index].workspace.as_ref() != new_root {
                    let id = self.state.chats[index].id;
                    self.questions.remove(&id);
                    if let Some(tools) = self.tool_sessions.remove(&id) {
                        self.release_tools(&tools);
                    }
                }
                self.state.chats[index].set_workspace(workspace.map(|workspace| workspace.root));
                self.dirty = true;
                self.focus_current_input();
                if let Err(error) = self.save_state() {
                    self.show_toast(error, true);
                }
            }
            Err(error) => self.show_toast(error, true),
        }
    }

    /// Opens a workspace chat in `folder`, as `janus <folder>` asks: a chat with nothing
    /// in it yet that is already there, or a new one.
    pub(crate) fn open_folder(&mut self, folder: &std::path::Path) {
        let root = match Workspace::open(folder) {
            Ok(workspace) => workspace.root,
            Err(error) => return self.show_toast(error, true),
        };
        let ready = self.state.chats.iter().find(|chat| {
            chat.messages.is_empty()
                && chat.workspace.as_ref() == Some(&root)
                && !self.active.contains_key(&chat.id)
        });
        if let Some(id) = ready.map(|chat| chat.id) {
            self.select_chat(id);
        } else {
            self.new_chat();
            self.change_workspace(Some(&root));
        }
    }

    /// Listens for folders later launches ask this one to open.
    pub(crate) fn listen_for_folders(&mut self, context: &eframe::egui::Context) {
        self.folders = Some(crate::platform::open_folder::Inbox::listen(
            janus::paths::data_directory(),
            context.clone(),
        ));
    }

    /// Opens the folders later launches asked for, and brings the window forward. They
    /// wait while a dialog is open: what it asks about belongs to the chat shown.
    pub(super) fn open_asked_folders(&mut self, context: &eframe::egui::Context) {
        if self.dialog_open() {
            return;
        }
        let Some(folders) = self.folders.as_ref().map(|inbox| inbox.take()) else {
            return;
        };
        if folders.is_empty() {
            return;
        }
        for folder in &folders {
            self.open_folder(folder);
        }
        context.send_viewport_cmd(eframe::egui::ViewportCommand::Minimized(false));
        context.send_viewport_cmd(eframe::egui::ViewportCommand::Focus);
    }

    pub(super) fn choose_workspace(&mut self) {
        let Some(index) = self.current_index() else {
            return;
        };
        match crate::platform::dialogs::choose_directory(
            self.state.chats[index].workspace.as_deref(),
        ) {
            Ok(Some(path)) => self.change_workspace(Some(&path)),
            Ok(None) => {}
            Err(error) => self.show_toast(error, true),
        }
    }
}

impl JanusApp {
    /// What a changed file's menu asked for, of the file in the open chat's folder.
    pub(super) fn file_asked(
        &mut self,
        context: &eframe::egui::Context,
        asked: crate::ui::components::execution_log::FileAsk,
    ) {
        use crate::ui::components::execution_log::FileAsk;
        let (FileAsk::Reveal(path) | FileAsk::CopyPath(path) | FileAsk::Edit(path, _)) = &asked;
        let Some(file) = self.changed_file(path) else {
            self.show_toast(
                t!(
                    "这个文件不在对话的文件夹中",
                    "The file is not in the chat's folder"
                ),
                true,
            );
            return;
        };
        match asked {
            FileAsk::Reveal(_) => {
                if let Err(error) = super::settings_data::show_file(&file) {
                    self.show_toast(error, true);
                }
            }
            FileAsk::CopyPath(_) => {
                context.copy_text(janus::paths::plain(&file).display().to_string());
                self.show_toast(t!("已复制路径", "Path copied"), false);
            }
            FileAsk::Edit(_, editor) => {
                if !file.exists() {
                    self.show_toast(
                        t!("这个文件已经不在了", "The file is no longer there"),
                        true,
                    );
                    return;
                }
                let folder = self
                    .current_index()
                    .and_then(|index| self.state.chats[index].workspace.clone());
                let editor = crate::platform::editors::installed().get(editor);
                if let (Some(folder), Some(editor)) = (folder, editor)
                    && let Err(error) = crate::platform::editors::open(
                        editor,
                        &folder,
                        Some(crate::platform::editors::Place::file(&file)),
                    )
                {
                    self.show_toast(&error, true);
                }
            }
        }
    }

    /// Opens chat `index`'s folder in the editor at place `editor` in
    /// `editors::installed`, where the folder is still there.
    pub(super) fn edit_folder(&mut self, index: usize, editor: usize) {
        let folder = self
            .state
            .chats
            .get(index)
            .and_then(|chat| chat.workspace.clone());
        let editor = crate::platform::editors::installed().get(editor);
        let (Some(folder), Some(editor)) = (folder, editor) else {
            return;
        };
        let opened = if folder.is_dir() {
            crate::platform::editors::open(editor, &folder, None)
        } else {
            Err(t!("文件夹不存在", "The folder is not there").into())
        };
        if let Err(error) = opened {
            self.show_toast(&error, true);
        }
    }

    /// Opens a file a reply named, as in `src/main.rs:42`, in the first code editor
    /// found, at its line; with no editor, shows it in the file manager.
    pub(super) fn file_named(&mut self, named: &str) {
        let (path, line, column) = crate::ui::content::file_links::split_line(named);
        let Some(file) = self.changed_file(path) else {
            self.show_toast(
                t!(
                    "这个文件不在对话的文件夹中",
                    "The file is not in the chat's folder"
                ),
                true,
            );
            return;
        };
        if !file.is_file() {
            self.show_toast(
                t!("这个文件已经不在了", "The file is no longer there"),
                true,
            );
            return;
        }
        let folder = self
            .current_index()
            .and_then(|index| self.state.chats[index].workspace.clone());
        let result = match (crate::platform::editors::installed().first(), folder) {
            (Some(editor), Some(folder)) => {
                let place = crate::platform::editors::Place {
                    file: &file,
                    line,
                    column,
                };
                crate::platform::editors::open(editor, &folder, Some(place))
            }
            _ => super::settings_data::show_file(&file).map_err(String::from),
        };
        if let Err(error) = result {
            self.show_toast(&error, true);
        }
    }

    /// A changed file's path, as a reply shows it, in the open chat's folder: none
    /// when the chat has no folder or the path would lead out of it.
    fn changed_file(&self, path: &str) -> Option<std::path::PathBuf> {
        let root = self
            .current_index()
            .and_then(|index| self.state.chats[index].workspace.clone())?;
        let relative = std::path::Path::new(path);
        relative
            .components()
            .all(|part| {
                matches!(
                    part,
                    std::path::Component::Normal(_) | std::path::Component::CurDir
                )
            })
            .then(|| root.join(relative))
            .filter(|file| {
                // Nor where a link on the way leads out of it.
                match (file.canonicalize(), root.canonicalize()) {
                    (Ok(file), Ok(root)) => file.starts_with(root),
                    _ => true,
                }
            })
    }
}
