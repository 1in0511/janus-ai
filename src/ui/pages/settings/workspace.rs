use super::{Knowledge, WorkspaceInstructions, controls};
use crate::domain::{
    Settings,
    settings::{Approval, Expansion},
};
use crate::ui::theme;
use eframe::egui::{self, RichText};

pub(super) fn show(
    ui: &mut egui::Ui,
    draft: &mut Settings,
    workspace: Option<&mut WorkspaceInstructions>,
    knowledge: Option<&Knowledge>,
) -> bool {
    let mut changed = false;
    controls::section(
        ui,
        t!("默认指令", "Default instructions"),
        t!(
            "说明回复语言、回答风格和代码偏好，将用于后续请求。",
            "Describe your preferred reply language, style and coding habits. Used in later requests."
        ),
    );
    changed |= controls::multiline(
        ui,
        &mut draft.instructions,
        t!(
            "例如：用中文回答，保持简洁。",
            "E.g. Answer in English and keep it brief."
        ),
    );
    ui.add_space(24.);
    controls::section(
        ui,
        t!("工作区指令", "Workspace instructions"),
        t!(
            "保存到项目的 .janus/instructions.md，仅在该工作区生效。",
            "Saved to .janus/instructions.md in the project. Applies to this workspace only."
        ),
    );
    if let Some(workspace) = workspace {
        let folder = janus::paths::plain(&workspace.workspace.root);
        ui.add(egui::Label::new(RichText::new(folder.display().to_string()).weak()).wrap());
        changed |= controls::multiline(
            ui,
            &mut workspace.text,
            t!(
                "项目约定、运行方式、代码风格…",
                "Project conventions, how to run it, code style…"
            ),
        );
        if let Some(error) = &workspace.error {
            ui.colored_label(theme::palette(ui.ctx()).error_text(), error);
        }
    } else {
        ui.label(
            RichText::new(t!(
                "在对话中选择工作区后，可在这里编辑工作区指令。",
                "Choose a workspace in a chat to edit its workspace instructions here."
            ))
            .weak(),
        );
    }
    ui.add_space(24.);
    skills(ui, knowledge);
    ui.add_space(24.);
    controls::section(ui, t!("执行过程", "Activity display"), "");
    changed |= controls::choice(
        ui,
        t!("思考过程", "Thinking"),
        &mut draft.preferences.thinking,
        &[
            (
                Expansion::Auto,
                t!(
                    "思考时展开，完成即折叠",
                    "Expand while thinking, collapse when done"
                ),
            ),
            (Expansion::Expanded, t!("默认展开", "Expanded by default")),
            (Expansion::Collapsed, t!("默认折叠", "Collapsed by default")),
        ],
    );
    changed |= ui
        .checkbox(
            &mut draft.preferences.tool_details_expanded,
            t!("默认展开工具详情", "Expand tool details by default"),
        )
        .changed();
    changed |= ui
        .checkbox(
            &mut draft.preferences.follow_output,
            t!("自动跟随最新输出", "Follow the latest output"),
        )
        .changed();
    changed |= ui
        .checkbox(
            &mut draft.preferences.attention,
            t!(
                "Janus 在后台时，回复完成或需要我确认就提醒我",
                "Notify me when a reply finishes or needs my input while Janus is in the background"
            ),
        )
        .changed();
    changed |= ui
        .checkbox(
            &mut draft.preferences.read_links,
            t!(
                "发送带链接的消息时读取网页（无工作区的对话）",
                "Read linked web pages when sending (chats without a workspace)"
            ),
        )
        .changed();
    changed |= controls::choice(
        ui,
        t!("执行前确认", "Ask before running"),
        &mut draft.approval,
        &[
            (Approval::Never, Approval::Never.label()),
            (Approval::Commands, Approval::Commands.label()),
            (Approval::Changes, Approval::Changes.label()),
        ],
    );
    if draft.network.native_commands() {
        ui.label(
            egui::RichText::new(t!(
                "命令在 PowerShell 中运行，没有沙箱，所以每条命令都会先询问。",
                "Commands run in PowerShell without a sandbox, so each one asks first."
            ))
            .weak(),
        );
    }
    #[cfg(windows)]
    if ui
        .checkbox(
            &mut draft.network.commands_without_wsl,
            t!(
                "不使用 WSL，直接在 PowerShell 中运行命令",
                "Run commands in PowerShell, without WSL"
            ),
        )
        .on_hover_text(t!(
            "命令直接在这台电脑上运行，没有沙箱：它们能读写你能访问的所有文件，也总能联网。开启后，每条命令运行前都会请你确认。",
            "Commands run directly on this computer, without a sandbox: they can read and change every file you can, and always reach the network. While this is on, each command asks you first."
        ))
        .changed()
    {
        changed = true;
    }
    // Commands in PowerShell always reach the network; the choice is kept for WSL.
    let native = draft.network.native_commands();
    let mut online = !draft.network.offline_commands || native;
    if ui
        .add_enabled(
            !native,
            egui::Checkbox::new(&mut online, t!("命令可以联网", "Commands can use the network")),
        )
        .on_hover_text(t!(
            "关闭后，模型运行的命令只能访问本机（localhost），不能直接下载或安装依赖。在 macOS 上，本机运行的代理也在 localhost，命令经它仍能联网。读取网页工具和 MCP 服务器不受影响。",
            "When off, commands the model runs reach only this computer (localhost) and cannot download or install anything directly. On macOS a proxy running on this computer is on localhost too, and a command can reach the network through it. The web page tool and MCP servers are not affected."
        ))
        .on_disabled_hover_text(t!(
            "不使用 WSL 时，命令总能联网。",
            "Without WSL, commands always reach the network."
        ))
        .changed()
    {
        draft.network.offline_commands = !online;
        changed = true;
    }
    ui.collapsing(t!("工作区工具", "Workspace tools"), |ui| {
        for (group, label) in crate::agent::tools::catalog::groups() {
            let mut enabled = !draft.disabled_tool_groups.contains(group);
            if ui.checkbox(&mut enabled, label).changed() {
                let disabled = &mut draft.disabled_tool_groups;
                if enabled {
                    disabled.remove(group);
                } else {
                    disabled.insert(group.into());
                }
                changed = true;
            }
        }
    });
    ui.add_space(24.);
    changed |= mcp_servers(ui, draft);
    changed
}

