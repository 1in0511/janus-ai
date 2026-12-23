use super::*;

#[test]
fn numeric_controls_are_vertically_aligned_with_their_labels_at_each_font_size() {
    for font_size in [12., 15., 22.] {
        let context = egui::Context::default();
        theme::apply(&context);
        #[cfg(target_os = "macos")]
        crate::platform::macos::apply_system_fonts(&context).unwrap();
        theme::apply_preferences(
            &context,
            crate::domain::settings::Preferences {
                font_size,
                ..Default::default()
            },
        );
        let output = context.run(egui::RawInput::default(), |context| {
            egui::CentralPanel::default().show(context, |ui| {
                controls::seconds(ui, "建立连接超时", &mut 15, 1..=120);
                crate::ui::atoms::slider(ui, "全局字号", &mut 15., 12. ..=22., 1.);
            });
        });
        let center = |label: &str| {
            output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) if text.galley.job.text == label => {
                        Some(text.pos.y + text.galley.size().y / 2.)
                    }
                    _ => None,
                })
                .unwrap()
        };
        for (label, value) in [("建立连接超时", "15 秒"), ("全局字号", "15")] {
            assert!(
                (center(label) - center(value)).abs() <= 0.5,
                "font {font_size}: {label}={}, value={}",
                center(label),
                center(value)
            );
        }
    }
}

#[test]
fn dropdown_text_is_vertically_aligned_with_its_label_at_each_font_size() {
    for font_size in [12., 15., 22.] {
        let context = egui::Context::default();
        theme::apply(&context);
        theme::apply_preferences(
            &context,
            crate::domain::settings::Preferences {
                font_size,
                ..Default::default()
            },
        );
        let output = context.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(660., 608.),
                )),
                ..Default::default()
            },
            |context| {
                egui::CentralPanel::default().show(context, |ui| {
                    controls::choice(
                        ui,
                        "Send shortcut",
                        &mut 0,
                        &[(0, "Enter"), (1, "Command + Enter")],
                    );
                });
            },
        );
        let center = |label: &str| {
            output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) if text.galley.job.text == label => {
                        Some(text.pos.y + text.galley.size().y / 2.)
                    }
                    _ => None,
                })
                .unwrap()
        };
        assert!(
            (center("Send shortcut") - center("Enter")).abs() <= 0.5,
            "font {font_size}: label={}, dropdown={}",
            center("Send shortcut"),
            center("Enter")
        );
    }
}

#[test]
fn all_settings_groups_fit_the_content_width_and_keep_data_actions_separate_from_edits() {
    let context = egui::Context::default();
    theme::apply(&context);
    egui_extras::install_image_loaders(&context);
    #[cfg(target_os = "macos")]
    crate::platform::macos::apply_system_fonts(&context).unwrap();
    let mut draft = Settings::default();
    let info = DataInfo {
        path: None,
        database_bytes: 0,
        backups: 3,
        backup_bytes: 3 * 1_048_576,
        image_bytes: 0,
        conversations: 2,
        busy: false,
        kept_files: false,
        usage: vec![crate::domain::execution::MonthSpend {
            year: 2026,
            month: 12,
            calls: 3,
            usage: crate::domain::execution::Usage {
                input: 1_200_000,
                cached: 800_000,
                output: 35_000,
                ..Default::default()
            },
            cost: 1.5,
            unpriced: true,
            models: vec![
                crate::domain::execution::ModelSpend {
                    model: "a-model-with-a-rather-long-name-from-some-provider/v2".into(),
                    calls: 2,
                    usage: crate::domain::execution::Usage {
                        input: 1_200_000,
                        cached: 800_000,
                        output: 35_000,
                        ..Default::default()
                    },
                    cost: Some(1.5),
                },
                crate::domain::execution::ModelSpend {
                    model: String::new(),
                    calls: 1,
                    usage: Default::default(),
                    cost: None,
                },
            ],
        }],
    };
    for (tab, label) in [
        (Tab::Services, "API 根地址"),
        (Tab::General, "阅读"),
        (Tab::Workspace, "默认指令"),
        (Tab::Data, "备份：3 份，3.0 MiB"),
        (Tab::About, "快捷键"),
    ] {
        context.data_mut(|data| data.insert_temp(egui::Id::new("settings-tab"), tab));
        for _ in 0..2 {
            let mut action = Action::default();
            let output = context.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(660., 608.),
                    )),
                    ..Default::default()
                },
                |context| {
                    action = show(
                        context,
                        &mut draft,
                        &ConnectionStatus::Idle,
                        None,
                        None,
                        &info,
                        &UpdateStatus::Idle,
                    );
                },
            );
            assert!(
                !action.edited && !action.test_connection && action.data.is_none(),
                "tab {} edited={}, test={}",
                tab as u8,
                action.edited,
                action.test_connection
            );
            assert!(output.shapes.iter().any(|shape| matches!(&shape.shape,egui::Shape::Text(text) if text.galley.job.text==label)));
            for shape in &output.shapes {
                if let egui::Shape::Text(text) = &shape.shape {
                    let rect = egui::Rect::from_min_size(text.pos, text.galley.size());
                    assert!(
                        rect.right() <= 660.5,
                        "overflow: {:?} {rect:?}",
                        text.galley.job.text
                    );
                }
            }
        }
    }
}

