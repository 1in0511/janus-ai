use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SendShortcut {
    #[default]
    Enter,
    CommandEnter,
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Expansion {
    #[default]
    Auto,
    Expanded,
    Collapsed,
}

/// The interface language; the system's by default.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Language {
    #[default]
    System,
    Chinese,
    English,
}

/// Light or dark colors; the system's by default.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Appearance {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Preferences {
    pub language: Language,
    pub appearance: Appearance,
    pub font_size: f32,
    pub code_font_size: f32,
    pub line_spacing: f32,
    pub send_shortcut: SendShortcut,
    pub input_max_height: f32,
    pub thinking: Expansion,
    pub tool_details_expanded: bool,
    pub follow_output: bool,
    /// Bounce the Dock icon or flash the taskbar when a reply finishes, or needs the
    /// user, while Janus is in the background.
    pub attention: bool,
    /// Read the web pages linked in a message to a chat without a workspace and send
    /// them along, so any model can use them.
    pub read_links: bool,
    /// Search the web for each message in a chat without a workspace, and send the
    /// results along.
    pub search_web: bool,
    /// Workspace chats only read: the tools that change files, run commands or call
    /// MCP servers are left out of their requests.
    pub read_only: bool,
    /// Ask GitHub for the latest release when Janus starts, and point out a newer one.
    pub check_updates: bool,
    /// The release the user chose not to be told about again: major, minor, patch.
    pub skipped_update: [u64; 3],
    /// The sidebar lists chats under the folder each works in, rather than by date.
    pub chats_by_folder: bool,
}
impl Default for Preferences {
    fn default() -> Self {
        Self {
            language: Language::System,
            appearance: Appearance::System,
            font_size: 15.,
            code_font_size: 13.,
            line_spacing: 1.65,
            send_shortcut: SendShortcut::Enter,
            input_max_height: 180.,
            thinking: Expansion::Auto,
            tool_details_expanded: false,
            follow_output: true,
            attention: true,
            read_links: true,
            search_web: false,
            read_only: false,
            check_updates: true,
            skipped_update: [0; 3],
            chats_by_folder: false,
        }
    }
}
impl Preferences {
    pub(crate) fn normalize(&mut self) {
        fn bounded(value: f32, default: f32, min: f32, max: f32) -> f32 {
            if value.is_finite() {
                value.clamp(min, max)
            } else {
                default
            }
        }
        self.font_size = bounded(self.font_size, 15., 12., 22.);
        self.code_font_size = bounded(self.code_font_size, 13., 10., 22.);
        self.line_spacing = bounded(self.line_spacing, 1.65, 1.2, 2.);
        self.input_max_height = bounded(self.input_max_height, 180., 80., 360.);
    }
}
