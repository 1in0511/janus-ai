use super::JanusApp;
use super::Page;
use crate::{
    agent::Event,
    domain::attachment::Attachment,
    storage::attachments::{self, Repository},
};
use eframe::egui;
use std::path::PathBuf;

pub(super) enum Input {
    File(PathBuf),
    Bytes(String, Vec<u8>),
    /// Text pasted that is too long for the message field.
    Pasted(String),
    Clipboard(arboard::ImageData<'static>),
    /// The picture on the pasteboard, read by the worker: turning a large one into
    /// pixels takes a while.
    Pasteboard,
}

/// The picture on the pasteboard, if there is one.
fn pasted_picture() -> Option<arboard::ImageData<'static>> {
    arboard::Clipboard::new()
        .and_then(|mut clipboard| clipboard.get_image())
        .ok()
}

impl JanusApp {
    pub(super) fn choose_attachments(&mut self) {
        let paths = crate::platform::dialogs::choose_attachments();
        match paths {
            Ok(paths) => self.add_attachments(paths.into_iter().map(Input::File).collect()),
            Err(error) => self.show_toast(error, true),
        }
    }

    pub(super) fn paste_image(&mut self) {
        let Some(id) = self.state.selected else {
            return;
        };
        // On Windows, files copied in File Explorer come with no text, so they are found
        // here, where a picture would be.
        let files = crate::platform::copied::files();
        if !files.is_empty() {
            self.paste_files(files);
            return;
        }
        // While other files are read, the picture waits its turn, so it is taken now:
        // the pasteboard may change before then.
        if self.attachments_loading.contains(&id) {
            if let Some(image) = pasted_picture() {
                self.add_attachments(vec![Input::Clipboard(image)]);
            }
            return;
        }
        self.add_attachments(vec![Input::Pasteboard]);
    }

    /// Files copied in a file manager and pasted, added as dropped ones are.
    pub(super) fn paste_files(&mut self, paths: Vec<PathBuf>) {
        self.add_paths(paths, Vec::new());
    }

    /// Pasted text too long for the message field, attached as a text file; where it
    /// cannot be, it goes back into the field.
    pub(super) fn paste_text(&mut self, text: String) {
        self.add_attachments(vec![Input::Pasted(text)]);
    }

    /// Puts text that was pasted to go as a file into chat `id`'s message field
    /// instead, so it is not lost.
    fn return_pasted(&mut self, id: u64, pasted: Vec<String>) {
        let Some(chat) = self.state.chats.iter_mut().find(|chat| chat.id == id) else {
            return;
        };
        for text in pasted {
            chat.draft.push_str(&text);
        }
        chat.touch();
        self.dirty = true;
    }

    pub(super) fn dropped_attachments(&mut self, context: &egui::Context) {
        let dropped = context.input_mut(|input| std::mem::take(&mut input.raw.dropped_files));
        if dropped.is_empty() {
            return;
        }
        // Said, rather than dropped without a word.
        if self.page != Page::Chat || self.dialog_open() || self.question_open() {
            self.show_toast(
                t!(
                    "没有添加拖入的文件：先回到对话并关闭弹出的窗口，再拖入一次",
                    "The dropped files were not added: go back to the chat and close the open dialog, then drop them again"
                ),
                true,
            );
            return;
        }
        let (paths, read): (Vec<_>, Vec<_>) =
            dropped.into_iter().partition(|file| file.path.is_some());
        let read = read
            .into_iter()
            .filter_map(|file| {
                file.bytes
                    .map(|bytes| Input::Bytes(file.name, bytes.to_vec()))
            })
            .collect();
        self.add_paths(
            paths.into_iter().filter_map(|file| file.path).collect(),
            read,
        );
    }

    /// Adds files dropped or pasted, with others already read. A folder on its own
    /// becomes the chat's workspace; with other files it cannot go along as an
    /// attachment.
    fn add_paths(&mut self, paths: Vec<PathBuf>, mut inputs: Vec<Input>) {
        let (folders, files): (Vec<_>, Vec<_>) = paths.into_iter().partition(|path| path.is_dir());
        if let [folder] = folders.as_slice()
            && files.is_empty()
            && inputs.is_empty()
        {
            self.change_workspace(Some(folder));
            return;
        }
        if !folders.is_empty() {
            self.show_toast(
                t!(
                    "文件夹不能作为附件：单独拖入或粘贴一个文件夹，可以把它设为这个对话的工作区",
                    "Folders cannot be attached: drop or paste one folder on its own to make it this chat's workspace"
                ),
                true,
            );
        }
        inputs.splice(0..0, files.into_iter().map(Input::File));
        self.add_attachments(inputs);
    }

