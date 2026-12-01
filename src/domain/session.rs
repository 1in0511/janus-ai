use super::{Chat, Settings};
use serde::{Deserialize, Serialize};

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct SavedState {
    pub settings: Settings,
    pub chats: Vec<Chat>,
    pub selected: Option<u64>,
    pub sidebar_open: bool,
}