/// The skills that chats in the workspace can use, and what keeps skills and rules from
/// being used as they are; none while they are being read.
fn skills(ui: &mut egui::Ui, knowledge: Option<&Knowledge>) {
    controls::section(
        ui,
        t!("技能", "Skills"),
        t!(
            "来自 ~/.janus/skills 和工作区的 .janus/skills，以及 .agents、.claude、.codex 中的 skills 文件夹；模型在合适的时候使用。",
            "From ~/.janus/skills and the workspace's .janus/skills, and the skills folders of .agents, .claude and .codex. The model uses them when they fit."
        ),
    );
    let Some(knowledge) = knowledge else {
        ui.weak(t!("正在读取…", "Reading…"));
        return;
    };
    for warning in &knowledge.warnings {
        let warning = RichText::new(warning).color(theme::palette(ui.ctx()).error_text());
        ui.add(egui::Label::new(warning).wrap());
    }
    let skills = knowledge.skills();
    if skills.is_empty() {
        ui.weak(t!("还没有技能", "No skills yet"));
        return;
    }
    let count = skills.len();
    let installed = crate::i18n::count(count, "skill", "skills");
    egui::CollapsingHeader::new(tf!("可用 {count} 个", "{installed} available"))
        .id_salt("settings-skills")
        .default_open(count <= 8)
        .show(ui, |ui| {
            for skill in skills {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(&skill.id).strong())
                        .on_hover_text(janus::paths::plain(&skill.root).display().to_string());
                    ui.add(egui::Label::new(RichText::new(&skill.description).weak()).wrap());
                });
            }
        });
}