    fn add_attachments(&mut self, inputs: Vec<Input>) {
        if let Some(id) = self.state.selected {
            self.add_attachments_to(id, inputs);
        }
    }

    /// Adds `inputs` to the draft of chat `id`; while files or linked pages are still
    /// being read for it, they wait their turn.
    fn add_attachments_to(&mut self, chat: u64, inputs: Vec<Input>) {
        if inputs.is_empty() {
            return;
        }
        let Some(index) = self.state.chats.iter().position(|c| c.id == chat) else {
            return;
        };
        if !self.attachments_loading.insert(chat) {
            self.waiting_inputs.entry(chat).or_default().extend(inputs);
            return;
        }
        static NEXT_LOAD: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let load = NEXT_LOAD.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.attachment_loads.insert(chat, load);
        let existing = self.state.chats[index].draft_attachments.clone();
        let database = self
            .store
            .as_ref()
            .map(|store| store.path.clone())
            .unwrap_or_else(crate::storage::Store::default_path);
        let emit = self.emit.clone();
        std::thread::spawn(move || {
            let pasted: Vec<String> = inputs
                .iter()
                .filter_map(|input| match input {
                    Input::Pasted(text) => Some(text.clone()),
                    _ => None,
                })
                .collect();
            let inputs: Vec<Input> = inputs
                .into_iter()
                .filter_map(|input| match input {
                    Input::Pasteboard => pasted_picture().map(Input::Clipboard),
                    input => Some(input),
                })
                .collect();
            let repository = Repository::new(&database);
            let mut added = Vec::new();
            // A file that cannot be added is named, and the others are added without it.
            let mut skipped = Vec::new();
            let mut skip = |name: &str, error: String| {
                skipped.push(if error.contains(name) {
                    error
                } else {
                    tf!("{name}：{error}", "{name}: {error}")
                });
            };
            // A file that trips a bug in a reader still ends the wait for it.
            let result = crate::crash::guarded(
                || {
                    if existing.len() + inputs.len() > crate::domain::attachment::MAX_ATTACHMENTS {
                        return Err(t!(
                            "每条消息最多添加 8 个附件",
                            "You can add up to 8 attachments per message"
                        )
                        .into());
                    }
                    for input in inputs {
                        let attachment = match input {
                            Input::File(path) => match repository.add_file(&path) {
                                Ok(attachment) => attachment,
                                Err(error) => {
                                    let name = path.file_name().unwrap_or(path.as_os_str());
                                    skip(&name.to_string_lossy(), error);
                                    continue;
                                }
                            },
                            Input::Bytes(name, bytes) => {
                                match repository.add_bytes(&name, &bytes) {
                                    Ok(attachment) => attachment,
                                    Err(error) => {
                                        skip(&name, error);
                                        continue;
                                    }
                                }
                            }
                            Input::Pasted(text) => repository.add_bytes(
                                t!("粘贴的文本.txt", "Pasted text.txt"),
                                attachments::plain(&text).as_bytes(),
                            )?,
                            // Read above.
                            Input::Pasteboard => continue,
                            Input::Clipboard(image) => {
                                if image.width.saturating_mul(image.height) > 40_000_000 {
                                    return Err(t!(
                                        "粘贴图片过大，最多 4000 万像素",
                                        "The pasted image is too large (40 megapixels at most)"
                                    )
                                    .into());
                                }
                                let image = image::RgbaImage::from_raw(
                                    image.width as u32,
                                    image.height as u32,
                                    image.bytes.into_owned(),
                                )
                                .ok_or(t!(
                                    "无法读取剪贴板图片",
                                    "Could not read the clipboard image"
                                ))?;
                                let mut bytes = std::io::Cursor::new(Vec::new());
                                image
                                    .write_to(&mut bytes, image::ImageFormat::Png)
                                    .map_err(|_| {
                                        t!(
                                            "无法编码剪贴板图片",
                                            "Could not encode the clipboard image"
                                        )
                                    })?;
                                repository.add_bytes(
                                    t!("粘贴的图片.png", "Pasted image.png"),
                                    bytes.get_ref(),
                                )?
                            }
                        };
                        added.push(attachment);
                        attachments::check_count(&existing, &added)?;
                    }
                    Ok(())
                },
                || Err(crate::crash::internal_error()),
            );
            // With nothing added, why is the error, and pasted text goes back.
            let result = match result {
                Ok(()) if added.is_empty() && !skipped.is_empty() => {
                    Err(std::mem::take(&mut skipped).join("\n"))
                }
                result => result,
            };
            if result.is_err() {
                for attachment in &added {
                    if let Some(path) = &attachment.path {
                        let _ = std::fs::remove_file(path.as_ref());
                    }
                }
            }
            emit(Event::AttachmentsAdded {
                chat,
                load,
                result: result.map(|_| added),
                pasted,
                skipped,
            });
        });
    }