#[test]
fn a_history_with_no_daily_copy_says_so() {
    let context = egui::Context::default();
    theme::apply(&context);
    let mut draft = Settings::default();
    context.data_mut(|data| data.insert_temp(egui::Id::new("settings-tab"), Tab::Data));
    let mut drawn = |backups: usize| {
        let info = DataInfo {
            path: Some(std::env::temp_dir().join("state.sqlite3")),
            database_bytes: 4096,
            backups,
            backup_bytes: 4096 * backups as u64,
            image_bytes: 0,
            conversations: 1,
            busy: false,
            kept_files: false,
            usage: Vec::new(),
        };
        let output = context.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(660., 900.),
                )),
                ..Default::default()
            },
            |context| {
                show(
                    context,
                    &mut draft,
                    &ConnectionStatus::Idle,
                    None,
                    None,
                    &info,
                    &UpdateStatus::Idle,
                );
            },
        );
        output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Text(text) => Some(text.galley.job.text.clone()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n")
    };
    assert!(drawn(0).contains("还没有每日副本"), "{}", drawn(0));
    let copied = drawn(2);
    assert!(
        !copied.contains("还没有每日副本") && copied.contains("备份：2 份"),
        "{copied}"
    );
}

#[test]
fn a_new_version_shows_what_its_release_says_is_new() {
    let context = egui::Context::default();
    theme::apply(&context);
    let mut draft = Settings::default();
    let info = DataInfo {
        path: None,
        database_bytes: 0,
        backups: 0,
        backup_bytes: 0,
        image_bytes: 0,
        conversations: 0,
        busy: false,
        kept_files: false,
        usage: Vec::new(),
    };
    context.data_mut(|data| data.insert_temp(egui::Id::new("settings-tab"), Tab::About));
    let mut drawn = |status: &UpdateStatus| {
        let mut texts = Vec::new();
        for _ in 0..2 {
            let output = context.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(660., 900.),
                    )),
                    ..Default::default()
                },
                |context| {
                    show(
                        context,
                        &mut draft,
                        &ConnectionStatus::Idle,
                        None,
                        None,
                        &info,
                        status,
                    );
                },
            );
            texts = output
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) => Some(text.galley.job.text.clone()),
                    _ => None,
                })
                .collect::<Vec<_>>();
        }
        texts.join("\n")
    };
    let shown = drawn(&UpdateStatus::Available {
        version: "99.0.0".into(),
        notes: "### Added\n\n- Pictures in replies load on a click".into(),
        download: None,
    });
    for expected in [
        "发现新版本 99.0.0",
        "更新内容",
        "Added",
        "Pictures in replies load on a click",
    ] {
        assert!(
            shown.contains(expected),
            "{expected:?} is not drawn:\n{shown}"
        );
    }
    // A release that says nothing gets no empty heading.
    let shown = drawn(&UpdateStatus::Available {
        version: "99.0.0".into(),
        notes: String::new(),
        download: None,
    });
    assert!(
        shown.contains("发现新版本 99.0.0") && !shown.contains("更新内容"),
        "{shown}"
    );
}

