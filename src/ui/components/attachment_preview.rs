//! A look at an attachment as the model gets it: a picture, or its text, such as the
//! text Janus took out of a PDF or a Word file. A click on an attachment's card opens it.

use crate::domain::attachment::Attachment;
use crate::ui::theme;
use eframe::egui::{self, Id, Margin, Modal, RichText};
use std::sync::mpsc;

/// Most text shown: enough to check what is there without laying out a whole book.
const SHOWN_BYTES: usize = 128 * 1024;

fn request_id() -> Id {
    Id::new("open-attachment")
}

/// Asks for `attachment` to be shown, from wherever its card is drawn.
pub(crate) fn request(context: &egui::Context, attachment: &Attachment) {
    context.data_mut(|data| data.insert_temp(request_id(), attachment.clone()));
}

/// The attachment a card asked to show, if any.
pub(crate) fn requested(context: &egui::Context) -> Option<Attachment> {
    context.data_mut(|data| data.remove_temp::<Attachment>(request_id()))
}

/// An attachment being looked at, with its text once it is read.
pub(crate) struct Preview {
    attachment: Attachment,
    content: Content,
}

struct Text {
    text: String,
    /// Bytes of text after what is shown.
    left_out: usize,
    pages: Option<usize>,
    /// Too long for the model's window: only its start and end are sent.
    cut_to_fit: bool,
}

enum Content {
    Picture,
    Loading(mpsc::Receiver<Result<Text, String>>),
    Text(Text),
    Failed(String),
}

impl Preview {
    /// Starts reading the attachment's text off the UI thread: a PDF takes a moment.
    /// `window` is the model's context window in tokens.
    pub(crate) fn new(context: &egui::Context, attachment: Attachment, window: usize) -> Self {
        let content = if attachment.is_image() {
            Content::Picture
        } else {
            let (send, receive) = mpsc::channel();
            let mut file = attachment.clone();
            let context = context.clone();
            std::thread::spawn(move || {
                // A reader that trips over the file still ends the wait.
                let text = crate::crash::guarded(
                    || read(&mut file, window),
                    || Err(crate::crash::internal_error()),
                );
                let _ = send.send(text);
                context.request_repaint();
            });
            Content::Loading(receive)
        };
        Self {
            attachment,
            content,
        }
    }

    /// Whether the text is said to be too long for the model's window.
    #[cfg(test)]
    pub(crate) fn cut_to_fit(&self) -> bool {
        matches!(&self.content, Content::Text(text) if text.cut_to_fit)
    }

    /// The text shown, once it is read.
    #[cfg(test)]
    pub(crate) fn text(&self) -> Option<&str> {
        match &self.content {
            Content::Text(text) => Some(&text.text),
            Content::Failed(error) => Some(error),
            _ => None,
        }
    }
}

/// The text of an attachment, as far as it is shown.
fn read(file: &mut Attachment, window: usize) -> Result<Text, String> {
    crate::storage::attachments::hydrate(file)?;
    let bytes = file.data.as_deref().unwrap_or_default();
    let (text, pages) = if file.is_pdf() {
        // The reader stops at the limit and says on which page.
        let text = crate::pdf::text(bytes, SHOWN_BYTES).map_err(|problem| match problem {
            crate::pdf::Problem::NotPdf => t!("不是有效的 PDF", "Not a valid PDF"),
            crate::pdf::Problem::Encrypted => t!(
                "需要密码才能打开，Janus 无法取出其中的文字",
                "It needs a password, so Janus cannot take its text out"
            ),
            crate::pdf::Problem::NoText => t!(
                "没有可提取的文字（可能是扫描件）：只有能读取 PDF 或图片的模型看得到内容",
                "There is no text to take out (it may be a scan): only models that read PDFs or images see what it says"
            ),
            crate::pdf::Problem::Unmapped => t!(
                "文字用的字体没有说明每个字是什么，Janus 无法取出：只有能读取 PDF 的模型看得到内容",
                "Its fonts do not say which characters they draw, so Janus cannot take the text out: only models that read PDFs see what it says"
            ),
        })?;
        (text, crate::pdf::page_count(bytes))
    } else {
        (String::from_utf8_lossy(bytes).into_owned(), None)
    };
    let cut_to_fit = !crate::inference::text_fits_window(&text, window);
    let mut text = text;
    let mut left_out = 0;
    if !file.is_pdf() && text.len() > SHOWN_BYTES {
        let mut cut = SHOWN_BYTES;
        while !text.is_char_boundary(cut) {
            cut -= 1;
        }
        left_out = text.len() - cut;
        text.truncate(cut);
    }
    Ok(Text {
        text,
        left_out,
        pages,
        cut_to_fit,
    })
}

fn size_text(bytes: usize) -> String {
    if bytes < 1024 * 1024 {
        format!("{} KB", bytes.div_ceil(1024))
    } else {
        format!("{:.1} MB", bytes as f64 / 1_048_576.0)
    }
}

