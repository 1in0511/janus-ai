//! What the last model call held: a meter beside the message field, and the panel it opens.
use super::{composer::compact_tokens, message::Spend};
use crate::{
    domain::{
        context::{Content, ContextUsage, Frame, Part, UsageSource},
        execution::{Step, StepKind, Usage},
    },
    ui::theme,
};
use eframe::egui::{self, Color32, RichText, Sense, Vec2};

pub(crate) struct Context<'a> {
    pub usage: &'a ContextUsage,
    /// What the model takes in all.
    pub window: u32,
    /// The steps of the latest request.
    pub steps: &'a [Step],
    /// What the last model call cost, and what the whole chat has used so far.
    pub last_cost: Option<f64>,
    pub spend: Option<Spend>,
    /// Whether the text of the last call is still there to be shown.
    pub sent: bool,
}

const WIDTH: f32 = 340.;
const BAR: f32 = 10.;
/// Between two fills that touch.
const GAP: f32 = 2.;

/// How much of the model's window the latest call used, e.g. `12.3K / 200K`. A click opens
/// the panel. True when the text that was sent is asked for.
pub(crate) fn meter(ui: &mut egui::Ui, context: &Context) -> bool {
    let window = u64::from(context.window);
    let share = context.usage.tokens as f64 / window.max(1) as f64;
    let frame = context.usage.frame.as_ref();
    let text = RichText::new(format!(
        "{} / {}",
        compact_tokens(context.usage.tokens),
        compact_tokens(window)
    ))
    .small();
    // Where calls are folded, a frame never grows into the limit.
    let folds = frame.is_some_and(|frame| frame.calls() != (0, 0));
    let text = if share >= 0.9 && !folds {
        text.color(theme::palette(ui.ctx()).error_text())
    } else {
        text.weak()
    };
    let button = egui::Button::new(text)
        .frame(false)
        .min_size(egui::vec2(0., 28.));
    let mut response = ui.add(button);
    let popup = response.id.with("context-panel");
    let open = ui.memory(|memory| memory.is_popup_open(popup));
    if !open {
        response = response.on_hover_text(summary(context));
    }
    if response.clicked() {
        ui.memory_mut(|memory| memory.toggle_popup(popup));
    }
    let screen = ui.ctx().screen_rect().shrink(8.);
    let margin = egui::Frame::popup(ui.style()).total_margin().sum();
    let width = WIDTH.min(screen.width() - margin.x);
    let height = (response.rect.top() - screen.top() - margin.y - 8.).max(120.);
    let mut anchor = response;
    anchor.rect.min.x = (anchor.rect.right() - width - margin.x).max(screen.left());
    anchor.rect.min.y -= 6.;
    let mut show_sent = false;
    egui::popup::popup_above_or_below_widget(
        ui,
        popup,
        &anchor,
        egui::AboveOrBelow::Above,
        egui::popup::PopupCloseBehavior::CloseOnClickOutside,
        |ui| {
            ui.set_width(width);
            egui::ScrollArea::vertical()
                .max_height(height)
                // At once as high as it needs to be, not as far as the last frame's place
                // left room for.
                .min_scrolled_height(height)
                .show(ui, |ui| {
                    egui::Frame::NONE
                        .inner_margin(egui::Margin::symmetric(8, 6))
                        .show(ui, |ui| {
                            ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                                show_sent = panel(ui, context);
                            });
                        });
                });
        },
    );
    if show_sent {
        ui.memory_mut(|memory| memory.close_popup());
    }
    show_sent
}

/// The meter in a sentence.
fn summary(context: &Context) -> String {
    let ContextUsage { tokens, source, .. } = context.usage;
    let how = match source {
        UsageSource::Reported => t!("模型服务报告", "reported by the model service"),
        UsageSource::Calibrated => t!(
            "按上次报告校准的估算",
            "estimated, calibrated to the last report"
        ),
        UsageSource::Estimated => t!("估算", "estimated"),
    };
    let share = *tokens as f64 / f64::from(context.window.max(1));
    let mut hint = tf!(
        "上下文：上次模型调用用了 {tokens} tokens（{how}），占模型上限的 {:.0}%。点击查看详情。",
        "Context: the last model call took {tokens} tokens ({how}), {:.0}% of the model limit. Click for details.",
        share * 100.
    );
    if let Some(spend) = &context.spend {
        hint.push('\n');
        hint.push_str(&spend.chat_total());
    }
    hint
}

