use crate::{
    domain::terminal::{TerminalSnapshot, TerminalStatus},
    ui::{
        atoms::{self, Icon},
        content::{self, PreviewRequest},
    },
};
use eframe::egui;

pub(crate) fn visible(sessions: &[TerminalSnapshot]) -> impl Iterator<Item = &TerminalSnapshot> {
    sessions.iter().filter(|session| session.status.active())
}

pub(crate) fn show(
    ui: &mut egui::Ui,
    sessions: &[TerminalSnapshot],
    preview: &mut Option<PreviewRequest>,
) -> Option<String> {
    let mut stop = None;
    for session in visible(sessions) {
        ui.push_id(&session.session_id, |ui| {
            let open_id = ui.id().with("terminal-open");
            let mut open = ui.data(|d| d.get_temp::<bool>(open_id).unwrap_or(false));
            ui.horizontal(|ui| {
                let status = if session.status == TerminalStatus::Starting {
                    t!("启动中", "Starting")
                } else {
                    t!("运行中", "Running")
                };
                let label = tf!(
                    "终端 · {} · {status}",
                    "Terminal · {} · {status}",
                    session.session_id
                );
                if atoms::tag(ui, &label, open).clicked() {
                    open = !open;
                    ui.data_mut(|d| d.insert_temp(open_id, open));
                }
                if atoms::icon_button(ui, Icon::Stop, t!("停止进程", "Stop process"), 24., false)
                    .clicked()
                {
                    stop = Some(session.session_id.clone());
                }
            });
            if open {
                ui.indent("terminal-output", |ui| {
                    ui.add(egui::Label::new(&session.command).wrap());
                    ui.weak(tf!(
                        "工作目录：{}",
                        "Working directory: {}",
                        session.working_directory
                    ));
                    if !session.stdout.is_empty() {
                        content::code(ui, &session.stdout, "text", None, preview);
                    }
                    if !session.stderr.is_empty() {
                        ui.weak("stderr");
                        content::code(ui, &session.stderr, "text", None, preview);
                    }
                    if session.truncated {
                        ui.weak(t!(
                            "仅保留最近 64 KiB 输出",
                            "Showing only the latest 64 KiB of output"
                        ));
                    }
                });
            }
        });
    }
    stop
}

#[cfg(test)]
mod tests;
