pub(super) mod diff;

use super::{
    language::{language_for_path, normalize_language},
    preview::{PreviewRegion, PreviewRequest, browser_page, preview_request},
};
use crate::{
    domain::changes::{Diff, FileChange, LineKind},
    ui::{
        atoms::{self, TooltipExt},
        theme::{self, code_font_size},
    },
};
use diff::diff_layout;
use eframe::egui::{self, Frame, Margin, RichText};
use std::sync::Arc;

/// Code longer than this shows without highlighting: highlighting a large block holds up
/// the window for seconds the first time it is drawn (about 2 s per MiB).
const MAX_HIGHLIGHTED_BYTES: usize = 100_000;
/// While a reply streams, its code is highlighted in parts of about this many lines, each
/// ending at a blank line where one comes. The parts before the last are the same from
/// frame to frame and come from the cache, so a block is not highlighted again in full
/// for every piece of text that arrives. A finished reply is highlighted whole, since a
/// string or comment running across a cut is coloured wrongly after it.
const HIGHLIGHT_PART_LINES: usize = 16;

#[cfg(test)]
thread_local! {
    /// How many times code was laid out highlighted, for tests of what is left plain.
    pub(in crate::ui::content) static HIGHLIGHTED: std::cell::Cell<usize> =
        const { std::cell::Cell::new(0) };
}

fn highlighted_in_parts(
    ui: &egui::Ui,
    theme: &egui_extras::syntax_highlighting::CodeTheme,
    text: &str,
    language: &str,
) -> egui::text::LayoutJob {
    // Parts are cut from the start of the text, so a part, once complete, stays the same
    // as more text arrives after it.
    let mut parts = Vec::new();
    let (mut start, mut at, mut lines) = (0, 0, 0);
    while let Some(newline) = text[at..].find('\n') {
        let end = at + newline + 1;
        lines += 1;
        let blank = text[at..end].trim().is_empty();
        if lines >= HIGHLIGHT_PART_LINES * 2 || (lines >= HIGHLIGHT_PART_LINES && blank) {
            parts.push(&text[start..end]);
            (start, lines) = (end, 0);
        }
        at = end;
    }
    if start < text.len() || parts.is_empty() {
        parts.push(&text[start..]);
    }
    let mut job = egui::text::LayoutJob::default();
    for part in parts {
        let offset = job.text.len();
        let part = egui_extras::syntax_highlighting::highlight(
            ui.ctx(),
            ui.style(),
            theme,
            part,
            language,
        );
        job.text.push_str(&part.text);
        job.sections
            .extend(part.sections.into_iter().map(|mut section| {
                section.byte_range =
                    section.byte_range.start + offset..section.byte_range.end + offset;
                section
            }));
    }
    job
}

/// Code of at least this size is kept highlighted across frames.
const KEPT_FROM_BYTES: usize = 2048;
/// How much highlighted code is kept, counting its text and its coloured sections.
const KEPT_BYTES: usize = 32 * 1024 * 1024;

/// `text` highlighted, kept from frame to frame for a block of some size: egui forgets
/// highlighting the first frame a block is not drawn, as when it scrolls out of view, and
/// a long block would hold up the window each time it came back.
fn highlighted(
    ui: &egui::Ui,
    theme: &egui_extras::syntax_highlighting::CodeTheme,
    text: &str,
    language: &str,
) -> egui::text::LayoutJob {
    use std::{
        collections::HashMap,
        hash::{Hash, Hasher},
        sync::Mutex,
    };
    #[derive(Default)]
    struct Kept {
        jobs: HashMap<u64, (egui::text::LayoutJob, usize, u64)>,
        bytes: usize,
        clock: u64,
    }
    let highlight =
        || egui_extras::syntax_highlighting::highlight(ui.ctx(), ui.style(), theme, text, language);
    if text.len() < KEPT_FROM_BYTES {
        return highlight();
    }
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    (text, language, theme, &ui.style().override_font_id).hash(&mut hasher);
    egui::TextStyle::Monospace
        .resolve(ui.style())
        .hash(&mut hasher);
    let key = hasher.finish();
    let store = ui.ctx().data_mut(|data| {
        data.get_temp_mut_or_default::<Arc<Mutex<Kept>>>(egui::Id::new("kept-highlighting"))
            .clone()
    });
    let lock = || store.lock().unwrap_or_else(|error| error.into_inner());
    {
        let mut kept = lock();
        kept.clock += 1;
        let clock = kept.clock;
        if let Some((job, _, used)) = kept.jobs.get_mut(&key) {
            *used = clock;
            return job.clone();
        }
    }
    let job = highlight();
    let bytes =
        job.text.len() + job.sections.len() * std::mem::size_of::<egui::text::LayoutSection>();
    if bytes <= KEPT_BYTES {
        let mut kept = lock();
        while kept.bytes + bytes > KEPT_BYTES {
            let Some(oldest) = kept
                .jobs
                .iter()
                .min_by_key(|(_, (.., used))| *used)
                .map(|(key, _)| *key)
            else {
                break;
            };
            if let Some((_, size, _)) = kept.jobs.remove(&oldest) {
                kept.bytes -= size;
            }
        }
        kept.bytes += bytes;
        let clock = kept.clock;
        kept.jobs.insert(key, (job.clone(), bytes, clock));
    }
    job
}

