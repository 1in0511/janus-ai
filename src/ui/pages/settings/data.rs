use super::{DataAction, DataInfo, controls};
use crate::{
    domain::execution::{ModelSpend, MonthSpend},
    ui::components::{composer::compact_tokens, message::dollars},
};
use eframe::egui::{self, RichText};

pub(super) fn size(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MiB", bytes as f64 / 1048576.)
    } else if bytes >= 1024 {
        format!("{:.1} KiB", bytes as f64 / 1024.)
    } else {
        format!("{bytes} B")
    }
}

pub(super) fn show(ui: &mut egui::Ui, info: &DataInfo) -> Option<DataAction> {
    let mut action = None;
    controls::section(
        ui,
        t!("本地数据", "Local data"),
        t!(
            "对话和设置以 SQLite 结构化存储；每天第一次启动时会在 backups 文件夹里留一份副本，保留最近三份。",
            "Chats and settings are stored in SQLite. On the first start each day a copy goes to the backups folder, and the newest three are kept."
        ),
    );
    if let Some(path) = &info.path {
        ui.add(egui::Label::new(RichText::new(path.display().to_string()).weak()).wrap());
    }
    let (conversations, data) = (info.conversations, size(info.database_bytes));
    let chats = crate::i18n::count(conversations, "chat", "chats");
    ui.label(tf!(
        "{conversations} 个对话 · 数据文件 {data}",
        "{chats} · data file {data}"
    ));
    if info.backups > 0 {
        let (backups, bytes) = (info.backups, size(info.backup_bytes));
        let copies = crate::i18n::count(backups, "backup", "backups");
        ui.label(tf!("备份：{backups} 份，{bytes}", "{copies}, {bytes}"));
    } else if info.path.is_some() && info.database_bytes > 0 {
        // A history with no copy cannot be put back from one: said, so a disk too full
        // or a history too big for copies is not found out only when one is needed.
        ui.label(
            RichText::new(t!(
                "还没有每日副本。副本在每天第一次启动时制作；数据文件超过 1 GiB 或磁盘空间不足时会跳过。",
                "No daily copy yet. One is made on the first start each day, but skipped while the data file is over 1 GiB or the disk is short of space."
            ))
            .weak(),
        );
    }
    if ui
        .add_enabled(
            info.path.is_some(),
            egui::Button::new(t!("打开数据目录", "Open data folder")),
        )
        .clicked()
    {
        action = Some(DataAction::OpenDirectory);
    }
    if info.kept_files {
        ui.add_space(8.);
        ui.label(
            egui::RichText::new(tf!(
                "工具删除或覆盖“撤销”无法恢复的文件（如图片、文档）之前，会先复制一份，保留 {} 天。",
                "Before tools delete or overwrite files that Undo can't restore, such as images and documents, a copy is saved and kept for {} days.",
                crate::workspace::tools::kept::KEPT_FOR.as_secs() / 86_400
            ))
            .weak(),
        );
        if ui
            .button(t!("打开已删除的文件", "Open deleted files"))
            .clicked()
        {
            action = Some(DataAction::OpenKept);
        }
    }
    ui.add_space(24.);
    usage(ui, &info.usage);
    ui.add_space(24.);
    controls::section(
        ui,
        t!("对话迁移", "Chat transfer"),
        t!(
            "导出包含对话、执行记录和计划，不导出模型服务配置。导入会新增对话，不覆盖现有记录；也可以导入 ChatGPT 或 Claude 导出的数据（.zip 文件或其中的 conversations.json）。",
            "Export includes chats, execution records and plans, but not model service settings. Import adds chats and does not overwrite existing ones; it also takes a ChatGPT or Claude data export (the .zip file or its conversations.json)."
        ),
    );
    ui.add_enabled_ui(!info.busy, |ui| {
        ui.horizontal(|ui| {
            if ui
                .button(t!("导出所有对话…", "Export all chats…"))
                .clicked()
            {
                action = Some(DataAction::Export);
            }
            if ui.button(t!("导入对话…", "Import chats…")).clicked() {
                action = Some(DataAction::Import);
            }
        });
    });
    if info.busy {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(RichText::new(t!("正在处理…", "Working…")).weak());
        });
    }
    ui.add_space(24.);
    controls::section(
        ui,
        t!("设置迁移", "Settings transfer"),
        t!(
            "导出模型服务（含 API 密钥和请求头）、MCP 服务器、快捷指令和其他设置，用来在另一台电脑上设置 Janus；文件请妥善保管。导入会替换当前的全部设置，不影响对话。",
            "Export model services (with their API keys and request headers), MCP servers, saved prompts and other settings, to set up Janus on another computer; keep the file safe. Import replaces all current settings and leaves chats alone."
        ),
    );
    ui.horizontal(|ui| {
        if ui.button(t!("导出设置…", "Export settings…")).clicked() {
            action = Some(DataAction::ExportSettings);
        }
        if ui.button(t!("导入设置…", "Import settings…")).clicked() {
            action = Some(DataAction::ImportSettings);
        }
    });
    ui.add_space(24.);
    controls::section(
        ui,
        t!("图片缓存", "Image cache"),
        t!(
            "缓存在内存中，清理后按需重新加载。",
            "Cached in memory. Images reload on demand after clearing."
        ),
    );
    ui.label(tf!(
        "当前占用 {}",
        "Using {}",
        size(info.image_bytes as u64)
    ));
    if ui.button(t!("清理图片缓存", "Clear image cache")).clicked() {
        action = Some(DataAction::ClearImages);
    }
    action
}

