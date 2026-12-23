pub(crate) use crate::domain::execution::Spend;
use crate::ui::{
    atoms::{self, Icon},
    content,
};
use eframe::egui::{self, Align, Frame, Layout, Margin};
use std::time::Duration;

const CARET_IDLE_TIMEOUT: f64 = 1.2;

pub(crate) struct Assistant<'a> {
    pub text: &'a str,
    pub streaming: bool,
    pub receiving: bool,
}

#[derive(Default, Debug, PartialEq)]
pub(crate) enum Action {
    #[default]
    None,
    Retry,
    /// Continue from this reply in a new chat, leaving this one as it is.
    Branch,
    Undo,
    /// Change the reply's text in place, without writing it again.
    Edit,
    /// Write the reply again with this model, which becomes the chat's model.
    RetryWith(String),
    /// Show the reply written at this place, counted in the order they were written.
    Version(usize),
}

impl Spend {
    fn label(&self) -> String {
        let tokens = crate::ui::components::composer::compact_tokens(self.usage.total());
        match self.cost {
            Some(cost) => format!("{tokens} tokens · {}", dollars(cost)),
            None => format!("{tokens} tokens"),
        }
    }

    /// What a whole chat has used so far, in one line.
    pub(crate) fn chat_total(&self) -> String {
        let tokens = self.usage.total();
        let mut total = match self.cost {
            Some(cost) => tf!(
                "本对话累计 {} tokens，约 {}。",
                "This chat so far: {} tokens, about {}.",
                tokens,
                dollars(cost)
            ),
            None => tf!(
                "本对话累计 {} tokens。",
                "This chat so far: {} tokens.",
                tokens
            ),
        };
        if let Some(percent) = self.usage.cached_percent() {
            total += &tf!(
                "输入的 {percent}% 来自缓存。",
                " {percent}% of the input came from the cache."
            );
        }
        total
    }

    fn details(&self) -> String {
        let usage = &self.usage;
        let mut input = tf!("输入 {} tokens", "Input {} tokens", usage.input);
        if let Some(percent) = usage.cached_percent() {
            let cached = usage.cached;
            input += &tf!(
                "，其中 {cached}（{percent}%）来自缓存",
                ", {cached} of them ({percent}%) from the cache"
            );
        }
        if usage.cache_write > 0 {
            let written = usage.cache_write;
            input += &tf!("，{written} 写入缓存", ", {written} written to the cache");
        }
        let mut lines = vec![input];
        lines.push(tf!(
            "输出 {} tokens（含思考）",
            "Output {} tokens, thinking included",
            usage.output
        ));
        if let Some(cost) = self.cost.map(dollars) {
            lines.push(if self.estimated {
                tf!(
                    "约 {cost}，按 models.dev 公布的价格估算，以服务商账单为准",
                    "About {cost}, estimated from models.dev prices; your provider's bill shows the actual charges"
                )
            } else {
                tf!(
                    "{cost}，由服务商报告",
                    "{cost}, as your provider reported it"
                )
            });
        }
        lines.join("\n")
    }
}

/// When a reply was written, in milliseconds since 1970, and how long writing it took.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Written {
    pub at: u64,
    pub took: u64,
}

impl Written {
    /// The time alone for a reply written today, the date for one written another day;
    /// `now` in milliseconds since 1970, `offset` the seconds the clock is ahead of UTC.
    fn label(&self, now: u64, offset: i64) -> String {
        let (date, hour, minute, _) = crate::domain::date::moment(self.at, offset);
        let (today, ..) = crate::domain::date::moment(now, offset);
        if date == today {
            format!("{hour:02}:{minute:02}")
        } else if date.get(..4) == today.get(..4) {
            format!("{} {hour:02}:{minute:02}", date.get(5..).unwrap_or(&date))
        } else {
            date
        }
    }

    fn details(&self, offset: i64) -> String {
        let (date, hour, minute, second) = crate::domain::date::moment(self.at, offset);
        let seconds = self.took / 1000;
        let took = if seconds < 60 {
            tf!("{:.1} 秒", "{:.1} s", self.took as f64 / 1000.)
        } else if seconds < 3600 {
            tf!("{} 分 {} 秒", "{} min {} s", seconds / 60, seconds % 60)
        } else {
            tf!(
                "{} 小时 {} 分",
                "{} h {} min",
                seconds / 3600,
                seconds / 60 % 60
            )
        };
        tf!(
            "写于 {} {:02}:{:02}:{:02}，用时 {}",
            "Written {} at {:02}:{:02}:{:02}, took {}",
            date,
            hour,
            minute,
            second,
            took
        )
    }
}

/// A cost in US dollars, with enough digits to tell small amounts apart.
pub(crate) fn dollars(cost: f64) -> String {
    match cost {
        cost if cost <= 0. => "$0".into(),
        cost if cost < 0.0001 => "<$0.0001".into(),
        cost if cost < 0.01 => format!("${cost:.4}"),
        cost if cost < 1. => format!("${cost:.3}"),
        cost => format!("${cost:.2}"),
    }
}