pub(crate) fn code(
    ui: &mut egui::Ui,
    source: &str,
    language: &str,
    path: Option<&str>,
    preview: &mut Option<PreviewRequest>,
) {
    let language = normalize_language(language);
    let diff = (language == "diff").then(|| Diff::from_patch(source.into()));
    code_block(ui, source, &language, path, diff.as_ref(), preview, false);
}

/// A code block in a reply still arriving: highlighted in parts, so the parts already
/// complete are not highlighted again with every piece of text.
pub(crate) fn streaming_code(
    ui: &mut egui::Ui,
    source: &str,
    language: &str,
    preview: &mut Option<PreviewRequest>,
) {
    let language = normalize_language(language);
    let diff = (language == "diff").then(|| Diff::from_patch(source.into()));
    code_block(ui, source, &language, None, diff.as_ref(), preview, true);
}

pub(crate) fn file_change(
    ui: &mut egui::Ui,
    change: &FileChange,
    preview: &mut Option<PreviewRequest>,
) {
    let diff = text_diff(ui, change.before.as_deref().unwrap_or(""), &change.after);
    code_block(
        ui,
        &change.after,
        &language_for_path(&change.path),
        Some(&change.path),
        Some(&diff),
        preview,
        false,
    );
}

pub(crate) fn text_diff(ui: &egui::Ui, before: &str, after: &str) -> Arc<Diff> {
    diff::kept(ui, before, after)
}

