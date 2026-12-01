use super::JanusApp;
use std::time::Instant;

impl JanusApp {
    pub(super) fn autosave_state(&mut self, context: &eframe::egui::Context) {
        if let Some(store) = &self.store {
            if let Err(error) = store.poll() {
                self.dirty = true;
                self.show_toast(format!("保存失败：{error}"), true);
            }
        }
        if self.dirty && self.last_save.elapsed() >= std::time::Duration::from_secs(1) {
            self.last_save = Instant::now();
            if let Some(store) = &self.store {
                if store.save_background(&self.state) {
                    self.dirty = false;
                }
            } else if let Err(error) = self.save_state() {
                self.show_toast(error, true);
            }
        }
        if self.store.as_ref().is_some_and(|store| store.is_saving()) {
            context.request_repaint_after(std::time::Duration::from_millis(50));
        }
    }

    pub(super) fn save_state(&mut self) -> Result<(), String> {
        if self.dirty {
            self.last_save = Instant::now();
            let Some(store) = &self.store else {
                self.dirty = false;
                return Err("本地存储不可用，本次修改仅在当前会话生效".into());
            };
            store
                .save(&self.state)
                .map_err(|error| format!("保存失败：{error}"))?;
            self.dirty = false;
        }
        Ok(())
    }
}