/// MCP servers, edited as the JSON other clients document and applied once it reads.
fn mcp_servers(ui: &mut egui::Ui, draft: &mut Settings) -> bool {
    use crate::{agent::mcp::State, domain::settings::mcp};
    controls::section(
        ui,
        t!("MCP 服务器", "MCP servers"),
        t!(
            "对话可以使用这些服务器提供的工具（没有工作区的对话也可以）；粘贴其他客户端文档里的 mcpServers 配置即可：本地程序填 command，远程服务器填 url 和 headers；需要登录的远程服务器会出现“登录”按钮。本地服务器以你的身份在沙箱外运行，只添加你信任的服务器。",
            "Chats can use the tools these servers offer, with or without a workspace; paste an mcpServers configuration from any client's documentation: a command for a local program, or a url and headers for a remote server; a remote server that asks for a sign-in gets a Sign in button. Local servers run as you, outside the sandbox: add only servers you trust."
        ),
    );
    let id = egui::Id::new("settings-mcp-servers");
    let (mut text, base) = ui
        .data(|data| data.get_temp::<(String, Vec<mcp::McpServer>)>(id))
        .filter(|(_, base)| base == &draft.mcp_servers)
        .unwrap_or_else(|| {
            let text = if draft.mcp_servers.is_empty() {
                String::new()
            } else {
                mcp::render(&draft.mcp_servers)
            };
            (text, draft.mcp_servers.clone())
        });
    controls::code(
        ui,
        &mut text,
        r#"{"mcpServers": {"filesystem": {"command": "npx", "args": ["-y", "@modelcontextprotocol/server-filesystem", "${workspaceFolder}"]}}}"#,
    );
    let mut changed = false;
    let mut base = base;
    match mcp::parse(&text) {
        Err(error) => {
            ui.colored_label(theme::palette(ui.ctx()).error_text(), error);
        }
        Ok(servers) if !mcp::same(&servers, &draft.mcp_servers) => {
            if ui.button(t!("应用", "Apply")).clicked() {
                draft.mcp_servers = servers;
                base = draft.mcp_servers.clone();
                changed = true;
            }
        }
        Ok(_) => {}
    }
    // Added to what is applied; edits not applied yet come first.
    let pending =
        !matches!(mcp::parse(&text), Ok(servers) if mcp::same(&servers, &draft.mcp_servers));
    ui.add_enabled_ui(!pending, |ui| {
        egui::CollapsingHeader::new(t!("添加常用服务器", "Add a common server"))
            .id_salt("settings-mcp-presets")
            .show(ui, |ui| {
                for (json, about) in presets() {
                    let Ok(mut parsed) = mcp::parse(json) else {
                        continue;
                    };
                    let server = parsed.remove(0);
                    let added = draft.mcp_servers.iter().any(|s| s.name == server.name);
                    ui.horizontal_wrapped(|ui| {
                        let label = if added {
                            t!("已添加", "Added")
                        } else {
                            t!("添加", "Add")
                        };
                        if ui
                            .add_enabled(!added, egui::Button::new(label).small())
                            .clicked()
                        {
                            draft.mcp_servers.push(server.clone());
                            // In the order the configuration text lists them, by name.
                            draft.mcp_servers.sort_by(|a, b| a.name.cmp(&b.name));
                            changed = true;
                        }
                        ui.label(RichText::new(&server.name).strong());
                        ui.add(egui::Label::new(RichText::new(about).weak()).wrap());
                    });
                }
            });
    })
    .response
    .on_disabled_hover_text(t!(
        "请先应用或撤销上面的修改",
        "Apply or undo the edits above first"
    ));
    ui.data_mut(|data| data.insert_temp(id, (text, base)));
    let states = crate::agent::mcp::states();
    let mut starting = false;
    for index in 0..draft.mcp_servers.len() {
        let server = &draft.mcp_servers[index];
        let listed = match states.get(&server.name) {
            Some(State::Ready { .. }) if !server.disabled => crate::agent::mcp::tools(&server.name),
            _ => Vec::new(),
        };
        let (status, failed) = if server.disabled {
            (t!("已停用", "Disabled").to_owned(), false)
        } else {
            match states.get(&server.name) {
                None => (
                    t!(
                        "未启动：对话发送请求时启动",
                        "Not started: starts when a chat sends a request"
                    )
                    .to_owned(),
                    false,
                ),
                Some(State::Starting) => {
                    starting = true;
                    (t!("正在启动…", "Starting…").to_owned(), false)
                }
                Some(State::Ready { tools }) => {
                    let off = listed
                        .iter()
                        .filter(|(name, _)| server.disabled_tools.contains(name))
                        .count();
                    let count = crate::i18n::count(*tools, "tool", "tools");
                    let status = if off == 0 {
                        tf!("已连接 · {tools} 个工具", "Connected · {count}")
                    } else {
                        let on = tools.saturating_sub(off);
                        tf!(
                            "已连接 · 使用 {on}/{tools} 个工具",
                            "Connected · using {on} of {count}"
                        )
                    };
                    (status, false)
                }
                Some(State::Failed(error)) => (
                    tf!(
                        "不可用：{}",
                        "Unavailable: {}",
                        error.chars().take(400).collect::<String>()
                    ),
                    true,
                ),
            }
        };
        ui.add_space(6.);
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(&server.name).strong());
            let status = if failed {
                RichText::new(status).color(theme::palette(ui.ctx()).error_text())
            } else {
                RichText::new(status).weak()
            };
            ui.add(egui::Label::new(status).wrap());
        });
        if !server.disabled && !server.url.is_empty() {
            starting |= sign_in(ui, server, &draft.network);
        }
        if !listed.is_empty() {
            // Switches change what is applied; edits not applied yet come first.
            let server = &mut draft.mcp_servers[index];
            changed |= ui
                .add_enabled_ui(!pending, |ui| tool_switches(ui, server, &listed))
                .inner;
        }
    }
    if starting {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(500));
    }
    changed
}

