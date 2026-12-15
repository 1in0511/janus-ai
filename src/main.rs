#![cfg_attr(all(target_os = "windows", not(test)), windows_subsystem = "windows")]

#[macro_use]
mod i18n;

mod agent;
mod app;
mod crash;
mod domain;
mod inference;
mod office;
mod pdf;
mod trace;

mod platform;
mod storage;
mod ui;
mod workspace;
use eframe::egui;

fn main() -> eframe::Result<()> {
    i18n::apply(domain::settings::Language::System);
    #[cfg(unix)]
    if let Some(code) = workspace::run_process_guard() {
        std::process::exit(code);
    }
    if let Some(text) = platform::command_line::answer(std::env::args_os().skip(1)) {
        platform::command_line::print(&text);
        return Ok(());
    }
    crash::install();
    let folder = platform::open_folder::requested(std::env::args_os().skip(1));
    // One instance per data directory: a dev build with its own JANUS_DATA_DIR runs
    // beside the installed app, and never touches the installed app's directory.
    let smoke = std::env::args_os().skip(1).any(|arg| arg == "--smoke-ui");
    // A data folder that cannot be made or locked, on a read-only or network volume,
    // says so as a failed start does: launched from Finder or a menu, a message on
    // standard error is never seen.
    let instance = match platform::single_instance::acquire(&janus::paths::data_directory()) {
        Ok(instance) => instance,
        Err(error) => {
            let folder = janus::paths::data_directory();
            let folder = folder.display();
            let error = eframe::Error::AppCreation(
                tf!(
                    "无法使用数据文件夹 {folder}：{error}",
                    "Could not use the data folder {folder}: {error}"
                )
                .into(),
            );
            failed_to_start(&error, smoke);
            return Err(error);
        }
    };
    let Some(_instance) = instance else {
        // `janus <folder>` while Janus runs opens it there.
        let mut running = t!("Janus 已在运行。", "Janus is already running.").to_owned();
        if let Some(folder) = &folder {
            match platform::open_folder::send(&janus::paths::data_directory(), folder) {
                Ok(request)
                    if platform::open_folder::taken(
                        &request,
                        std::time::Duration::from_secs(3),
                    ) =>
                {
                    return Ok(());
                }
                // Its window is not being drawn, as a minimized one on Windows is not.
                Ok(_) => {
                    let folder = folder.display();
                    running = tf!(
                        "Janus 已在运行。显示它的窗口后，会在其中打开 {folder}。",
                        "Janus is already running. {folder} opens in it once its window is shown."
                    );
                }
                Err(error) => eprintln!("janus: {error}"),
            }
        }
        eprintln!("{running}");
        // macOS brings the running app forward itself; a launcher elsewhere starts a
        // second copy, which would otherwise end without a word.
        #[cfg(any(target_os = "linux", target_os = "windows"))]
        platform::dialogs::alert(ui::identity::NAME, &running);
        return Ok(());
    };
    if !smoke {
        platform::login::warm();
        platform::editors::warm();
    }
    #[cfg(target_os = "linux")]
    if !smoke {
        platform::shortcut::on_installed_launch();
    }
    let window = storage::window::WindowState::load(&janus::paths::data_directory());
    let viewport = egui::ViewportBuilder::default()
        .with_title(ui::identity::NAME)
        .with_app_id(ui::identity::APP_ID)
        .with_icon(ui::identity::platform_icon(256).expect("invalid embedded Janus icon"))
        .with_inner_size(window.size)
        .with_min_inner_size(storage::window::MIN_SIZE)
        .with_maximized(window.maximized)
        .with_transparent(false);
    #[cfg(target_os = "macos")]
    let viewport = viewport
        .with_fullsize_content_view(true)
        .with_title_shown(false)
        .with_titlebar_shown(false);
    let options = eframe::NativeOptions {
        viewport,
        // Open in the middle of the primary display every time, not where the
        // system's default cascade would place it.
        centered: true,
        ..Default::default()
    };
    let result = eframe::run_native(
        ui::identity::NAME,
        options,
        Box::new(move |cc| {
            #[cfg(target_os = "macos")]
            platform::macos::apply_system_fonts(&cc.egui_ctx)?;
            #[cfg(any(target_os = "linux", target_os = "windows"))]
            platform::desktop::apply_system_fonts(&cc.egui_ctx);
            let mut app = app::JanusApp::new(cc)?;
            app.listen_for_folders(&cc.egui_ctx);
            if let Some(folder) = &folder {
                app.open_folder(folder);
            }
            #[cfg(target_os = "windows")]
            platform::windows::set_taskbar_icon(cc);
            #[cfg(target_os = "macos")]
            platform::macos::apply_window_style(cc)?;
            if smoke {
                cc.egui_ctx.on_end_pass(
                    "janus-startup-smoke",
                    std::sync::Arc::new(|context| {
                        context.send_viewport_cmd(egui::ViewportCommand::Close);
                    }),
                );
            }
            Ok(Box::new(app))
        }),
    );
    if let Err(error) = &result {
        failed_to_start(error, smoke);
    }
    result
}

/// Notes why Janus could not start, and tells the user where the details are.
fn failed_to_start(error: &eframe::Error, smoke: bool) {
    let error = error.to_string();
    let message = match crash::startup_failed(&error) {
        Ok(path) => tf!(
            "{}\n\n详情已保存到 {}",
            "{}\n\nThe details were saved to {}",
            error,
            path.display()
        ),
        Err(_) => error,
    };
    if !smoke {
        platform::dialogs::alert(t!("Janus 无法启动", "Janus could not start"), &message);
    }
}