fn code_block(
    ui: &mut egui::Ui,
    source: &str,
    language: &str,
    path: Option<&str>,
    diff: Option<&Diff>,
    preview: &mut Option<PreviewRequest>,
    streaming: bool,
) {
    let label = path.unwrap_or(language);
    let request = preview_request(language, source, label);
    let preview_id = ui.next_auto_id().with("inline-preview");
    let selected_id = egui::Id::new("selected-inline-preview");
    let mut showing_preview = request.is_some()
        && ui.data(|data| data.get_temp::<egui::Id>(selected_id) == Some(preview_id));
    let width = (ui.available_width() * 0.85).min(600.);
    let padding = Margin::symmetric(12, 10);
    let colors = theme::palette(ui.ctx());
    Frame::NONE
        .fill(colors.code_background())
        .corner_radius(6)
        .inner_margin(padding)
        .show(ui, |ui| {
            ui.set_width((width - padding.sum().x).max(0.));
            ui.spacing_mut().item_spacing = egui::vec2(6., 6.);
            let font_size = code_font_size(ui.ctx());
            ui.style_mut().override_font_id = None;
            ui.style_mut().text_styles.insert(
                egui::TextStyle::Monospace,
                egui::FontId::monospace(font_size),
            );
            ui.allocate_ui_with_layout(
                egui::vec2(ui.available_width(), 24.),
                egui::Layout::right_to_left(egui::Align::Center),
                |ui| {
                    ui.push_id("copy-code", |ui| {
                        atoms::copy_button(ui, source, t!("复制代码", "Copy code"))
                    });
                    if diff.is_none()
                        && ui
                            .small_button(
                                RichText::new(t!("保存…", "Save…")).size(code_font_size(ui.ctx())),
                            )
                            .on_hover_text(t!("把这段代码存成文件", "Save this code as a file"))
                            .clicked()
                    {
                        save(ui.ctx(), language, source);
                    }
                    if request.is_some()
                        && ui
                            .small_button(
                                RichText::new(if showing_preview {
                                    t!("代码", "Code")
                                } else {
                                    t!("预览", "Preview")
                                })
                                .size(code_font_size(ui.ctx())),
                            )
                            .clicked()
                    {
                        showing_preview = !showing_preview;
                        ui.data_mut(|data| {
                            if showing_preview {
                                data.insert_temp(selected_id, preview_id);
                            } else {
                                data.remove::<egui::Id>(selected_id);
                            }
                        });
                        ui.ctx().request_repaint();
                    }
                    // A Mermaid diagram is drawn only in the browser, which may load
                    // the library; the preview here reaches no network.
                    let diagram = request.is_none() && language == "mermaid";
                    if (request.is_some() || diagram)
                        && ui
                            .small_button(
                                RichText::new(t!("浏览器", "Browser"))
                                    .size(code_font_size(ui.ctx())),
                            )
                            .on_hover_text(if diagram {
                                t!(
                                    "在浏览器中画出这张图：页面会从 jsDelivr、unpkg 或 npmmirror 加载 Mermaid",
                                    "Draw this diagram in the browser, which loads Mermaid from jsDelivr, unpkg or npmmirror"
                                )
                            } else {
                                t!(
                                    "在浏览器中打开：页面可以联网，加载它引用的脚本和样式",
                                    "Open in the browser, where the page can reach the network for the scripts and styles it uses"
                                )
                            })
                            .clicked()
                    {
                        let page = match &request {
                            Some(request) => Some(request.html.clone()),
                            None => browser_page(language, source),
                        };
                        if let Some(page) = page {
                            open_in_browser(ui.ctx(), &page);
                        }
                    }
                    if let Some(diff) = diff {
                        ui.add(
                            egui::Label::new(
                                RichText::new(format!("−{}", diff.removed))
                                    .size(code_font_size(ui.ctx()))
                                    .color(colors.diff_removed_text()),
                            )
                            .selectable(false),
                        );
                        ui.add(
                            egui::Label::new(
                                RichText::new(format!("+{}", diff.added))
                                    .size(code_font_size(ui.ctx()))
                                    .color(colors.diff_added_text()),
                            )
                            .selectable(false),
                        );
                    }
                    ui.add_sized(
                        [ui.available_width(), 20.],
                        egui::Label::new(
                            RichText::new(label)
                                .size(code_font_size(ui.ctx()))
                                .color(colors.muted),
                        )
                        .truncate()
                        .selectable(false)
                        .halign(egui::Align::Min),
                    )
                    .tooltip(label);
                },
            );
            if showing_preview {
                #[cfg(any(target_os = "linux", target_os = "windows"))]
                if crate::platform::desktop::fallback_needed(ui.ctx()) {
                    let svg = language == "svg"
                        || super::language::markup_language(source) == Some("svg");
                    crate::platform::desktop::fallback(
                        ui,
                        source,
                        &request.as_ref().unwrap().html,
                        svg,
                    );
                    return;
                }
                let (rect, _) = ui.allocate_exact_size(
                    egui::vec2(ui.available_width(), 320.),
                    egui::Sense::hover(),
                );
                ui.painter().rect_filled(rect, 0., colors.main);
                let mut request = request.unwrap();
                request.region = Some(PreviewRegion {
                    rect,
                    clip: ui.clip_rect(),
                });
                *preview = Some(request);
                return;
            }
            let theme = egui_extras::syntax_highlighting::CodeTheme::from_style(ui.style());
            let highlight_language = super::language::syntax_token(language);
            let plain = |ui: &egui::Ui, text: &str, wrap_width: f32| {
                ui.fonts(|fonts| {
                    fonts.layout_job(egui::text::LayoutJob::simple(
                        text.into(),
                        egui::FontId::monospace(font_size),
                        ui.visuals().text_color(),
                        wrap_width,
                    ))
                })
            };
            let highlights =
                diff.is_none() && language != "text" && source.len() <= MAX_HIGHLIGHTED_BYTES;
            let layout = |ui: &egui::Ui, text: &str, wrap_width: f32| {
                let mut job = if let Some(diff) = diff {
                    diff_layout(ui, diff)
                } else if !highlights {
                    return plain(ui, text, wrap_width);
                } else {
                    #[cfg(test)]
                    HIGHLIGHTED.with(|count| count.set(count.get() + 1));
                    if streaming {
                        highlighted_in_parts(ui, &theme, text, highlight_language)
                    } else {
                        highlighted(ui, &theme, text, highlight_language)
                    }
                };
                job.wrap.max_width = wrap_width;
                ui.fonts(|fonts| fonts.layout_job(job))
            };
            let text = diff.map(|diff| diff.source.as_str()).unwrap_or(source);
            let background = ui.painter().add(egui::Shape::Noop);
            let marks = super::find::reserve(ui);
            // A label rather than a read-only text box, so a selection that starts in the
            // prose around it runs through the code too and copies it.
            let span = ui.available_rect_before_wrap().x_range();
            // Highlighting takes about 2 ms a kilobyte the first time, and a chat opened
            // or scrolled back lays out every message of the page at once. A block out of
            // view is laid out plain, in the same font and so the same size, until it is
            // scrolled to.
            let width = ui.available_width();
            let galley = if highlights {
                let galley = plain(ui, text, width);
                let room = egui::Rect::from_min_size(ui.cursor().min, galley.size());
                if ui.is_rect_visible(room.expand(300.)) {
                    layout(ui, text, width)
                } else {
                    galley
                }
            } else {
                layout(ui, text, width)
            };
            let response = ui.add(egui::Label::new(galley.clone()).selectable(true));
            let galley_pos = response.rect.left_top();
            super::find::mark(ui, marks, &galley, galley_pos);
            if let Some(diff) = diff {
                let shapes = galley
                    .rows
                    .iter()
                    .filter_map(|row| {
                        let section = row.glyphs.first()?.section_index as usize;
                        let color = match diff.lines.get(section)?.kind {
                            LineKind::Added => colors.diff_added_background(),
                            LineKind::Removed => colors.diff_removed_background(),
                            LineKind::Context => return None,
                        };
                        let rect = egui::Rect::from_min_max(
                            egui::pos2(span.min, galley_pos.y + row.rect.top()),
                            egui::pos2(span.max, galley_pos.y + row.rect.bottom()),
                        );
                        Some(egui::Shape::rect_filled(rect, 0., color))
                    })
                    .collect();
                ui.painter().set(background, egui::Shape::Vec(shapes));
            }
        });
    ui.add_space(4.);
}

