use crate::domain::settings::{LocalServer, Provider};
use crate::ui::{
    atoms::{self, Chip, Icon},
    theme,
};
use eframe::egui::{self, Align, RichText};
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    /// Set up a model service, of this provider where one was picked.
    AddService(Option<Provider>),
    UseLocalServer(LocalServer),
    UseEnvironmentKey(Provider),
    /// Read settings exported from Janus on another computer.
    ImportSettings,
    ChooseFolder,
    OpenFolder(PathBuf),
    /// Put this into the message field, to be sent as it is or changed first.
    Ask(&'static str),
}

/// A model service found on this computer, which a first start offers to set up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Offer {
    /// A provider whose API key this environment variable holds.
    Environment(Provider, &'static str),
    /// A model server running here, with this many models.
    Local(LocalServer, usize),
}

/// What an empty chat still lacks, and so what stands below its message field.
pub(crate) enum Start<'a> {
    /// A model service: ways to add one, or to use one found on this computer.
    Service(Option<Offer>),
    /// A folder to work in: what one adds, and those that other chats worked in.
    Folder(&'a [PathBuf]),
    /// Nothing: things to ask for, in a folder of source code or of other files.
    Task { code: bool },
    /// The user has begun to write.
    Nothing,
}

/// The empty chat: a greeting above the composer, and what to do first below it.
pub(crate) fn show(
    ui: &mut egui::Ui,
    start: Start<'_>,
    composer: impl FnOnce(&mut egui::Ui),
) -> Option<Action> {
    let font_size = theme::font_size(ui.ctx()) + 9.;
    let heading_height = font_size * 1.5;
    let gap = 24.;
    // The message field stands a little below the middle, higher where what follows it
    // needs the room: as much as it took when it was last drawn, or about what it takes.
    let taken = egui::Id::new(("welcome-height", std::mem::discriminant(&start)));
    let below: f32 = ui.data(|data| data.get_temp(taken)).unwrap_or(match start {
        Start::Service(_) => 340.,
        Start::Folder(_) => 220.,
        Start::Task { .. } | Start::Nothing => 180.,
    });
    let available = ui.available_height();
    let composer_offset = (available / 2. + 40.).min(available - below - 12.);
    ui.add_space((composer_offset - heading_height - gap - ui.spacing().item_spacing.y).max(20.));
    ui.add_sized(
        [ui.available_width(), heading_height],
        egui::Label::new(
            RichText::new(match start {
                Start::Service(_) => t!("欢迎使用 Janus", "Welcome to Janus"),
                _ => t!(
                    "你好，今天想做些什么？",
                    "Hello, what would you like to do today?"
                ),
            })
            .size(font_size)
            .color(theme::palette(ui.ctx()).neutral(45)),
        )
        .wrap()
        .halign(Align::Center),
    );
    ui.add_space(gap);
    let top = ui.cursor().top();
    composer(ui);
    let action = match start {
        Start::Service(offer) => service(ui, offer),
        Start::Folder(recent) => folder(ui, recent),
        Start::Task { code } => task(ui, code),
        Start::Nothing => None,
    };
    let height = (ui.cursor().top() - top).max(0.);
    if (height - below).abs() > 0.5 {
        ui.data_mut(|data| data.insert_temp(taken, height));
        ui.ctx().request_repaint();
    }
    action
}

/// The providers most people come with, by the language they read; the rest are in the
/// settings.
fn usual_providers() -> &'static [Provider] {
    if crate::i18n::english() {
        &[
            Provider::OpenAi,
            Provider::Anthropic,
            Provider::Gemini,
            Provider::DeepSeek,
            Provider::OpenRouter,
            Provider::Ollama,
        ]
    } else {
        &[
            Provider::DeepSeek,
            Provider::Qwen,
            Provider::Moonshot,
            Provider::Zhipu,
            Provider::Doubao,
            Provider::OpenAi,
            Provider::Anthropic,
            Provider::Gemini,
        ]
    }
}

fn service(ui: &mut egui::Ui, offer: Option<Offer>) -> Option<Action> {
    let mut action = None;
    ui.add_space(16.);
    ui.vertical_centered(|ui| {
        if let Some(offer) = offer {
            let (line, local, chosen) = match offer {
                Offer::Local(server, models) => {
                    let name = server.label();
                    let count = crate::i18n::count(models, "model", "models");
                    (
                        tf!(
                            "这台电脑上的 {name} 正在运行，有 {models} 个模型可用。",
                            "{name} is running on this computer with {count}."
                        ),
                        tf!("使用本机 {name}", "Use local {name}"),
                        Action::UseLocalServer(server),
                    )
                }
                Offer::Environment(provider, variable) => {
                    let name = provider.label();
                    (
                        tf!(
                            "环境变量 {variable} 里有 {name} 的 API Key。",
                            "Found an API key for {name} in the {variable} environment variable."
                        ),
                        tf!("使用 {name}", "Use {name}"),
                        Action::UseEnvironmentKey(provider),
                    )
                }
            };
            ui.label(RichText::new(line).weak());
            ui.add_space(6.);
            if ui.button(&local).clicked() {
                action = Some(chosen);
            }
            ui.add_space(14.);
            ui.label(RichText::new(t!("或者添加其他服务：", "Or add another service:")).weak());
        } else {
            ui.label(
                RichText::new(t!(
                    "先选择一个模型服务并填入它的 API Key；用本机的 Ollama 则不需要 Key。Key 只保存在这台电脑上。",
                    "Start with a model service: pick one and paste its API key, or use Ollama on this computer without one. Keys stay on this computer."
                ))
                .weak(),
            );
        }
        ui.add_space(10.);
        let providers = usual_providers();
        let mut choices: Vec<Chip<'_>> = providers
            .iter()
            .map(|provider| Chip::new(provider.label()).provider(*provider))
            .collect();
        choices.push(Chip::new(t!("全部服务…", "All services…")));
        if let Some(at) = atoms::chips(ui, &choices) {
            action = Some(Action::AddService(providers.get(at).copied()));
        }
        ui.add_space(10.);
        if ui
            .link(t!(
                "从另一台电脑导入设置…",
                "Import settings from another computer…"
            ))
            .clicked()
        {
            action = Some(Action::ImportSettings);
        }
    });
    action
}