#[test]
fn mcp_servers_are_applied_from_pasted_json_and_bad_json_is_explained() {
    let context = egui::Context::default();
    theme::apply(&context);
    let mut draft = Settings::default();
    let mut time = 0.;
    let mut frame = |draft: &mut Settings, events: Vec<egui::Event>| {
        let mut changed = false;
        time += 1. / 60.;
        let output = context.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(700., 2400.),
                )),
                events,
                time: Some(time),
                ..Default::default()
            },
            |context| {
                egui::CentralPanel::default().show(context, |ui| {
                    changed = workspace::show(ui, draft, None, None);
                });
            },
        );
        (output, changed)
    };
    let find = |output: &egui::FullOutput, label: &str| {
        output.shapes.iter().find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.job.text.starts_with(label) => {
                Some(text.pos + egui::vec2(8., 4.))
            }
            _ => None,
        })
    };
    let click = |pos: egui::Pos2| {
        let press = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        vec![egui::Event::PointerMoved(pos), press(true), press(false)]
    };
    let (output, _) = frame(&mut draft, vec![]);
    let editor = find(&output, r#"{"mcpServers""#).expect("the editor shows an example");
    frame(&mut draft, click(editor));
    let (output, changed) = frame(
        &mut draft,
        vec![egui::Event::Text(
            r#"{"mcpServers":{"files":{"command":"npx","args":["-y","pkg"]}}"#.into(),
        )],
    );
    assert!(!changed && draft.mcp_servers.is_empty());
    assert!(
        find(&output, "JSON 无效").is_some(),
        "an unfinished object is explained"
    );
    frame(&mut draft, vec![egui::Event::Text("}".into())]);
    let (output, _) = frame(&mut draft, vec![]);
    let apply = find(&output, "应用").expect("a configuration that reads can be applied");
    let (_, changed) = frame(&mut draft, click(apply));
    assert!(changed);
    assert_eq!(draft.mcp_servers[0].name, "files");
    assert_eq!(draft.mcp_servers[0].args, ["-y", "pkg"]);
    let (output, _) = frame(&mut draft, vec![]);
    assert!(find(&output, "应用").is_none());
    assert!(find(&output, "未启动").is_some());
}

#[test]
fn the_api_key_page_is_linked_only_for_the_providers_own_address() {
    let context = egui::Context::default();
    theme::apply(&context);
    let info = DataInfo {
        path: None,
        database_bytes: 0,
        backups: 0,
        backup_bytes: 0,
        image_bytes: 0,
        conversations: 0,
        busy: false,
        kept_files: false,
        usage: Vec::new(),
    };
    let link = |draft: &mut Settings| {
        context.data_mut(|data| data.insert_temp(egui::Id::new("settings-tab"), Tab::Services));
        let output = context.run(egui::RawInput::default(), |context| {
            show(
                context,
                draft,
                &ConnectionStatus::Idle,
                None,
                None,
                &info,
                &UpdateStatus::Idle,
            );
        });
        output.shapes.iter().any(|shape| {
            matches!(&shape.shape, egui::Shape::Text(text) if text.galley.job.text == "获取 API Key")
        })
    };
    let mut draft = Settings::default();
    draft.connection.provider = crate::domain::settings::Provider::DeepSeek;
    draft.connection.base_url = "https://api.deepseek.com/v1/".into();
    assert!(link(&mut draft));
    draft.base_url = "https://gateway.example.com/v1".into();
    assert!(!link(&mut draft));
    draft.provider = crate::domain::settings::Provider::Ollama;
    draft.base_url.clear();
    assert!(!link(&mut draft));
}

#[test]
fn an_empty_key_field_says_which_environment_variable_supplies_the_key() {
    let context = egui::Context::default();
    theme::apply(&context);
    let info = DataInfo {
        path: None,
        database_bytes: 0,
        backups: 0,
        backup_bytes: 0,
        image_bytes: 0,
        conversations: 0,
        busy: false,
        kept_files: false,
        usage: Vec::new(),
    };
    let noted = |draft: &mut Settings| {
        context.data_mut(|data| data.insert_temp(egui::Id::new("settings-tab"), Tab::Services));
        let output = context.run(egui::RawInput::default(), |context| {
            show(
                context,
                draft,
                &ConnectionStatus::Idle,
                None,
                None,
                &info,
                &UpdateStatus::Idle,
            );
        });
        output.shapes.iter().any(|shape| {
            matches!(&shape.shape, egui::Shape::Text(text)
                if text.galley.job.text == "正在使用环境变量 ANTHROPIC_API_KEY 中的 Key。")
        })
    };
    let mut draft = Settings::default();
    draft.connection.provider = crate::domain::settings::Provider::Anthropic;
    draft.connection.base_url = crate::domain::settings::Provider::Anthropic
        .base_url()
        .into();
    assert!(!noted(&mut draft));
    crate::domain::settings::VARIABLES.with_borrow_mut(|variables| {
        variables.insert("ANTHROPIC_API_KEY".into(), "sk-ant-environment".into())
    });
    assert!(noted(&mut draft));
    draft.api_key = "sk-ant-typed".into();
    assert!(!noted(&mut draft));
    draft.api_key.clear();
    draft.base_url = "https://gateway.example.com/v1".into();
    assert!(!noted(&mut draft));
    crate::domain::settings::VARIABLES.with_borrow_mut(|variables| variables.clear());
}