/// Opens a page in the browser, where unlike the preview it may reach the network, as
/// pages that load a chart or style library from a CDN need. It is saved under a name
/// of its contents in the temporary folder, marked as UTF-8 for pages that do not say.
/// Writes `source` to a file the user chooses, named for its language.
fn save(context: &egui::Context, language: &str, source: &str) {
    let extension = super::language::extension(language);
    let chosen = crate::platform::dialogs::choose_save(
        t!("保存代码", "Save code"),
        &format!("code.{extension}"),
        (t!("代码", "Code"), extension),
    );
    let failed = match chosen {
        Ok(Some(target)) => std::fs::write(target, source).err().map(|e| e.to_string()),
        Ok(None) => None,
        Err(error) => Some(error),
    };
    if let Some(error) = failed {
        crate::ui::components::toast::post(
            context,
            tf!(
                "无法保存代码：{error}",
                "The code could not be saved: {error}"
            ),
            true,
        );
    }
}

fn open_in_browser(context: &egui::Context, html: &str) {
    use std::hash::{Hash, Hasher};
    let mut hash = std::hash::DefaultHasher::new();
    html.hash(&mut hash);
    let directory = std::env::temp_dir().join("janus-preview");
    let path = directory.join(format!("{:016x}.html", hash.finish()));
    let saved = std::fs::create_dir_all(&directory)
        .and_then(|()| std::fs::write(&path, format!("\u{feff}{html}")));
    if let Ok(url) = saved
        .map_err(drop)
        .and_then(|()| reqwest::Url::from_file_path(&path))
    {
        context.open_url(egui::OpenUrl::new_tab(url));
    }
}