fn panel(ui: &mut egui::Ui, context: &Context) -> bool {
    let mut show_sent = false;
    ui.spacing_mut().item_spacing.y = 6.;
    let usage = context.usage;
    let window = u64::from(context.window);
    ui.horizontal_wrapped(|ui| {
        let about = match usage.source {
            UsageSource::Reported => "",
            _ => "≈ ",
        };
        ui.label(
            RichText::new(format!("{about}{} tokens", compact_tokens(usage.tokens)))
                .size(theme::font_size(ui.ctx()) + 4.)
                .strong(),
        );
        ui.label(
            RichText::new(tf!(
                "占 {} 窗口的 {:.0}%",
                "{1:.0}% of the {0} window",
                compact_tokens(window),
                usage.tokens as f64 * 100. / window.max(1) as f64
            ))
            .weak(),
        );
    });
    if let Some(frame) = usage.frame.as_ref().filter(|frame| frame.tokens() > 0) {
        bar(ui, frame);
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 3.;
            for part in &frame.parts {
                row(ui, part, frame.tokens());
            }
        });
        let (lines, full) = frame.calls();
        if lines + full > 0 {
            ui.add(
                egui::Label::new(
                    RichText::new(t!(
                        "一个步骤留在视野里的花费超过它的用处时，就折叠成一行。模型随时能读回原文：没有内容被删除，也没有被改写成摘要。",
                        "A step folds into one line once keeping it in view costs more than it is worth. The model can read any of them back in full: nothing is deleted or rewritten as a summary."
                    ))
                    .small()
                    .weak(),
                )
                .wrap(),
            );
        }
    }
    let calls: Vec<Usage> = context
        .steps
        .iter()
        .filter(|step| step.kind == StepKind::Model)
        .filter_map(|step| step.usage)
        .collect();
    if let Some(last) = calls.last() {
        ui.separator();
        ui.label(t!("最近一次调用", "The last call"));
        ui.label(RichText::new(call_text(last, context.last_cost)).weak());
        if calls.len() > 1 {
            history(ui, &calls);
        }
    }
    if let Some(spend) = &context.spend {
        ui.label(RichText::new(spend.chat_total()).weak());
    }
    if context.sent {
        show_sent = ui
            .link(t!("查看发给模型的内容…", "See what was sent…"))
            .clicked();
    }
    show_sent
}

/// What one model call read and wrote.
fn call_text(usage: &Usage, cost: Option<f64>) -> String {
    let mut parts = Vec::new();
    let fresh = usage.input.saturating_sub(usage.cached);
    if usage.cached > 0 {
        parts.push(tf!(
            "{} 来自缓存（{:.0}%）",
            "{} from the cache ({:.0}%)",
            compact_tokens(usage.cached),
            usage.cached as f64 * 100. / usage.input.max(1) as f64
        ));
        parts.push(tf!("{} 新输入", "{} new", compact_tokens(fresh)));
    } else {
        parts.push(tf!("{} 输入", "{} read", compact_tokens(fresh)));
    }
    parts.push(tf!("{} 输出", "{} written", compact_tokens(usage.output)));
    if let Some(cost) = cost {
        parts.push(super::message::dollars(cost));
    }
    parts.join(" · ")
}

fn dark(ui: &egui::Ui) -> bool {
    ui.visuals().dark_mode
}

/// Four kinds, by what became of the words: always there, in short, asked now, in full.
/// The three hues are told apart by everyone in both themes, in any order.
fn colour(ui: &egui::Ui, content: Content) -> Color32 {
    let (light, dark_mode) = match content {
        Content::Tools | Content::Instructions => (0x9a9a9a, 0x8c8c8c),
        Content::Earlier | Content::Lines => (0x00b894, 0x00a888),
        Content::Request => (0xf47230, 0xe76624),
        Content::Picked | Content::Steps => (0x257de0, 0x338ced),
    };
    let hex: u32 = if dark(ui) { dark_mode } else { light };
    let [_, red, green, blue] = hex.to_be_bytes();
    Color32::from_rgb(red, green, blue)
}

/// The parts of the frame, side by side.
fn bar(ui: &mut egui::Ui, frame: &Frame) {
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), BAR), Sense::hover());
    response.widget_info(|| {
        let parts: Vec<String> = (frame.parts.iter())
            .map(|part| format!("{} {}", name(part), part.tokens))
            .collect();
        egui::WidgetInfo::labeled(egui::WidgetType::ProgressIndicator, true, parts.join(", "))
    });
    let total = frame.tokens().max(1) as f32;
    // What is too small to be seen still gets a sliver.
    let least = 2.;
    let room = rect.width() - (GAP + least) * frame.parts.len().saturating_sub(1) as f32 - least;
    let mut x = rect.left();
    let mut pointed = None;
    let pointer = response.hover_pos().map(|at| at.x);
    for part in &frame.parts {
        let width = least + part.tokens as f32 / total * room.max(0.);
        let area = egui::Rect::from_min_size(egui::pos2(x, rect.top()), Vec2::new(width, BAR));
        ui.painter().rect_filled(area, 2., colour(ui, part.content));
        if pointer.is_some_and(|at| at >= area.left() && at < area.right() + GAP) {
            pointed = Some(part);
        }
        x += width + GAP;
    }
    if let Some(part) = pointed {
        response.on_hover_text(format!(
            "{}\n{} tokens · {}",
            name(part),
            compact_tokens(part.tokens),
            percent(part.tokens, frame.tokens())
        ));
    }
}