fn folder(ui: &mut egui::Ui, recent: &[PathBuf]) -> Option<Action> {
    let mut action = None;
    ui.add_space(16.);
    ui.vertical_centered(|ui| {
        ui.label(
            RichText::new(t!(
                "选择一个工作区（或把文件夹拖进窗口）后，Janus 可以读写其中的文件、运行命令，并使用 MCP 工具。",
                "Choose a workspace, or drop a folder on the window, and Janus can read and change its files, run commands and use MCP tools."
            ))
            .weak(),
        );
        ui.add_space(10.);
        let recent = &recent[..recent.len().min(3)];
        let names: Vec<String> = recent
            .iter()
            .map(|path| match path.file_name() {
                Some(name) => name.to_string_lossy().into_owned(),
                None => path.display().to_string(),
            })
            .collect();
        let places: Vec<String> = recent.iter().map(|path| path.display().to_string()).collect();
        let mut choices: Vec<Chip<'_>> = names
            .iter()
            .zip(&places)
            .map(|(name, place)| Chip::new(name).hint(place).icon(Icon::Folder))
            .collect();
        choices.push(Chip::new(t!("选择文件夹…", "Choose a folder…")).icon(Icon::Folder));
        action = atoms::chips(ui, &choices).map(|at| match recent.get(at) {
            Some(path) => Action::OpenFolder(path.clone()),
            None => Action::ChooseFolder,
        });
    });
    action
}

/// Things to ask for: what the button says, and what it writes into the message field.
fn tasks(code: bool) -> [(&'static str, &'static str); 4] {
    if code {
        [
            (
                t!("了解这个项目", "Explain this project"),
                t!(
                    "介绍一下这个项目：它做什么，代码怎么组织，怎么构建和测试。",
                    "Explain this project: what it does, how the code is organized, and how to build and test it."
                ),
            ),
            (
                t!("找一个缺陷并修好", "Find a bug and fix it"),
                t!(
                    "在这个项目里找一个真实的缺陷，修好它，并用测试证明已经修好。",
                    "Find a real bug in this project, fix it, and show with a test that it is fixed."
                ),
            ),
            (
                t!("补上缺少的测试", "Add missing tests"),
                t!(
                    "找出这个项目里最重要却没有测试的代码，为它写测试并运行。",
                    "Find the most important code here that has no tests, write tests for it and run them."
                ),
            ),
            (
                t!("检查我的改动", "Review my changes"),
                t!(
                    "检查我还没提交的改动：指出缺陷、遗漏，以及不容易看懂的地方。",
                    "Review my uncommitted changes: point out bugs, gaps, and anything that is hard to follow."
                ),
            ),
        ]
    } else {
        [
            (
                t!("概括这些文件", "Summarize these files"),
                t!(
                    "看一下这个文件夹里的文档，每份用几句话概括内容。",
                    "Read the documents in this folder and summarize each in a few sentences."
                ),
            ),
            (
                t!("把数据整理成表", "Collect the figures"),
                t!(
                    "把这里的文档里最重要的数据整理成一张表，并注明每个数据来自哪个文件。",
                    "Collect the most important figures from the documents here in one table, with the file each comes from."
                ),
            ),
            (
                t!("整理文件夹", "Tidy this folder"),
                t!(
                    "为这里的文件设计一个清楚的文件夹结构，先告诉我你打算怎么移动，等我同意再动手。",
                    "Suggest a clear folder structure for the files here. Tell me what you would move, and wait for my go-ahead."
                ),
            ),
            (
                t!("写一份报告", "Write a report"),
                t!(
                    "根据这个文件夹里的材料写一份一页的报告，保存为 Markdown 文件。",
                    "Write a one-page report from the material in this folder and save it as a Markdown file."
                ),
            ),
        ]
    }
}

fn task(ui: &mut egui::Ui, code: bool) -> Option<Action> {
    let tasks = tasks(code);
    ui.add_space(20.);
    let choices = tasks.map(|(label, text)| Chip::new(label).hint(text));
    atoms::chips(ui, &choices).map(|at| Action::Ask(tasks[at].1))
}
