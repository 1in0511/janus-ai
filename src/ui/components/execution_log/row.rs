use crate::domain::tool::ToolIcon;
use crate::{
    domain::execution::{Step, StepKind},
    ui::atoms::Icon,
};

pub(super) struct Row {
    pub icon: Icon,
    pub label: String,
    pub chip: String,
    pub mono: bool,
}

pub(super) fn describe(step: &Step) -> Row {
    if step.kind == StepKind::Model {
        return Row {
            icon: Icon::Sparkle,
            label: t!("模型响应", "Model response").into(),
            chip: step.detail.clone(),
            mono: false,
        };
    }
    if let Some(display) = &step.display {
        return Row {
            icon: match display.icon {
                ToolIcon::Document => Icon::Document,
                ToolIcon::Folder => Icon::Folder,
                ToolIcon::Edit => Icon::Edit,
                ToolIcon::Terminal => Icon::Terminal,
                ToolIcon::Sparkle => Icon::Sparkle,
            },
            label: display.label.clone(),
            chip: display.chip.clone(),
            mono: display.mono,
        };
    }
    // Historical records predate structured presentation. Keep a neutral fallback.
    let (label, target) = step.title.split_once(" · ").unwrap_or((&step.title, ""));
    Row {
        icon: Icon::Document,
        label: label.into(),
        chip: target.into(),
        mono: !target.is_empty(),
    }
}