#[test]
fn a_remote_server_that_asks_offers_to_sign_in_and_one_signed_in_to_offers_to_sign_out() {
    use crate::agent::mcp::oauth;
    let context = egui::Context::default();
    theme::apply(&context);
    // Nothing listens at either address, so signing in fails at once.
    let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let asking = format!("http://{}/asking/mcp", closed.local_addr().unwrap());
    let signed = format!("http://{}/signed/mcp", closed.local_addr().unwrap());
    drop(closed);
    let server = |name: &str, url: &str| crate::domain::settings::mcp::McpServer {
        name: name.into(),
        url: url.into(),
        ..Default::default()
    };
    let mut draft = Settings {
        mcp_servers: vec![server("asking", &asking), server("signed", &signed)],
        ..Default::default()
    };
    oauth::asked(&asking, "Bearer");
    oauth::keep(
        &signed,
        Some(&oauth::Tokens {
            access_token: "a".into(),
            refresh_token: None,
            renew_at: None,
            token_endpoint: "http://127.0.0.1:1/token".into(),
            client_id: "c".into(),
            client_secret: None,
        }),
    )
    .unwrap();
    let mut frame = |events: Vec<egui::Event>| {
        context.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(700., 2400.),
                )),
                events,
                ..Default::default()
            },
            |context| {
                egui::CentralPanel::default().show(context, |ui| {
                    workspace::show(ui, &mut draft, None, None);
                });
            },
        )
    };
    let texts = |output: &egui::FullOutput| -> Vec<(String, egui::Pos2)> {
        output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Text(text) => {
                    Some((text.galley.job.text.clone(), text.pos + egui::vec2(6., 4.)))
                }
                _ => None,
            })
            .collect()
    };
    let click = |pos: egui::Pos2| {
        let press = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        vec![egui::Event::PointerMoved(pos), press(true), press(false)]
    };
    frame(vec![]);
    let shown = texts(&frame(vec![]));
    let at = |label: &str| {
        shown
            .iter()
            .find(|(text, _)| text == label)
            .map(|(_, pos)| *pos)
            .unwrap_or_else(|| panic!("{label} in {shown:?}"))
    };
    assert!(shown.iter().any(|(text, _)| text == "已登录"));
    let (sign_in, sign_out) = (at("登录"), at("退出登录"));
    frame(click(sign_in));
    assert!(oauth::progress(&asking).is_some(), "signing in has started");
    frame(click(sign_out));
    assert!(oauth::saved(&signed).is_none());
}

