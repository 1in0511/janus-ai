pub(crate) mod conversation;
pub(crate) mod settings;
pub(crate) mod welcome;

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(crate) enum Page {
    #[default]
    Chat,
    Settings,
}