    /// Starts on what was dropped or pasted in chat `id` while it was busy reading.
    pub(super) fn add_waiting_attachments(&mut self, id: u64) {
        if let Some(inputs) = self.waiting_inputs.remove(&id) {
            self.add_attachments_to(id, inputs);
        }
    }

    pub(super) fn attachments_added(
        &mut self,
        id: u64,
        load: u64,
        result: Result<Vec<Attachment>, String>,
        pasted: Vec<String>,
        skipped: Vec<String>,
    ) {
        // Read for a chat deleted since, which Undo can still bring back: they join its
        // draft there.
        if let Some(deleted) = &mut self.deleted
            && let Some(kept) = deleted
                .kept
                .get_mut(&id)
                .filter(|kept| kept.load == Some(load))
        {
            kept.load = None;
            let chat = deleted
                .chats
                .iter_mut()
                .map(|(_, chat)| chat)
                .find(|chat| chat.id == id);
            match (result, chat) {
                (Ok(added), Some(chat))
                    if attachments::check_count(&chat.draft_attachments, &added).is_ok() =>
                {
                    chat.draft_attachments.extend(added);
                    chat.touch();
                }
                (Ok(added), _) => super::links::discard(&added),
                // As when it was not deleted, pasted text that could not be a file
                // goes back in the message.
                (Err(_), Some(chat)) => {
                    chat.draft.extend(pasted);
                    chat.touch();
                }
                (Err(_), None) => {}
            }
            return;
        }
        // Files read for the chat before it was deleted and brought back, while it reads
        // others now: they go with the deleted draft, and the wait goes on for the others.
        if self
            .attachment_loads
            .get(&id)
            .is_some_and(|waited| *waited != load)
        {
            if let Ok(added) = &result {
                super::links::discard(added);
            }
            return;
        }
        self.attachment_loads.remove(&id);
        self.attachments_loading.remove(&id);
        let loaded = self.add_loaded(id, result);
        if loaded && !skipped.is_empty() {
            self.show_toast(skipped.join("\n"), true);
        }
        if !loaded && !pasted.is_empty() {
            self.return_pasted(id, pasted);
            let why = self
                .toast
                .as_ref()
                .map(|toast| format!("{}\n", toast.message))
                .unwrap_or_default();
            self.show_toast(
                format!(
                    "{why}{}",
                    t!(
                        "粘贴的文字已放回输入框",
                        "The pasted text is back in the message field"
                    )
                ),
                true,
            );
        }
        self.add_waiting_attachments(id);
        // A message waiting for the reply that finished meanwhile goes now.
        self.send_waiting(id);
    }

    /// Adds what was read to chat `id`'s draft; false when it could not be.
    fn add_loaded(&mut self, id: u64, result: Result<Vec<Attachment>, String>) -> bool {
        match result {
            Ok(added) => {
                if added.is_empty() {
                    return true;
                }
                let Some(chat) = self.state.chats.iter_mut().find(|chat| chat.id == id) else {
                    // The chat was deleted while they were read.
                    super::links::discard(&added);
                    return true;
                };
                if let Err(error) = attachments::check_count(&chat.draft_attachments, &added) {
                    super::links::discard(&added);
                    self.show_toast(error, true);
                    return false;
                }
                chat.draft_attachments.extend(added);
                chat.touch();
                self.dirty = true;
                if self.state.selected == Some(id) {
                    self.focus_current_input();
                }
                true
            }
            Err(error) => {
                self.show_toast(error, true);
                false
            }
        }
    }
}
