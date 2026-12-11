use crate::ui::theme;
use eframe::egui::{self, Frame, Margin, RichText, Stroke};
use std::time::Duration;

const TAIL_LINES: usize = 6;
const TAIL_CHARACTERS: usize = 480;

// Treat stdout and stderr as log channels: package managers use stderr for
// normal download progress too. A channel alone does not indicate an error.
pub(super) fn live(
    ui: &mut egui::Ui,
    stdout: &str,
    stderr: &str,
    elapsed_ms: u64,
    truncated: bool,
) {
    let response = Frame::NONE
        .inner_margin(Margin {
            left: 24,
            right: 0,
            top: 2,
            bottom: 4,
        })
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 3.;
            ui.label(
                RichText::new(tf!("运行中 · {} s", "Running · {} s", elapsed_ms / 1000))
                    .size(theme::trace_body_font_size(ui.ctx()) - 1.)
                    .color(theme::palette(ui.ctx()).neutral(140)),
            );
            let stdout = normalize(stdout);
            let stderr = normalize(stderr);
            let available = if stdout.trim().is_empty() || stderr.trim().is_empty() {
                TAIL_LINES
            } else {
                TAIL_LINES / 2
            };
            let mut visible = false;
            for text in [&stdout, &stderr] {
                let tail = tail(text, available);
                if !tail.is_empty() {
                    visible = true;
                    ui.add(
                        egui::Label::new(
                            RichText::new(tail)
                                .monospace()
                                .size(theme::trace_body_font_size(ui.ctx()) - 1.)
                                .line_height(Some(17.))
                                .color(theme::palette(ui.ctx()).neutral(110)),
                        )
                        .wrap()
                        .selectable(true),
                    );
                }
            }
            if !visible {
                ui.label(
                    RichText::new(t!("等待命令输出…", "Waiting for command output…"))
                        .size(theme::trace_body_font_size(ui.ctx()) - 1.)
                        .color(theme::palette(ui.ctx()).neutral(140)),
                );
            }
            if truncated {
                ui.label(
                    RichText::new(t!(
                        "仅保留最近的命令输出",
                        "Showing only the latest command output"
                    ))
                    .size(theme::trace_body_font_size(ui.ctx()) - 1.)
                    .color(theme::palette(ui.ctx()).neutral(140)),
                );
            }
        });
    let rect = response.response.rect;
    ui.painter().vline(
        rect.left() + 8.,
        rect.y_range(),
        Stroke::new(1.0_f32, theme::palette(ui.ctx()).border),
    );
    ui.ctx().request_repaint_after(Duration::from_secs(1));
}

fn tail(text: &str, max_lines: usize) -> String {
    let lines: Vec<_> = text.lines().rev().take(max_lines).collect();
    let result = lines.into_iter().rev().collect::<Vec<_>>().join("\n");
    let characters = result.chars().count();
    if characters > TAIL_CHARACTERS {
        format!(
            "…{}",
            result
                .chars()
                .skip(characters - TAIL_CHARACTERS)
                .collect::<String>()
        )
    } else {
        result
    }
}

// Strip terminal escape sequences and interpret carriage-return progress lines.
// Keep raw tool output intact; normalization is only for presentation.
pub(super) fn normalize(source: &str) -> String {
    enum Escape {
        None,
        Start,
        Csi,
        Osc,
        OscEnd,
    }
    let mut escape = Escape::None;
    let mut result = String::new();
    let mut line = String::new();
    let mut replace_line = false;
    for ch in source.chars() {
        match escape {
            Escape::Start => {
                escape = match ch {
                    '[' => Escape::Csi,
                    ']' => Escape::Osc,
                    _ => Escape::None,
                };
                continue;
            }
            Escape::Csi => {
                if ('\u{40}'..='\u{7e}').contains(&ch) {
                    escape = Escape::None;
                }
                continue;
            }
            Escape::Osc => {
                if ch == '\u{7}' {
                    escape = Escape::None;
                } else if ch == '\u{1b}' {
                    escape = Escape::OscEnd;
                }
                continue;
            }
            Escape::OscEnd => {
                escape = if ch == '\\' {
                    Escape::None
                } else {
                    Escape::Osc
                };
                continue;
            }
            Escape::None => {}
        }
        match ch {
            '\u{1b}' => escape = Escape::Start,
            '\r' => replace_line = true,
            '\n' => {
                result.push_str(&line);
                result.push('\n');
                line.clear();
                replace_line = false;
            }
            '\u{8}' => {
                line.pop();
            }
            _ if !ch.is_control() || ch == '\t' => {
                if replace_line {
                    line.clear();
                    replace_line = false;
                }
                line.push(ch);
            }
            _ => {}
        }
    }
    result.push_str(&line);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_progress_replaces_old_lines_without_showing_ansi_codes() {
        assert_eq!(
            normalize("Collecting\r\n\u{1b}[32m10%\u{1b}[0m\r50%\r100%\nInstalled\n"),
            "Collecting\n100%\nInstalled\n"
        );
        assert_eq!(
            normalize("\u{1b}]8;;https://example.com\u{1b}\\package\u{1b}]8;;\u{1b}\\"),
            "package"
        );
        let progress = (0..20)
            .map(|n| format!("Downloading package {n}\n"))
            .collect::<String>();
        let visible = tail(&progress, TAIL_LINES);
        assert!(!visible.contains("package 13\n"));
        assert!(visible.contains("package 19"));
        assert_eq!(visible.lines().count(), TAIL_LINES);
        assert!(tail(&"进度".repeat(500), TAIL_LINES).chars().count() <= TAIL_CHARACTERS + 1);
    }
}