/// What a part is called, with how many there are of it.
fn name(part: &Part) -> String {
    let count = part.count;
    match part.content {
        Content::Tools => tf!("{count} 个工具的说明", "Descriptions of {count} tools"),
        Content::Instructions => t!("指令与规则", "Instructions and rules").into(),
        Content::Earlier => t!("之前的请求和回复", "Earlier requests and replies").into(),
        Content::Lines if count == 1 => {
            t!("1 个较早的步骤，一行", "1 older step, in one line").into()
        }
        Content::Lines => tf!(
            "{count} 个较早的步骤，各一行",
            "{count} older steps, one line each"
        ),
        Content::Picked if count == 1 => t!("1 个较早的步骤，全文", "1 older step, in full").into(),
        Content::Picked => tf!("{count} 个较早的步骤，全文", "{count} older steps, in full"),
        Content::Request => t!("当前的请求", "The current request").into(),
        Content::Steps if count == 1 => {
            t!("最近 1 个步骤，全文", "The latest step, in full").into()
        }
        Content::Steps => tf!(
            "最近 {count} 个步骤，全文",
            "The latest {count} steps, in full"
        ),
    }
}

fn percent(tokens: u64, total: u64) -> String {
    match tokens as f64 * 100. / total.max(1) as f64 {
        share if share < 0.5 => "<1%".into(),
        share => format!("{share:.0}%"),
    }
}

fn row(ui: &mut egui::Ui, part: &Part, total: u64) {
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(8.), Sense::hover());
        ui.painter().rect_filled(rect, 2., colour(ui, part.content));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let share = RichText::new(percent(part.tokens, total)).weak();
            // One under the other, whatever the numbers.
            let column = egui::vec2(theme::font_size(ui.ctx()) * 2.6, ui.available_height());
            ui.allocate_ui_with_layout(
                column,
                egui::Layout::right_to_left(egui::Align::Center),
                |ui| {
                    ui.set_min_width(column.x);
                    ui.label(share);
                },
            );
            ui.label(compact_tokens(part.tokens));
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.add(egui::Label::new(name(part)).truncate());
            });
        });
    });
}

/// One bar for each model call of the request, the latest at the right: what came from the
/// service's cache, and on top of it what was new.
fn history(ui: &mut egui::Ui, calls: &[Usage]) {
    const HEIGHT: f32 = 36.;
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), HEIGHT), Sense::hover());
    let shown = calls.len().min((rect.width() / 4.) as usize).max(1);
    let first = calls.len() - shown;
    let step = (rect.width() / shown as f32).min(14.);
    let most = calls[first..].iter().map(|call| call.input).max();
    let most = most.unwrap_or(0).max(1) as f32;
    let palette = theme::palette(ui.ctx());
    let (kept, fresh) = (palette.neutral(200), colour(ui, Content::Steps));
    let kept = if dark(ui) {
        Color32::from_gray(96)
    } else {
        kept
    };
    let pointed = response
        .hover_pos()
        .map(|at| ((at.x - rect.left()) / step) as usize)
        .filter(|&i| i < shown);
    for (i, call) in calls[first..].iter().enumerate() {
        let left = rect.left() + i as f32 * step;
        let right = left + (step - GAP).max(2.);
        let height = |tokens: u64| tokens as f32 / most * HEIGHT;
        let cached = height(call.cached.min(call.input));
        let bottom = rect.bottom();
        if cached >= 1. {
            let area = egui::Rect::from_min_max(
                egui::pos2(left, bottom - cached),
                egui::pos2(right, bottom),
            );
            ui.painter().rect_filled(area, 0., kept);
        }
        let new = height(call.input.saturating_sub(call.cached)).max(1.);
        let gap = if cached >= 1. { 1. } else { 0. };
        let area = egui::Rect::from_min_max(
            egui::pos2(left, (bottom - cached - gap - new).max(rect.top())),
            egui::pos2(right, bottom - cached - gap),
        );
        ui.painter().rect_filled(area, 1., fresh);
        if pointed == Some(i) {
            ui.painter().rect_stroke(
                egui::Rect::from_min_max(egui::pos2(left, rect.top()), egui::pos2(right, bottom)),
                1.,
                egui::Stroke::new(1_f32, palette.muted),
                egui::StrokeKind::Outside,
            );
        }
    }
    response.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::WidgetType::Other,
            true,
            tf!(
                "这个请求的 {} 次模型调用各读了多少",
                "What each of the {} model calls of this request read",
                calls.len()
            ),
        )
    });
    if let Some(i) = pointed {
        response.on_hover_text(format!(
            "{}\n{}",
            tf!("第 {} 次调用", "Call {}", first + i + 1),
            call_text(&calls[first + i], None)
        ));
    }
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.;
        for (colour, label) in [
            (kept, t!("来自缓存", "from the cache")),
            (fresh, t!("新输入", "new")),
        ] {
            let (rect, _) = ui.allocate_exact_size(Vec2::splat(8.), Sense::hover());
            ui.painter().rect_filled(rect, 2., colour);
            ui.label(RichText::new(label).small().weak());
            ui.add_space(8.);
        }
    });
}

#[cfg(test)]
mod tests;