/// Servers many people use, as `mcpServers` JSON, with what each does and needs.
pub(super) fn presets() -> [(&'static str, &'static str); 7] {
    [
        (
            r#"{"playwright":{"command":"npx","args":["-y","@playwright/mcp@latest"]}}"#,
            t!(
                "操作浏览器：打开网页、点击、填表、截图（需要 Node.js）",
                "Drives a browser: opens pages, clicks, fills in forms, takes screenshots (needs Node.js)"
            ),
        ),
        (
            r#"{"context7":{"url":"https://mcp.context7.com/mcp"}}"#,
            t!(
                "查阅常用库和框架的最新文档",
                "Looks up current documentation for common libraries and frameworks"
            ),
        ),
        (
            r#"{"memory":{"command":"npx","args":["-y","@modelcontextprotocol/server-memory"]}}"#,
            t!(
                "在对话之间记住人和事（需要 Node.js）",
                "Remembers people and facts from one chat to the next (needs Node.js)"
            ),
        ),
        (
            r#"{"github":{"url":"https://api.githubcopilot.com/mcp/","headers":{"Authorization":"Bearer <your GitHub token>"},"disabled":true}}"#,
            t!(
                "仓库、issue 和 PR：在上面的配置里填入 GitHub 令牌并删除 \"disabled\" 后应用",
                "Repositories, issues and pull requests: put a GitHub token in the configuration above, remove \"disabled\" and apply"
            ),
        ),
        (
            r#"{"notion":{"url":"https://mcp.notion.com/mcp"}}"#,
            t!(
                "Notion 页面和数据库（需要登录）",
                "Notion pages and databases (sign-in needed)"
            ),
        ),
        (
            r#"{"linear":{"url":"https://mcp.linear.app/mcp"}}"#,
            t!(
                "Linear 的 issue 和项目（需要登录）",
                "Linear issues and projects (sign-in needed)"
            ),
        ),
        (
            r#"{"sentry":{"url":"https://mcp.sentry.dev/mcp"}}"#,
            t!(
                "Sentry 的错误和性能问题（需要登录）",
                "Sentry errors and performance issues (sign-in needed)"
            ),
        ),
    ]
}

