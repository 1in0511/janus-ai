use super::*;

#[test]
fn settings_page_has_no_save_or_cancel_actions_at_supported_window_heights() {
    for height in [608., 650.] {
        let mut app = app();
        crate::inference::tests::support::set_protocol(
            &mut app.state.settings,
            crate::inference::Api::Native,
        );
        let context = egui::Context::default();
        egui_extras::install_image_loaders(&context);
        #[cfg(target_os = "macos")]
        crate::platform::macos::apply_system_fonts(&context).unwrap();
        theme::apply(&context);
        app.open_settings();
        let output = context.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900., height),
                )),
                ..Default::default()
            },
            |context| {
                app.header(context, 1.);
                app.sidebar(context, 1.);
                app.settings_page(context);
            },
        );
        let text_position = |label| {
            output.shapes.iter().find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.job.text == label => Some(text.pos),
                _ => None,
            })
        };
        assert!(text_position("保存").is_none());
        assert!(text_position("取消").is_none());
        let address = text_position("API 根地址").expect("settings in the main content area");
        assert!(address.x >= 216. && address.y > 52.);
        assert!(text_position("测试连接").is_some());
        assert!(text_position("模型名称").is_none());
        assert!(text_position("获取模型列表").is_none());
    }
}

#[test]
#[ignore = "synthetic conversation switching benchmark"]
fn long_conversation_switch_benchmark() {
    let mut app = app();
    let context = egui::Context::default();
    theme::apply(&context);
    let text = format!(
        "## Synthetic reply\n\n{}\n\n```rust\n{}\n```",
        "A paragraph with **bold**, `code` and a [link](https://example.com).\n\n".repeat(8),
        "let value = 42;\n".repeat(30)
    );
    for _ in 0..200 {
        app.state.chats[0].begin("Synthetic question".into());
        app.state.chats[0].messages.last_mut().unwrap().content = text.clone();
    }
    let start = Instant::now();
    chat_frame(&mut app, &context, vec![]);
    let cold = start.elapsed();
    app.state.chats.push(Chat::new(2));
    app.select_chat(2);
    chat_frame(&mut app, &context, vec![]);
    app.select_chat(1);
    let start = Instant::now();
    chat_frame(&mut app, &context, vec![]);
    eprintln!("400 messages: cold={cold:?}, switch={:?}", start.elapsed());
}