/// The model that wrote a reply, and the ones it could be written again with.
pub(crate) struct ReplyModel<'a> {
    pub name: &'a str,
    pub choices: &'a [String],
}

#[derive(Clone, Default)]
struct ReplyState {
    seen_stream: bool,
    finished_at: Option<f64>,
    settles_at: f64,
    content_len: usize,
    caret_started_at: Option<f64>,
    caret_updated_at: Option<f64>,
}

impl ReplyState {
    fn update(&mut self, streaming: bool, receiving: bool, text: &str, now: f64) {
        if !streaming
            || !receiving
            || self
                .caret_updated_at
                .is_some_and(|last| now - last >= CARET_IDLE_TIMEOUT)
        {
            self.caret_started_at = None;
            self.caret_updated_at = None;
        }
        if streaming
            && receiving
            && text.len() > self.content_len
            && text
                .get(self.content_len..)
                .unwrap_or(text)
                .chars()
                .any(|ch| !ch.is_whitespace())
        {
            self.caret_started_at.get_or_insert(now);
            self.caret_updated_at = Some(now);
        }
        self.content_len = text.len();
        if streaming {
            self.seen_stream = true;
            self.finished_at = None;
        } else if self.seen_stream && self.finished_at.is_none() {
            self.finished_at = Some(now);
        }
    }

    fn actions_opacity(&self, now: f64) -> f32 {
        self.finished_at
            .map(|finished| ((now - finished.max(self.settles_at)) / 0.4).clamp(0., 1.) as f32)
            .unwrap_or(if self.seen_stream { 0. } else { 1. })
    }
}

/// A message the user sent, with the saved prompt it went with named beside its buttons.
pub(crate) fn user_with_attachments(
    ui: &mut egui::Ui,
    content: &str,
    attachments: &[crate::domain::attachment::Attachment],
    command: Option<&str>,
) -> bool {
    let mut edit = false;
    ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
        let fill = crate::ui::theme::palette(ui.ctx()).input;
        let limit = (ui.available_width() - 32.).clamp(1., 416.);
        let mut job = egui::WidgetText::from(content).into_layout_job(
            ui.style(),
            egui::FontSelection::Default,
            Align::Min,
        );
        job.wrap.max_width = limit;
        let text = ui.fonts(|fonts| fonts.layout_job(job));
        let width = text
            .size()
            .x
            .max(super::attachments::natural_width(ui.ctx(), attachments.len()).min(limit));
        ui.allocate_ui_with_layout(
            egui::vec2(width + 32., 0.),
            Layout::top_down(Align::Min),
            |ui| {
                Frame::NONE
                    .fill(fill)
                    .corner_radius(22)
                    .inner_margin(Margin::symmetric(16, 10))
                    .show(ui, |ui| {
                        ui.set_width(width);
                        super::attachments::show(ui, attachments, false);
                        if !content.is_empty() {
                            let marks = crate::ui::content::find::reserve(ui);
                            let response = ui.add(egui::Label::new(text.clone()).selectable(true));
                            crate::ui::content::find::mark(
                                ui,
                                marks,
                                &text,
                                response.rect.left_top(),
                            );
                        }
                    });
            },
        );
    });
    ui.add_space(5.);
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        if atoms::action_button(ui, Icon::Edit, t!("编辑消息", "Edit message")).clicked() {
            edit = true;
        }
        if !content.is_empty() {
            atoms::copy_button(ui, content, t!("复制消息", "Copy message"));
        }
        if let Some(name) = command {
            ui.add_space(4.);
            ui.add(
                egui::Label::new(egui::RichText::new(format!("/{name}")).small().weak())
                    .truncate()
                    .selectable(false),
            )
            .on_hover_text(t!(
                "随这条消息发送的快捷指令",
                "The saved prompt sent with this message"
            ));
        }
    });
    edit
}

pub(crate) fn assistant_text(
    ui: &mut egui::Ui,
    props: Assistant<'_>,
    preview: &mut Option<content::PreviewRequest>,
) -> f32 {
    let now = ui.input(|input| input.time);
    let state_id = ui.id().with("reply-state");
    let mut state = ui
        .data(|data| data.get_temp::<ReplyState>(state_id))
        .unwrap_or_default();
    let text = props.text;
    state.update(props.streaming, props.receiving, text, now);
    let animate = state.seen_stream
        && state
            .finished_at
            .is_none_or(|finished| now - finished < 0.4);
    let (caret, settles_at) = content::streaming_message(ui, text, animate, preview);
    state.settles_at = state.settles_at.max(settles_at);
    if let Some(started) = state.caret_started_at {
        let blink = &ui.visuals().text_cursor;
        let period = f64::from(blink.on_duration + blink.off_duration).max(0.001);
        let visible = !blink.blink || (now - started) % period < f64::from(blink.on_duration);
        if let Some(caret) = caret.filter(|_| visible) {
            ui.painter()
                .rect_filled(caret, 1., ui.visuals().text_color());
        }
        ui.ctx().request_repaint_after(Duration::from_millis(50));
    }
    let opacity = if props.streaming {
        0.
    } else {
        state.actions_opacity(now)
    };
    ui.data_mut(|data| data.insert_temp(state_id, state));
    opacity
}

