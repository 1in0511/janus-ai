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
    controls::section(
        ui,
        t!("模型连接", "Model connections"),
        t!(
            "保存多个服务，模型在对话中选择。",
            "Save several services and pick the model in each chat."
        ),
    );
    let mut selected = draft.id;
    let generation_id = egui::Id::new("service-fields-generation");
    ui.horizontal(|ui| {
        if let Some(service) = selector::show(ui, draft, "settings-service", 160.) {
            selected = service;
        }
        if ui.button(t!("添加服务", "Add service")).clicked() {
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
            t!("确认移除", "Confirm removal")
        } else {
            t!("移除服务", "Remove service")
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
                // A service added next may take the removed one's id.
                ui.data_mut(|data| {
                    let generation = data.get_temp_mut_or_default::<u64>(generation_id);
                    *generation += 1;
                });
            } else {
                ui.data_mut(|data| data.insert_temp(armed_id, now));
            }
        }
    });
    if selected != draft.id {
        action.edited |= draft.switch_service(selected);
    }
    // Each service's fields keep their own state, undo history included, so Cmd+Z in
    // one never brings back what was typed in another's, nor in a service added in the
    // place of a removed one.
    let service = draft.id;
    let generation = ui.data(|data| data.get_temp::<u64>(generation_id).unwrap_or(0));
    ui.push_id(("service-fields", service, generation), |ui| {
        fields(ui, draft, status, action)
    });
}

