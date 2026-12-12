use super::JanusApp;
use crate::workspace::Workspace;

impl JanusApp {
    pub(super) fn change_workspace(&mut self, path: Option<&std::path::Path>) {
        let Some(index) = self.current_index() else {
            return;
        };
        if self.active.contains_key(&self.state.chats[index].id) {
            self.show_toast(
                t!(
                    "回复进行中，结束后才能更换工作区",
                    "A reply is being written; the workspace can change once it ends"
                ),
                true,
            );
            return;
        }
        match path.map(Workspace::open).transpose() {
            Ok(workspace) => {
                let new_root = workspace.as_ref().map(|workspace| &workspace.root);
                if self.state.chats[index].workspace.as_ref() != new_root {
                    let id = self.state.chats[index].id;
                    self.questions.remove(&id);
                    if let Some(tools) = self.tool_sessions.remove(&id) {
                        tools.shutdown();
                    }
                }
                self.state.chats[index].set_workspace(workspace.map(|workspace| workspace.root));
                self.dirty = true;
                self.focus_current_input();
                if let Err(error) = self.save_state() {
                    self.show_toast(error, true);
                }
            }
            Err(error) => self.show_toast(error, true),
        }
    }

    pub(super) fn choose_workspace(&mut self) {
        let Some(index) = self.current_index() else {
            return;
        };
        match crate::platform::dialogs::choose_directory(
            self.state.chats[index].workspace.as_deref(),
        ) {
            Ok(Some(path)) => self.change_workspace(Some(&path)),
            Ok(None) => {}
            Err(error) => self.show_toast(error, true),
        }
    }
}
