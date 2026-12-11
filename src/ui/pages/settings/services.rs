use super::{Action, ConnectionStatus, controls};
use crate::{
    domain::{
        Settings,
        settings::{ApiProtocol, Provider, ProxyMode, ProxyScope},
    },
    ui::{atoms, theme},
};
use eframe::egui::{self, RichText};

mod selector;

pub(super) fn show(
    ui: &mut egui::Ui,
    draft: &mut Settings,
    status: &ConnectionStatus,
    action: &mut Action,
) {
    controls::section(ui, "模型连接", "保存多个服务，模型在对话中选择。");
    let mut selected = draft.id;
    ui.horizontal(|ui| {
        if let Some(service) = selector::show(ui, draft, "settings-service", 160.) {
            selected = service;
        }
        if ui.button("添加服务").clicked() {
            draft.add_service();
            selected = draft.id;
            action.edited = true;
        }
        // Removing a service drops its key and settings, so it takes a second click
        // within a few seconds.
        let armed_id = egui::Id::new(("remove-service-armed", draft.id));
        let now = ui.input(|input| input.time);
        let armed = ui
            .data(|data| data.get_temp::<f64>(armed_id))
            .is_some_and(|at| now - at < 3.);
        let label = if armed {
            "确认移除"
        } else {
            "移除服务"
        };
        let button = if armed {
            // Repaint so the button turns back once the few seconds are up.
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(250));
            egui::Button::new(RichText::new(label).color(theme::palette(ui.ctx()).error_text()))
        } else {
            egui::Button::new(label)
        };
        if ui.add_enabled(draft.can_remove_service(), button).clicked() {
            if armed {
                ui.data_mut(|data| data.remove::<f64>(armed_id));
                action.edited |= draft.remove_service();
                selected = draft.id;
            } else {
                ui.data_mut(|data| data.insert_temp(armed_id, now));
            }
        }
    });
    if selected != draft.id {
        action.edited |= draft.switch_service(selected);
    }
    ui.add_space(12.);
    let previous_provider = draft.provider;
    action.edited |= controls::choice_with(
        ui,
        "服务厂商",
        &mut draft.provider,
        &Provider::ALL.map(|provider| (provider, provider.label())),
        |ui, provider, label| atoms::BrandOption::provider(ui.ctx(), label, provider),
    );
    if previous_provider != draft.provider {
        draft.base_url = draft.provider.base_url().into();
        draft.api_key.clear();
        draft.connection.clear_models();
        draft.protocol = ApiProtocol::Auto;
        if draft.name == "默认服务"
            || draft.name.starts_with("服务 ")
            || draft.name == previous_provider.label()
        {
            draft.name = draft.provider.label().into();
        }
    }
    ui.label(
        RichText::new("选择厂商会填入官方地址并清空旧密钥；地址可改为区域端点或代理。").weak(),
    );
    if !draft.enabled {
        action.edited |= ui.checkbox(&mut draft.enabled, "启用此服务").changed();
    }
    ui.label("服务名称");
    action.edited |= atoms::text_input(ui, &mut draft.name, "例如：本地 / DeepSeek", false);
    ui.label("API 根地址");
    // Empty until set; the hint shows the provider's official address.
    let hint = match draft.provider.base_url() {
        "" => "https://api.example.com/v1",
        official => official,
    };
    action.edited |= atoms::text_input(ui, &mut draft.base_url, hint, false);
    ui.label("API Key");
    action.edited |= atoms::text_input(ui, &mut draft.api_key, "输入 API Key", true);
    ui.label(RichText::new("密钥保存在本机配置中，本地免密服务可留空。").weak());
    ui.add_space(8.);
    ui.horizontal(|ui| {
        if ui
            .add_enabled(
                *status != ConnectionStatus::Testing && draft.connection.configured(),
                egui::Button::new("测试连接"),
            )
            .clicked()
        {
            action.test_connection = true;
        }
        if !action.edited {
            match status {
                ConnectionStatus::Testing => {
                    ui.spinner();
                    ui.label(RichText::new("正在测试…").weak());
                }
                ConnectionStatus::Connected(elapsed) => {
                    ui.colored_label(
                        theme::palette(ui.ctx()).success_text(),
                        format!("连接成功 · {} ms", elapsed.as_millis()),
                    );
                }
                _ => {}
            }
        }
    });
    if !action.edited {
        if let ConnectionStatus::Failed(error) = status {
            ui.colored_label(theme::palette(ui.ctx()).error_text(), error);
        }
    }
    ui.add_space(16.);
    egui::CollapsingHeader::new("网络代理").show(ui, |ui| {
        action.edited |= controls::choice(
            ui,
            "代理方式",
            &mut draft.network.mode,
            &[
                (ProxyMode::Auto, "自动"),
                (ProxyMode::Direct, "直连"),
                (ProxyMode::Custom, "自定义"),
            ],
        );
        ui.label(RichText::new("自动读取代理环境变量。本地模型地址始终直连。").weak());
        action.edited |= controls::choice(
            ui,
            "作用范围",
            &mut draft.network.scope,
            &[
                (ProxyScope::Model, "模型请求"),
                (ProxyScope::Tools, "工具进程"),
                (ProxyScope::Both, "模型与工具"),
            ],
        );
        if draft.network.mode == ProxyMode::Custom {
            action.edited |= atoms::text_input(
                ui,
                &mut draft.network.proxy_url,
                "http://127.0.0.1:7890",
                false,
            );
            if let Err(error) = draft.network.validate() {
                ui.colored_label(theme::palette(ui.ctx()).error_text(), error);
            }
        }
        ui.label(RichText::new("工具代理对后续任务中的新进程生效。").weak());
    });
    egui::CollapsingHeader::new("高级连接").show(ui, |ui| {
        action.edited |= ui.checkbox(&mut draft.enabled, "启用此服务").changed();
        // Any preset can be pointed at a compatible gateway; the protocol says what it
        // speaks when that differs from the provider's own.
        action.edited |= controls::choice(
            ui,
            "API 协议",
            &mut draft.protocol,
            &[
                (ApiProtocol::Auto, "自动"),
                (ApiProtocol::ChatCompletions, "Chat Completions"),
                (ApiProtocol::Responses, "Responses"),
                (ApiProtocol::Anthropic, "Claude Messages"),
                (ApiProtocol::Gemini, "Gemini generateContent"),
                (ApiProtocol::Ollama, "Ollama 原生"),
            ],
        );

        action.edited |= controls::choice(
            ui, "上下文窗口", &mut draft.auto_context_window,
            &[(true, "自动识别"), (false, "手动设置")],
        );
        if let Some(context) = draft.detected_context() {
            let source = match context.source {
                crate::domain::model::ContextSource::Service => "模型服务",
                crate::domain::model::ContextSource::ModelsDev => "Models.dev",
                crate::domain::model::ContextSource::ModelsDevAlias => "Models.dev（别名估算）",
            };
            ui.label(RichText::new(format!("当前模型：{} tokens · {source}", context.window)).weak());
        }
        let window_label = if draft.auto_context_window { "备用窗口 token" } else { "上下文窗口 token" };
        action.edited |= controls::number(
            ui,
            window_label,
            egui::DragValue::new(&mut draft.context_window_tokens).range(4096..=2_097_152),
        );
        ui.label(
            RichText::new("自动识别优先使用服务提供的限制，再从 Models.dev 补齐；未知模型使用备用窗口。代理有限制时可切换手动设置。")
                .weak(),
        );
        let mut tokens = draft.max_output_tokens.unwrap_or(0);
        if controls::number(
            ui,
            "输出 token 上限",
            egui::DragValue::new(&mut tokens).range(0..=262_144),
        ) {
            draft.max_output_tokens = (tokens > 0).then_some(tokens);
            action.edited = true;
        }
        ui.label(
            RichText::new("0 使用服务默认值；Claude Messages 默认 8192。超时不限制工具循环轮数。")
                .weak(),
        );
        action.edited |= controls::seconds(
            ui,
            "建立连接超时",
            &mut draft.requests.connect_seconds,
            1..=120,
        );
        action.edited |= controls::seconds(
            ui,
            "等待响应超时",
            &mut draft.requests.response_seconds,
            1..=600,
        );
        action.edited |= controls::seconds(
            ui,
            "生成无进展超时",
            &mut draft.requests.idle_seconds,
            1..=1800,
        );
        action.edited |= controls::seconds(
            ui,
            "单轮生成最长等待",
            &mut draft.requests.total_seconds,
            draft.requests.idle_seconds..=7200,
        );
        ui.label(
            RichText::new(
                "正文、思考和工具参数都算生成进展；心跳不算。最长等待不限制工具循环轮数。",
            )
            .weak(),
        );
    });
}