#[test]
fn a_connected_server_lists_its_tools_to_switch_off_one_by_one() {
    use crate::agent::mcp;
    let root = crate::workspace::fixture().canonicalize().unwrap();
    let server = mcp::tests::fake("switches");
    let offered = crate::agent::run_request(async {
        Ok::<_, String>(
            mcp::connect(&root, std::slice::from_ref(&server), &Default::default()).await,
        )
    })
    .unwrap();
    assert_eq!(offered.len(), 3);
    let context = egui::Context::default();
    theme::apply(&context);
    let mut draft = Settings {
        mcp_servers: vec![server],
        ..Default::default()
    };
    let frame = |draft: &mut Settings, events: Vec<egui::Event>| {
        let mut changed = false;
        let output = context.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(700., 2400.),
                )),
                events,
                ..Default::default()
            },
            |context| {
                egui::CentralPanel::default().show(context, |ui| {
                    changed = workspace::show(ui, draft, None, None);
                });
            },
        );
        (output, changed)
    };
    let find = |output: &egui::FullOutput, label: &str| {
        output.shapes.iter().find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.job.text.starts_with(label) => {
                Some(text.pos + egui::vec2(6., 4.))
            }
            _ => None,
        })
    };
    let click = |pos: egui::Pos2| {
        let press = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        vec![egui::Event::PointerMoved(pos), press(true), press(false)]
    };
    let (output, _) = frame(&mut draft, vec![]);
    assert!(find(&output, "已连接 · 3 个工具").is_some());
    let header = find(&output, "工具（3）").expect("a connected server lists its tools");
    assert!(find(&output, "fail").is_none(), "the list starts folded");
    frame(&mut draft, click(header));
    let (output, _) = frame(&mut draft, vec![]);
    let fail = find(&output, "fail").expect("each tool has a switch");
    let (_, changed) = frame(&mut draft, click(fail));
    assert!(changed);
    assert_eq!(
        draft.mcp_servers[0].disabled_tools,
        ["fail".to_owned()].into()
    );
    let (output, _) = frame(&mut draft, vec![]);
    assert!(find(&output, "已连接 · 使用 2/3 个工具").is_some());
    // The configuration text shows it too, so it is saved with the server.
    assert!(output.shapes.iter().any(|shape| matches!(&shape.shape,
            egui::Shape::Text(text) if text.galley.job.text.contains("disabledTools"))));
    let all_on = find(&output, "全部开启").unwrap();
    let (_, changed) = frame(&mut draft, click(all_on));
    assert!(changed && draft.mcp_servers[0].disabled_tools.is_empty());
    mcp::tests::retain_for(&root, &[]);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn common_servers_are_added_with_one_click_once_edits_are_applied() {
    let presets = workspace::presets();
    let mut names = std::collections::BTreeSet::new();
    for (json, about) in presets {
        let servers = crate::domain::settings::mcp::parse(json).unwrap();
        assert_eq!(servers.len(), 1, "{json}");
        assert!(names.insert(servers[0].name.clone()) && !about.is_empty());
    }
    let context = egui::Context::default();
    theme::apply(&context);
    let mut draft = Settings::default();
    let mut time = 0.;
    let mut frame = |draft: &mut Settings, events: Vec<egui::Event>| {
        let mut changed = false;
        // A folded list opens over a few frames.
        time += 1.;
        let output = context.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(700., 2400.),
                )),
                events,
                time: Some(time),
                ..Default::default()
            },
            |context| {
                egui::CentralPanel::default().show(context, |ui| {
                    changed = workspace::show(ui, draft, None, None);
                });
            },
        );
        (output, changed)
    };
    let all = |output: &egui::FullOutput, label: &str| -> Vec<egui::Pos2> {
        output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.job.text == label => {
                    Some(text.pos + egui::vec2(6., 4.))
                }
                _ => None,
            })
            .collect()
    };
    let click = |pos: egui::Pos2| {
        let press = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        vec![egui::Event::PointerMoved(pos), press(true), press(false)]
    };
    let (output, _) = frame(&mut draft, vec![]);
    let header = all(&output, "添加常用服务器")[0];
    frame(&mut draft, click(header));
    frame(&mut draft, vec![]);
    let (output, _) = frame(&mut draft, vec![]);
    let adds = all(&output, "添加");
    assert_eq!(adds.len(), presets.len());
    let (_, changed) = frame(&mut draft, click(adds[0]));
    assert!(changed);
    assert_eq!(draft.mcp_servers.len(), 1);
    assert_eq!(draft.mcp_servers[0].name, "playwright");
    let (output, _) = frame(&mut draft, vec![]);
    assert_eq!(all(&output, "已添加").len(), 1);
    assert_eq!(all(&output, "添加").len(), presets.len() - 1);
    // The configuration text shows it, ready to edit.
    assert!(output.shapes.iter().any(|shape| matches!(&shape.shape,
        egui::Shape::Text(text) if text.galley.job.text.contains("@playwright/mcp"))));
    // One named before it is added too, with no edits left to apply, and so is one
    // after both in settings saved with another order.
    let adds = all(&output, "添加");
    let (_, changed) = frame(&mut draft, click(adds[0]));
    assert!(changed);
    assert_eq!(draft.mcp_servers.len(), 2);
    assert_eq!(draft.mcp_servers[0].name, "context7");
    draft.mcp_servers.reverse();
    frame(&mut draft, vec![]);
    let (output, _) = frame(&mut draft, vec![]);
    assert!(all(&output, "应用").is_empty());
    let adds = all(&output, "添加");
    assert_eq!(adds.len(), presets.len() - 2);
    let (_, changed) = frame(&mut draft, click(adds[0]));
    assert!(changed && draft.mcp_servers.len() == 3);
}