fn fields(ui: &mut egui::Ui, draft: &mut Settings, status: &ConnectionStatus, action: &mut Action) {
    ui.add_space(12.);
    let previous_provider = draft.provider;
    action.edited |= controls::choice_with(
        ui,
        t!("服务厂商", "Provider"),
        &mut draft.provider,
        &Provider::ALL.map(|provider| (provider, provider.label())),
        |ui, provider, label| atoms::BrandOption::provider(ui.ctx(), label, provider),
    );
    if previous_provider != draft.provider {
        draft.connection.provider_changed(previous_provider);
    }
    ui.label(
        RichText::new(t!("选择厂商会填入官方地址并清空旧密钥；地址可改为区域端点或代理。", "Choosing a provider fills in its official URL and clears the old keys. The URL can be changed to a regional endpoint or proxy.")).weak(),
    );
    if !draft.enabled {
        action.edited |= ui
            .checkbox(&mut draft.enabled, t!("启用此服务", "Enable this service"))
            .changed();
    }
    ui.label(t!("服务名称", "Service name"));
    action.edited |= atoms::text_input(
        ui,
        &mut draft.name,
        t!("例如：本地 / DeepSeek", "E.g. Local / DeepSeek"),
        false,
    );
    ui.label(t!("API 根地址", "API base URL"));
    // Empty until set; the hint shows the provider's official address.
    let hint = match draft.provider.base_url() {
        "" => "https://api.example.com/v1",
        official => official,
    };
    action.edited |= atoms::text_input(ui, &mut draft.base_url, hint, false);
    ui.horizontal(|ui| {
        ui.label("API Key");
        // The provider's key page, while the address is still the provider's own.
        let official = draft.base_url.trim().trim_end_matches('/');
        if let Some(page) = draft.provider.key_page()
            && (official.is_empty() || official == draft.provider.base_url())
        {
            ui.hyperlink_to(
                RichText::new(t!("获取 API Key", "Get an API key")).small(),
                page,
            );
        }
    });
    let key_edited = atoms::text_input(
        ui,
        &mut draft.api_key,
        t!("输入 API Key", "Enter API key"),
        true,
    );
    action.edited |= key_edited;
    // A key pasted before any address is for the provider's own, which the field only
    // hinted at.
    if key_edited && draft.base_url.trim().is_empty() && !draft.api_key.trim().is_empty() {
        draft.base_url = draft.provider.base_url().into();
    }
    // An empty key at the provider's own address is taken from its usual variable.
    if let Some((variable, _)) = draft.environment_key(false) {
        ui.label(
            RichText::new(tf!(
                "正在使用环境变量 {} 中的 Key。",
                "Using the key in the {} environment variable.",
                variable
            ))
            .weak(),
        );
    }
    ui.label(RichText::new(t!("密钥保存在本机配置中，本地免密服务可留空。", "The API key is stored in local settings. Leave it empty for local services without one.")).weak());
    ui.add_space(8.);
    ui.horizontal(|ui| {
        if ui
            .add_enabled(
                *status != ConnectionStatus::Testing && draft.connection.configured(),
                egui::Button::new(t!("测试连接", "Test connection")),
            )
            .clicked()
        {
            action.test_connection = true;
        }
        if !draft.connection.configured() {
            ui.label(RichText::new(t!("先填写 API 根地址", "Enter the API base URL first")).weak());
        }
        if !action.edited {
            match status {
                ConnectionStatus::Testing => {
                    ui.spinner();
                    ui.label(RichText::new(t!("正在测试…", "Testing…")).weak());
                }
                ConnectionStatus::Connected(elapsed) => {
                    ui.colored_label(
                        theme::palette(ui.ctx()).success_text(),
                        tf!("连接成功 · {} ms", "Connected · {} ms", elapsed.as_millis()),
                    );
                }
                _ => {}
            }
        }
    });
    if !action.edited
        && let ConnectionStatus::Failed(error) = status
    {
        ui.colored_label(theme::palette(ui.ctx()).error_text(), error);
    }
    ui.add_space(16.);
    egui::CollapsingHeader::new(t!("网络代理", "Network proxy")).show(ui, |ui| {
        action.edited |= controls::choice(
            ui,
            t!("代理方式", "Proxy mode"),
            &mut draft.network.mode,
            &[
                (ProxyMode::Auto, t!("自动", "Auto")),
                (ProxyMode::Direct, t!("直连", "Direct")),
                (ProxyMode::Custom, t!("自定义", "Custom")),
            ],
        );
        ui.label(RichText::new(t!("自动读取代理环境变量；没有时使用登录 shell 或系统设置里的代理。本地模型地址始终直连。只能使用 HTTP 代理，不能使用 SOCKS 代理。", "Reads proxy environment variables, else the proxy your login shell or system settings set. Local model URLs always connect directly. Only HTTP proxies can be used, not SOCKS ones.")).weak());
        action.edited |= controls::choice(
            ui,
            t!("作用范围", "Applies to"),
            &mut draft.network.scope,
            &[
                (ProxyScope::Model, t!("模型请求", "Model requests")),
                (ProxyScope::Tools, t!("工具进程", "Tool processes")),
                (ProxyScope::Both, t!("模型与工具", "Models and tools")),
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
        ui.label(RichText::new(t!("工具代理对后续任务中的新进程生效。", "The tool proxy applies to new processes in later tasks.")).weak());
        ui.add_space(8.);
        ui.label(t!("额外信任的根证书", "Extra trusted root certificates"));
        action.edited |= atoms::text_input(
            ui,
            &mut draft.network.ca_certificates,
            t!("PEM 或 DER 证书文件的路径", "Path to a PEM or DER certificate file"),
            false,
        );
        // The file chosen, or else the one a variable names, read as requests will.
        let environment = draft.network.certificates_from_environment(false);
        if let Some((variable, path)) = &environment {
            ui.label(RichText::new(tf!("留空，因此使用 {variable} 指定的证书文件：{path}", "Empty, so the certificate file {variable} names is used: {path}")).weak());
        }
        let checked_file = match &environment {
            Some((_, path)) => Some(crate::domain::settings::NetworkSettings {
                ca_certificates: path.clone(),
                ..Default::default()
            }),
            None => (!draft.network.ca_certificates.trim().is_empty()).then(|| draft.network.clone()),
        };
        if let Some(network) = checked_file {
            // Read again only when the path or the file changes, not on every frame.
            let id = ui.id().with("ca-certificates");
            let modified = std::fs::metadata(network.ca_certificates.trim())
                .and_then(|metadata| metadata.modified())
                .ok();
            let path = (network.ca_certificates.clone(), modified);
            let checked = ui
                .data(|data| {
                    data.get_temp::<((String, Option<std::time::SystemTime>), Result<usize, String>)>(id)
                })
                .filter(|(checked, _)| *checked == path)
                .map(|(_, result)| result)
                .unwrap_or_else(|| {
                    let result = network.certificates().map(|found| found.len());
                    ui.data_mut(|data| data.insert_temp(id, (path, result.clone())));
                    result
                });
            match checked {
                Ok(count) => ui.colored_label(
                    theme::palette(ui.ctx()).success_text(),
                    tf!("已读取 {count} 个证书", "{count} certificates read"),
                ),
                Err(error) => ui.colored_label(theme::palette(ui.ctx()).error_text(), error),
            };
        }
        ui.label(RichText::new(t!("公司网络会检查 HTTPS 流量，或自建网关使用自己的证书机构时填写。模型请求、网页工具、工作区命令、MCP 服务器和更新检查都会信任这些证书。留空时，模型请求、网页工具、MCP 服务器和更新检查会信任环境变量 NODE_EXTRA_CA_CERTS 或 SSL_CERT_FILE 指定的文件。", "For a company network that inspects HTTPS, or a gateway with its own certificate authority. Model requests, web tools, workspace commands, MCP servers and update checks all trust these certificates. Left empty, model requests, web tools, MCP servers and update checks trust the file the NODE_EXTRA_CA_CERTS or SSL_CERT_FILE variable names.")).weak());
    });
    egui::CollapsingHeader::new(t!("高级连接", "Advanced connection")).show(ui, |ui| {
        action.edited |= ui.checkbox(&mut draft.enabled, t!("启用此服务", "Enable this service")).changed();
        // Any preset can be pointed at a compatible gateway; the protocol says what it
        // speaks when that differs from the provider's own.
        action.edited |= controls::choice(
            ui,
            t!("API 协议", "API protocol"),
            &mut draft.protocol,
            &[
                (ApiProtocol::Auto, t!("自动", "Auto")),
                (ApiProtocol::ChatCompletions, "Chat Completions"),
                (ApiProtocol::Responses, "Responses"),
                (ApiProtocol::Anthropic, "Claude Messages"),
                (ApiProtocol::Gemini, "Gemini generateContent"),
                (ApiProtocol::Ollama, t!("Ollama 原生", "Ollama native")),
            ],
        );

        action.edited |= controls::choice(
            ui, t!("上下文窗口", "Context window"), &mut draft.auto_context_window,
            &[(true, t!("自动识别", "Detect automatically")), (false, t!("手动设置", "Set manually"))],
        );
        // The model chats use, when this service knows its window; otherwise the
        // service's own first model, named either way.
        let chat_model = draft
            .connection
            .model_contexts
            .get(&draft.chat_model)
            .filter(|context| draft.auto_context_window && context.valid())
            .map(|context| (draft.chat_model.clone(), context));
        let shown = chat_model.or_else(|| {
            draft
                .detected_context()
                .map(|context| (draft.model.clone(), context))
        });
        if let Some((name, context)) = shown {
            let source = match context.source {
                crate::domain::model::ContextSource::Service => t!("模型服务", "Model services"),
                crate::domain::model::ContextSource::ModelsDev => "Models.dev",
                crate::domain::model::ContextSource::ModelsDevAlias => t!("Models.dev（别名估算）", "Models.dev (alias estimate)"),
            };
            ui.label(RichText::new(tf!("{name}：{} tokens · {source}", "{name}: {} tokens · {source}", context.window)).weak());
        }
        let window_label = if draft.auto_context_window { t!("备用窗口 token", "Fallback window tokens") } else { t!("上下文窗口 token", "Context window tokens") };
        action.edited |= controls::number(
            ui,
            window_label,
            egui::DragValue::new(&mut draft.context_window_tokens).range(4096..=2_097_152),
        );
        ui.label(
            RichText::new(t!("自动识别优先使用服务提供的限制，再从 Models.dev 补齐；未知模型使用备用窗口。代理有限制时可切换手动设置。", "Detection prefers the limit reported by the service, then fills gaps from Models.dev; unknown models use the fallback window. Switch to manual if a proxy imposes a limit."))
                .weak(),
        );
        let mut tokens = draft.max_output_tokens.unwrap_or(0);
        if controls::number(
            ui,
            t!("输出 token 上限", "Output token limit"),
            egui::DragValue::new(&mut tokens).range(0..=262_144),
        ) {
            draft.max_output_tokens = (tokens > 0).then_some(tokens);
            action.edited = true;
        }
        ui.label(
            RichText::new(t!("0 表示按模型自身的输出上限（取自服务或 Models.dev，不超过窗口的四分之一和 64K，Claude 为 32K）；不知道时用服务默认值，Claude Messages 为 8192。超时不限制工具循环轮数。", "0 asks for the model's own output limit, from the service or Models.dev, within a quarter of the window and 64K, 32K for Claude; where it is not known, the service default, 8192 for Claude Messages. Timeouts do not limit tool-loop rounds."))
                .weak(),
        );
        ui.add_space(4.);
        ui.label(t!("自定义模型", "Custom models"));
        action.edited |= ui
            .add(
                egui::TextEdit::singleline(&mut draft.custom_models)
                    .desired_width(f32::INFINITY)
                    .hint_text(t!("模型名，用逗号分隔", "Model names, separated by commas")),
            )
            .changed();
        ui.label(
            RichText::new(t!(
                "加在服务列出的模型之后，供模型列表里没有的模型使用，例如 Azure OpenAI 的部署名、网关的别名，或不提供模型列表的服务。",
                "Added after the models the service lists, for models it does not list, such as Azure OpenAI deployment names, a gateway's aliases, or any model of a service that lists none."
            ))
            .weak(),
        );
        ui.add_space(4.);
        ui.label(t!("请求参数（JSON）", "Request parameters (JSON)"));
        action.edited |= ui
            .add(
                egui::TextEdit::multiline(&mut draft.parameters)
                    .code_editor()
                    .desired_rows(2)
                    .desired_width(f32::INFINITY)
                    .hint_text(r#"{"temperature": 0.7}"#),
            )
            .changed();
        if let Err(error) = draft.request_parameters() {
            ui.colored_label(theme::palette(ui.ctx()).error_text(), error);
        }
        ui.label(
            RichText::new(t!(
                "合并进发往这个服务的每个请求，对它的所有模型生效。对象逐层合并（Gemini 的参数写在 generationConfig 里），值为 null 时去掉 Janus 原本发送的字段。参数不被接受时请求会失败。",
                "Merged into every request to this service, for all its models. Objects merge level by level (Gemini's go inside generationConfig), and null removes a field Janus would send. A parameter the service does not accept makes the request fail."
            ))
            .weak(),
        );
        ui.add_space(4.);
        ui.label(t!("请求头（JSON）", "Request headers (JSON)"));
        action.edited |= ui
            .add(
                egui::TextEdit::multiline(&mut draft.headers)
                    .code_editor()
                    .desired_rows(2)
                    .desired_width(f32::INFINITY)
                    .hint_text(r#"{"X-Title": "Janus"}"#),
            )
            .changed();
        if let Err(error) = draft.request_headers() {
            ui.colored_label(theme::palette(ui.ctx()).error_text(), error);
        }
        ui.label(
            RichText::new(t!(
                "随发往这个服务的每个请求发送，包括读取模型列表，供需要自己请求头的网关使用（如 Cloudflare AI Gateway、Portkey、Helicone）。同名时替换 Janus 原本发送的请求头，包括 API 密钥。和 API 密钥一样保存在本机。",
                "Sent with every request to this service, model listing included, for gateways that ask for their own (such as Cloudflare AI Gateway, Portkey or Helicone). A header of the same name replaces the one Janus would send, the API key's included. Kept on this computer like the API key."
            ))
            .weak(),
        );
        action.edited |= controls::seconds(
            ui,
            t!("建立连接超时", "Connect timeout"),
            &mut draft.requests.connect_seconds,
            1..=120,
        );
        action.edited |= controls::seconds(
            ui,
            t!("等待响应超时", "Response timeout"),
            &mut draft.requests.response_seconds,
            1..=600,
        );
        action.edited |= controls::seconds(
            ui,
            t!("生成无进展超时", "Stalled generation timeout"),
            &mut draft.requests.idle_seconds,
            1..=1800,
        );
        action.edited |= controls::seconds(
            ui,
            t!("单轮生成最长等待", "Max wait per generation"),
            &mut draft.requests.total_seconds,
            draft.requests.idle_seconds..=7200,
        );
        ui.label(
            RichText::new(
                t!("正文、思考和工具参数都算生成进展；心跳不算。最长等待不限制工具循环轮数。", "Text, thinking and tool arguments count as progress; heartbeats do not. The max wait does not limit tool-loop rounds."),
            )
            .weak(),
        );
    });
}