/// Which of a connected server's tools the model is offered; each one it is offered takes
/// room in every request. Whether any was switched.
fn tool_switches(
    ui: &mut egui::Ui,
    server: &mut crate::domain::settings::mcp::McpServer,
    listed: &[(String, String)],
) -> bool {
    let mut changed = false;
    egui::CollapsingHeader::new(tf!("工具（{}）", "Tools ({})", listed.len()))
        .id_salt(("settings-mcp-tools", &server.name))
        .show(ui, |ui| {
            // A server with many tools gets a filter; the buttons act on what it shows.
            let filter_id = egui::Id::new(("settings-mcp-tools-filter", &server.name));
            let mut filter = ui
                .data(|data| data.get_temp::<String>(filter_id))
                .unwrap_or_default();
            if listed.len() > FILTERED_FROM {
                ui.add(
                    egui::TextEdit::singleline(&mut filter)
                        .hint_text(t!("筛选工具", "Filter tools"))
                        .desired_width(240.),
                );
                ui.data_mut(|data| data.insert_temp(filter_id, filter.clone()));
            }
            let shown = matching(listed, &filter);
            ui.horizontal(|ui| {
                let (on, off) = if filter.trim().is_empty() {
                    (
                        t!("全部开启", "Turn all on"),
                        t!("全部关闭", "Turn all off"),
                    )
                } else {
                    (
                        t!("开启这些", "Turn these on"),
                        t!("关闭这些", "Turn these off"),
                    )
                };
                if ui.small_button(on).clicked() {
                    for (name, _) in &shown {
                        changed |= server.disabled_tools.remove(name);
                    }
                }
                if ui.small_button(off).clicked() {
                    for (name, _) in &shown {
                        changed |= server.disabled_tools.insert(name.clone());
                    }
                }
            });
            egui::ScrollArea::vertical()
                .id_salt(("settings-mcp-tools-list", &server.name))
                .max_height(260.)
                .show(ui, |ui| {
                    for (name, description) in shown {
                        let mut on = !server.disabled_tools.contains(name);
                        let mut response = ui.checkbox(&mut on, name);
                        if !description.is_empty() {
                            response = response.on_hover_text(description);
                        }
                        if response.changed() {
                            changed = true;
                            if on {
                                server.disabled_tools.remove(name);
                            } else {
                                server.disabled_tools.insert(name.clone());
                            }
                        }
                    }
                });
        });
    changed
}

/// Servers with more tools than this get a filter above their list.
const FILTERED_FROM: usize = 10;

/// The tools whose name or description holds `filter`, ignoring case; all for none.
pub(super) fn matching<'a>(
    listed: &'a [(String, String)],
    filter: &str,
) -> Vec<&'a (String, String)> {
    let needle = filter.trim().to_lowercase();
    listed
        .iter()
        .filter(|(name, description)| {
            needle.is_empty()
                || name.to_lowercase().contains(&needle)
                || description.to_lowercase().contains(&needle)
        })
        .collect()
}

/// Signing in to a remote server that asks for it, and out again; whether it is under way.
fn sign_in(
    ui: &mut egui::Ui,
    server: &crate::domain::settings::mcp::McpServer,
    network: &crate::domain::settings::NetworkSettings,
) -> bool {
    use crate::agent::mcp::oauth::{self, SignIn};
    if server
        .headers
        .keys()
        .any(|key| key.eq_ignore_ascii_case("authorization"))
    {
        return false;
    }
    // Sign-ins are kept under the address the server was reached at, `${VAR}` filled in.
    let url = &crate::agent::mcp::address(server);
    if let Some(page) = oauth::take_page(url) {
        ui.ctx().open_url(egui::OpenUrl::new_tab(page));
    }
    let progress = oauth::progress(url);
    let mut under_way = false;
    ui.horizontal_wrapped(|ui| match progress {
        Some(SignIn::Preparing | SignIn::Open(_)) => {
            under_way = true;
            ui.spinner();
            ui.weak(t!("正在准备登录…", "Getting ready to sign in…"));
        }
        Some(SignIn::Waiting(page)) => {
            under_way = true;
            ui.spinner();
            ui.weak(t!(
                "请在浏览器中完成登录",
                "Finish signing in with your browser"
            ));
            ui.hyperlink_to(t!("重新打开登录页", "Open the page again"), page);
        }
        failed => {
            if let Some(SignIn::Failed(error)) = &failed {
                ui.colored_label(theme::palette(ui.ctx()).error_text(), error);
            }
            let signed_in = oauth::saved(url).is_some();
            if oauth::asks_sign_in(url) || failed.is_some() {
                if ui.button(t!("登录", "Sign in")).clicked() {
                    oauth::start(url.clone(), network.clone());
                }
            } else if signed_in {
                ui.weak(t!("已登录", "Signed in"));
            }
            if signed_in
                && ui.small_button(t!("退出登录", "Sign out")).clicked()
                && let Err(error) = oauth::sign_out(url)
            {
                ui.colored_label(theme::palette(ui.ctx()).error_text(), error);
            }
        }
    });
    under_way
}