/// Shows the attachment over the window; false once it is closed, by the button, a
/// click beside it or Escape.
pub(crate) fn show(context: &egui::Context, preview: &mut Preview) -> bool {
    if let Content::Loading(receive) = &preview.content {
        match receive.try_recv() {
            Ok(Ok(text)) => preview.content = Content::Text(text),
            Ok(Err(error)) => preview.content = Content::Failed(error),
            Err(mpsc::TryRecvError::Empty) => {}
            Err(mpsc::TryRecvError::Disconnected) => {
                preview.content =
                    Content::Failed(t!("无法读取附件", "Could not read the attachment").to_owned());
            }
        }
    }
    let attachment = &preview.attachment;
    let mut open = true;
    let response = Modal::new(Id::new("attachment-preview"))
        .frame(theme::floating_frame(context).inner_margin(Margin::same(20)))
        .show(context, |ui| {
            let screen = context.screen_rect();
            let width = (screen.width() - 120.).clamp(280., 760.);
            let height = (screen.height() - 220.).clamp(160., 640.);
            ui.set_width(width);
            ui.label(RichText::new(&attachment.name).strong());
            let mut detail = attachment.description();
            if let Content::Text(Text {
                pages: Some(pages), ..
            }) = &preview.content
            {
                let count = crate::i18n::count(*pages, "page", "pages");
                detail.push_str(&tf!(" · {pages} 页", " · {count}"));
            }
            ui.label(RichText::new(detail).weak());
            ui.add_space(6.);
            let converted = crate::office::kind(&attachment.name).is_some()
                || crate::office::notebook::notebook(&attachment.name);
            let note = if attachment.is_pdf() {
                Some(t!(
                    "能直接读取 PDF 的模型服务收到原文件，其他服务收到下面这些文字。",
                    "Model services that read PDFs get the file itself; others get the text below."
                ))
            } else if converted {
                Some(t!(
                    "Janus 把这个文件转成了下面的文字，模型收到的就是这些。",
                    "Janus turned this file into the text below, which is what the model gets."
                ))
            } else {
                None
            };
            if let Some(note) = note {
                ui.label(RichText::new(note).weak());
                ui.add_space(6.);
            }
            match &preview.content {
                Content::Picture => picture(ui, attachment, egui::vec2(width, height)),
                Content::Loading(_) => {
                    ui.add(egui::Spinner::new());
                }
                Content::Failed(error) => {
                    ui.label(RichText::new(error).color(theme::palette(ui.ctx()).error_text()));
                }
                Content::Text(text) => {
                    if text.cut_to_fit {
                        ui.label(RichText::new(t!(
                            "当前模型的上下文窗口放不下全文：发送时只保留开头和结尾，中间部分省略。",
                            "The current model's context window cannot hold all of it: only its start and end are sent, and the middle is left out."
                        )).color(theme::palette(ui.ctx()).error_text()));
                        ui.add_space(6.);
                    }
                    egui::ScrollArea::vertical()
                        .max_height(height)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            ui.add(
                                egui::TextEdit::multiline(&mut text.text.as_str())
                                    .font(egui::TextStyle::Monospace)
                                    .desired_width(f32::INFINITY)
                                    .frame(false),
                            );
                        });
                    if text.left_out > 0 {
                        ui.add_space(4.);
                        ui.label(
                            RichText::new(tf!(
                                "这里只显示开头的部分，后面还有 {}。",
                                "Only the beginning is shown here, not the remaining {}.",
                                size_text(text.left_out)
                            ))
                            .weak(),
                        );
                    }
                }
            }
            ui.add_space(8.);
            if ui.button(t!("关闭", "Close")).clicked() {
                open = false;
            }
        });
    open && !response.should_close()
}

/// The picture, no larger than `room` and never above its own size.
fn picture(ui: &mut egui::Ui, attachment: &Attachment, room: egui::Vec2) {
    let source = match (&attachment.data, &attachment.path) {
        (Some(_), _) => format!("bytes://attachments/{}", attachment.id),
        (None, Some(path)) => format!("file://{}", path.display()),
        (None, None) => {
            ui.label(t!("图片不可用", "The image is unavailable"));
            return;
        }
    };
    // Turned as it was taken, and made away from the window, where it can be.
    let upright = crate::ui::pictures::upright(&source, &attachment.media_type);
    crate::ui::pictures::drawn(ui.ctx(), upright.as_ref().unwrap_or(&source));
    let image = match (&attachment.data, upright) {
        (Some(bytes), Some(upright)) => {
            ui.ctx().include_bytes(source, bytes.clone());
            egui::Image::new(upright)
        }
        (Some(bytes), None) => egui::Image::from_bytes(source, bytes.clone()),
        (None, Some(upright)) => egui::Image::new(upright),
        (None, None) => egui::Image::new(source),
    };
    ui.add(
        image
            .max_size(room)
            .fit_to_original_size(1.)
            .corner_radius(6),
    );
}