fn usage(ui: &mut egui::Ui, months: &[MonthSpend]) {
    controls::section(
        ui,
        t!("用量", "Usage"),
        t!(
            "所有对话的模型调用按月（UTC）统计。费用取服务商报告的数字，没有报告的按 models.dev 的价格估算，以服务商账单为准。",
            "Model calls in all chats, by month (UTC). Costs are what your provider reported, or else estimated from models.dev prices; its bill shows the actual charges."
        ),
    );
    if months.is_empty() {
        ui.label(RichText::new(t!("还没有用量记录。", "No usage recorded yet.")).weak());
        return;
    }
    for (index, spend) in months.iter().enumerate() {
        egui::CollapsingHeader::new(month_line(spend))
            .id_salt(("usage-month", spend.year, spend.month))
            .default_open(index == 0)
            .show(ui, |ui| {
                for model in &spend.models {
                    ui.add(egui::Label::new(model_line(model)).wrap());
                }
            });
    }
}

fn month_line(spend: &MonthSpend) -> String {
    let month = if crate::i18n::english() {
        const NAMES: [&str; 12] = [
            "January",
            "February",
            "March",
            "April",
            "May",
            "June",
            "July",
            "August",
            "September",
            "October",
            "November",
            "December",
        ];
        let name = NAMES[(spend.month.clamp(1, 12) - 1) as usize];
        format!("{name} {}", spend.year)
    } else {
        format!("{} 年 {} 月", spend.year, spend.month)
    };
    let (count, tokens) = (spend.calls, compact_tokens(spend.usage.total()));
    let calls = crate::i18n::count(count, "call", "calls");
    let mut line = tf!(
        "{month} · {count} 次调用 · {tokens} tokens",
        "{month} · {calls} · {tokens} tokens"
    );
    if spend.models.iter().any(|model| model.cost.is_some()) {
        line += &format!(" · {}", dollars(spend.cost));
        if spend.unpriced {
            line += t!(
                "（不含价格未知的模型）",
                " (excluding models with unknown prices)"
            );
        }
    }
    line
}

fn model_line(model: &ModelSpend) -> String {
    let name = if model.model.is_empty() {
        t!("未知模型", "Unknown model")
    } else {
        &model.model
    };
    let usage = &model.usage;
    let input = match usage.cached_percent() {
        Some(percent) => tf!(
            "输入 {}（缓存 {}，{percent}%）",
            "input {} ({} cached, {percent}%)",
            compact_tokens(usage.input),
            compact_tokens(usage.cached)
        ),
        None => tf!("输入 {}", "input {}", compact_tokens(usage.input)),
    };
    let cost = match model.cost {
        Some(cost) => dollars(cost),
        None => t!("价格未知", "price unknown").into(),
    };
    let (count, output) = (model.calls, compact_tokens(usage.output));
    let calls = crate::i18n::count(count, "call", "calls");
    tf!(
        "{name} · {count} 次 · {input} · 输出 {output} · {cost}",
        "{name} · {calls} · {input} · output {output} · {cost}"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_model_s_line_says_how_much_of_its_input_the_cache_held() {
        let usage = crate::domain::execution::Usage {
            input: 1_200_000,
            cached: 800_000,
            output: 35_000,
            ..Default::default()
        };
        let mut model = ModelSpend {
            model: "fixture".into(),
            calls: 2,
            usage,
            cost: Some(1.5),
        };
        assert_eq!(
            model_line(&model),
            "fixture · 2 次 · 输入 1.2M（缓存 800K，66%） · 输出 35K · $1.50"
        );
        model.usage.cached = 0;
        assert!(!model_line(&model).contains("缓存"));
    }
}
