use super::input::TextInput;

/// A search in the loaded rows or in the viewer. It lasts until the user ends it, also when the
/// rows change.
#[derive(Debug, Default)]
pub(crate) struct Search {
    pub input: TextInput,
    pub state: SearchState,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum SearchState {
    #[default]
    Typing,
    /// `n` and `N` move between the matches.
    Browsing,
}