/// Which of a message's replies is shown, and how many it has had.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Versions {
    pub shown: usize,
    pub count: usize,
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn assistant_actions(
    ui: &mut egui::Ui,
    text: &str,
    model: Option<ReplyModel<'_>>,
    spend: Option<Spend>,
    when: Option<Written>,
    versions: Option<Versions>,
    busy: bool,
    undoable: bool,
    opacity: f32,
) -> Action {
    if opacity < 1. {
        ui.ctx().request_repaint_after(Duration::from_millis(16));
    }
    ui.add_space(5.);
    let mut action = Action::None;
    ui.push_id("message-actions", |ui| {
        ui.multiply_opacity(opacity);
        if opacity <= 0. {
            ui.disable();
        }
        ui.spacing_mut().item_spacing.x = 2.;
        ui.horizontal(|ui| {
            if let Some(Versions { shown, count }) = versions {
                ui.add_enabled_ui(!busy && shown > 0, |ui| {
                    if atoms::action_button(
                        ui,
                        Icon::ChevronLeft,
                        t!("上一个版本", "Previous version"),
                    )
                    .clicked()
                    {
                        action = Action::Version(shown - 1);
                    }
                });
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(format!("{} / {count}", shown.saturating_add(1)))
                            .small()
                            .weak(),
                    )
                    .selectable(false),
                )
                .on_hover_text(t!(
                    "这条消息的几次回复，重新生成时保留",
                    "Reply versions for this message, kept when you regenerate"
                ));
                ui.add_enabled_ui(!busy && shown.saturating_add(1) < count, |ui| {
                    if atoms::action_button(
                        ui,
                        Icon::ChevronRight,
                        t!("下一个版本", "Next version"),
                    )
                    .clicked()
                    {
                        action = Action::Version(shown + 1);
                    }
                });
                ui.add_space(4.);
            }
            let written = !text.trim().is_empty();
            if written {
                ui.push_id("copy", |ui| atoms::copy_action(ui, text, content::html));
            }
            ui.add_enabled_ui(!busy, |ui| {
                if atoms::action_button(ui, Icon::Retry, t!("重新生成", "Regenerate")).clicked()
                {
                    action = Action::Retry;
                }
                if atoms::action_button(
                    ui,
                    Icon::Branch,
                    t!("在新对话中从这里继续", "Continue from here in a new chat"),
                )
                .clicked()
                {
                    action = Action::Branch;
                }
                if written
                    && atoms::action_button(ui, Icon::Edit, t!("编辑回复", "Edit reply")).clicked()
                {
                    action = Action::Edit;
                }
                if undoable
                    && atoms::action_button(ui, Icon::Undo, t!("撤销文件改动", "Undo file changes"))
                        .clicked()
                {
                    action = Action::Undo;
                }
                match model {
                    Some(model) if !model.choices.is_empty() => {
                        ui.add_space(4.);
                        let picked = atoms::Dropdown::new("reply-model")
                            .compact()
                            .width(0. ..=260.)
                            .searchable(t!("搜索模型", "Search models"))
                            .tooltip(t!(
                                "生成这条回复的模型 · 选择其他模型重新生成",
                                "The model that wrote this reply · pick another to regenerate"
                            ))
                            .show(
                                ui,
                                &model.name,
                                model.choices.iter().position(|choice| choice == model.name),
                                |_| model.choices.iter().map(String::as_str).collect(),
                            );
                        // Picking the model that wrote it, as when closing the menu
                        // on its checked row, writes nothing again.
                        if let Some(index) = picked.selected
                            && model.choices[index] != model.name
                        {
                            action = Action::RetryWith(model.choices[index].clone());
                        }
                    }
                    Some(model) => {
                        ui.add_space(6.);
                        ui.add(
                            egui::Label::new(egui::RichText::new(model.name).small().weak())
                                .truncate()
                                .selectable(false),
                        )
                        .on_hover_text(t!("生成这条回复的模型", "The model that wrote this reply"));
                    }
                    None => {}
                }
                if let Some(spend) = spend {
                    ui.add_space(6.);
                    ui.add(
                        egui::Label::new(egui::RichText::new(spend.label()).small().weak())
                            .truncate()
                            .selectable(false),
                    )
                    .on_hover_text(spend.details());
                }
                if let Some(written) = when {
                    let offset = crate::domain::date::utc_offset();
                    ui.add_space(6.);
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(
                                written.label(crate::domain::execution::timestamp(), offset),
                            )
                            .small()
                            .weak(),
                        )
                        .truncate()
                        .selectable(false),
                    )
                    .on_hover_text(written.details(offset));
                }
            });
        });
    });
    action
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod user_tests;