#[test]
fn a_long_tool_list_is_filtered_by_name_or_description() {
    let listed: Vec<(String, String)> = [
        ("create_issue", "Open an issue"),
        ("list_pull_requests", "Pull requests of a repository"),
        ("search_code", "Search code across GitHub"),
    ]
    .map(|(name, about)| (name.to_owned(), about.to_owned()))
    .into();
    let names = |filter: &str| -> Vec<String> {
        workspace::matching(&listed, filter)
            .iter()
            .map(|(name, _)| name.clone())
            .collect()
    };
    assert_eq!(names("  ").len(), 3);
    assert_eq!(names("ISSUE"), ["create_issue"]);
    assert_eq!(names("pull"), ["list_pull_requests"]);
    assert_eq!(names("github"), ["search_code"]);
    assert!(names("nothing").is_empty());
}

#[test]
fn a_bug_report_opens_with_this_version_and_system_filled_in() {
    let url = bug_report_url();
    assert!(
        url.starts_with(concat!(
            env!("CARGO_PKG_REPOSITORY"),
            "/issues/new?template=bug_report.yml&"
        )),
        "{url}"
    );
    assert!(
        url.contains(concat!("&version=", env!("CARGO_PKG_VERSION"), "&")),
        "{url}"
    );
    // The fields it fills are the form's own, and the system one of its choices.
    let form = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/.github/ISSUE_TEMPLATE/bug_report.yml"
    ));
    assert!(form.contains("id: version") && form.contains("id: os"));
    let system = url.rsplit("&os=").next().unwrap();
    assert!(form.contains(&format!("        - {system}\n")), "{system}");
}

#[test]
fn the_certificate_file_is_checked_off_the_interface_s_thread_and_again_once_changed() {
    let folder = crate::workspace::fixture();
    let file = folder.join("company.pem");
    std::fs::write(&file, "not a certificate").unwrap();
    let network = crate::domain::settings::NetworkSettings {
        ca_certificates: file.display().to_string(),
        ..Default::default()
    };
    let context = egui::Context::default();
    let check = |network: &crate::domain::settings::NetworkSettings| {
        let mut answer = None;
        let _ = context.run(egui::RawInput::default(), |context| {
            egui::CentralPanel::default().show(context, |ui| {
                answer = Some(super::services::checked_certificates(ui, network));
            });
        });
        answer.unwrap().1
    };
    let settled = |network: &crate::domain::settings::NetworkSettings| {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            if let Some(read) = check(network) {
                return read;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the check never ended"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    };
    // The first frame does not wait for the file.
    assert_eq!(check(&network), None);
    let error = settled(&network).unwrap_err();
    assert!(error.contains("company.pem"), "{error}");
    // Another path is checked anew.
    let missing = crate::domain::settings::NetworkSettings {
        ca_certificates: folder.join("missing.pem").display().to_string(),
        ..Default::default()
    };
    assert_eq!(check(&missing), None);
    assert!(settled(&missing).unwrap_err().contains("missing.pem"));
}

#[test]
fn a_provider_picked_by_mistake_loses_nothing_once_the_earlier_one_is_picked_again() {
    use crate::domain::settings::Provider;
    let mut left = Default::default();
    let mut service = Settings::default().connection;
    service.provider = Provider::Anthropic;
    service.name = "Gateway".into();
    service.base_url = "https://gateway.example.com/v1".into();
    service.api_key = "gateway-key".into();
    service.headers = "{\"X-Team\": \"one\"}".into();
    service.custom_models = "team-model".into();
    let before = service.clone();
    for (picked, previous) in [
        (Provider::OpenAi, Provider::Anthropic),
        (Provider::DeepSeek, Provider::OpenAi),
    ] {
        service.provider = picked;
        services::provider_picked(&mut left, &mut service, previous);
        assert!(service.api_key.is_empty() && service.custom_models.is_empty());
        assert_eq!(service.base_url, picked.base_url());
    }
    service.provider = Provider::Anthropic;
    services::provider_picked(&mut left, &mut service, Provider::DeepSeek);
    assert!(service == before);
    // What was typed for the provider left in between comes back too.
    service.provider = Provider::OpenAi;
    services::provider_picked(&mut left, &mut service, Provider::Anthropic);
    assert_eq!(service.base_url, Provider::OpenAi.base_url());
}
