use crossterm::event::KeyEvent;
use ratatui::layout::Position;

use super::input::TextInput;
use super::keys::{FieldAction, KeyContext, RecallListAction};
use super::tree::Filter;
use crate::store::{Favorite, HistoryEntry, IfExists, StoreCommand, StoreError};
use crate::ui::scroll::ListView;

const EMPTY_NAME: &str = "A favorite needs a name.";

/// A popup that finds or saves queries. It takes the keys of the panels under it.
pub(crate) enum RecallPopup {
    History(EntryList<HistoryEntry>),
    Favorites(EntryList<Favorite>),
    SaveFavorite(FavoriteDraft),
}

/// What a key in a popup asks for.
pub(crate) enum RecallAction {
    Close,
    Load(String),
    AskToDelete(String),
    Store(StoreCommand),
}

impl RecallPopup {
    pub fn key_context(&self) -> KeyContext {
        match self {
            Self::History(EntryList { filter, .. }) | Self::Favorites(EntryList { filter, .. })
                if filter.is_editing =>
            {
                KeyContext::ListFilter
            }
            Self::History(_) => KeyContext::History,
            Self::Favorites(_) => KeyContext::Favorites,
            Self::SaveFavorite(_) => KeyContext::FavoriteName,
        }
    }

    pub fn perform(&mut self, action: RecallListAction) -> Option<RecallAction> {
        match self {
            Self::History(list) => list.perform(action),
            Self::Favorites(list) if action == RecallListAction::Delete => {
                let favorite = list.selected_entry()?;
                Some(RecallAction::AskToDelete(favorite.name.clone()))
            }
            Self::Favorites(list) => list.perform(action),
            Self::SaveFavorite(_) => None,
        }
    }

    pub fn finish_field(&mut self, action: FieldAction) -> Option<RecallAction> {
        match self {
            Self::History(list) => list.finish_filter(action),
            Self::Favorites(list) => list.finish_filter(action),
            Self::SaveFavorite(draft) => return draft.finish(action),
        }
        None
    }

    /// Does nothing if the user does not type a text.
    pub fn type_key(&mut self, key: KeyEvent) {
        match self {
            Self::History(list) => list.type_in_filter(key),
            Self::Favorites(list) => list.type_in_filter(key),
            Self::SaveFavorite(draft) => draft.type_key(key),
        }
    }

    pub fn click(&mut self, position: Position) {
        match self {
            Self::History(list) => list.click(position),
            Self::Favorites(list) => list.click(position),
            Self::SaveFavorite(_) => {}
        }
    }

    pub fn scroll_by(&mut self, lines: isize) {
        match self {
            Self::History(list) => list.scroll_by(lines),
            Self::Favorites(list) => list.scroll_by(lines),
            Self::SaveFavorite(_) => {}
        }
    }

    pub fn paste(&mut self, text: &str) {
        match self {
            Self::History(list) => list.paste(text),
            Self::Favorites(list) => list.paste(text),
            Self::SaveFavorite(draft) => draft.paste(text),
        }
    }
}

pub(crate) trait Entry {
    fn sql(&self) -> &str;

    /// Ignores case. `text` must be in lower case.
    fn contains(&self, text: &str) -> bool;
}

impl Entry for HistoryEntry {
    fn sql(&self) -> &str {
        &self.run.sql
    }

    fn contains(&self, text: &str) -> bool {
        self.run.sql.to_lowercase().contains(text)
    }
}

impl Entry for Favorite {
    fn sql(&self) -> &str {
        &self.sql
    }

    fn contains(&self, text: &str) -> bool {
        self.name.to_lowercase().contains(text) || self.sql.to_lowercase().contains(text)
    }
}

pub(crate) struct EntryList<T> {
    pub is_loading: bool,
    pub error: Option<String>,
    pub filter: Filter,
    entries: Vec<T>,
    /// The indices of the entries that match the filter.
    matches: Vec<usize>,
    /// An index into `matches`.
    selected: usize,
    pub view: ListView,
}

impl<T: Entry> EntryList<T> {
    pub fn loading() -> Self {
        Self {
            is_loading: true,
            error: None,
            filter: Filter::default(),
            entries: Vec::new(),
            matches: Vec::new(),
            selected: 0,
            view: ListView::default(),
        }
    }

    pub fn loaded(&mut self, result: Result<Vec<T>, StoreError>) {
        self.is_loading = false;
        match result {
            Ok(entries) => self.entries = entries,
            Err(error) => self.error = Some(error.to_string()),
        }
        self.find_matches();
    }

    pub fn has_entries(&self) -> bool {
        !self.entries.is_empty()
    }

    pub fn match_count(&self) -> usize {
        self.matches.len()
    }

    pub fn selected(&self) -> usize {
        self.selected
    }

    pub fn matching_entries(&self) -> impl Iterator<Item = &T> {
        self.matches.iter().map(|&index| &self.entries[index])
    }

    fn selected_entry(&self) -> Option<&T> {
        self.matching_entries().nth(self.selected)
    }

    fn perform(&mut self, action: RecallListAction) -> Option<RecallAction> {
        self.error = None;
        match action {
            RecallListAction::Close => return Some(RecallAction::Close),
            RecallListAction::Load => {
                let sql = self.selected_entry()?.sql().to_owned();
                return Some(RecallAction::Load(sql));
            }
            RecallListAction::EditFilter => self.filter.is_editing = true,
            RecallListAction::Next => self.select(self.selected + 1),
            RecallListAction::Previous => self.select(self.selected.saturating_sub(1)),
            RecallListAction::First => self.select(0),
            RecallListAction::Last => self.select(usize::MAX),
            // Only favorites can be deleted, and the popup does that.
            RecallListAction::Delete => {}
        }
        None
    }

    fn finish_filter(&mut self, action: FieldAction) {
        match action {
            FieldAction::Accept => self.filter.is_editing = false,
            FieldAction::Cancel => {
                self.filter = Filter::default();
                self.filter_changed();
            }
        }
    }

    fn type_in_filter(&mut self, key: KeyEvent) {
        if self.filter.is_editing {
            self.filter.input.handle_key(key);
            self.filter_changed();
        }
    }

    fn paste(&mut self, text: &str) {
        if self.filter.is_editing {
            self.filter.input.paste(text);
            self.filter_changed();
        }
    }

    fn filter_changed(&mut self) {
        self.selected = 0;
        self.find_matches();
    }

    fn find_matches(&mut self) {
        let text = self.filter.input.text().to_lowercase();
        self.matches = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| entry.contains(&text))
            .map(|(index, _)| index)
            .collect();
        self.select(self.selected);
    }

    fn click(&mut self, position: Position) {
        if let Some(index) = self.view.item_at(position, self.matches.len()) {
            self.select(index);
        }
    }

    fn scroll_by(&mut self, lines: isize) {
        let count = self.matches.len();
        let index = self.view.scroll_by(lines, self.selected, count);
        self.select(index);
    }

    fn select(&mut self, index: usize) {
        self.selected = index.min(self.matches.len().saturating_sub(1));
    }
}

impl EntryList<Favorite> {
    pub fn deleted(&mut self, name: &str) {
        self.entries.retain(|favorite| favorite.name != name);
        self.find_matches();
    }
}

/// A query that waits for its name.
pub(crate) struct FavoriteDraft {
    pub name: TextInput,
    sql: String,
    pub state: DraftState,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum DraftState {
    Typing,
    /// Waits for the answer of the store.
    Saving,
    Refused(String),
}

impl FavoriteDraft {
    pub fn new(sql: String) -> Self {
        Self {
            name: TextInput::default(),
            sql,
            state: DraftState::Typing,
        }
    }

    pub fn save(&mut self, if_exists: IfExists) -> StoreCommand {
        self.state = DraftState::Saving;
        let favorite = Favorite {
            name: self.name.text().trim().to_owned(),
            sql: self.sql.clone(),
        };
        StoreCommand::SaveFavorite {
            favorite,
            if_exists,
        }
    }

    fn type_key(&mut self, key: KeyEvent) {
        if self.state != DraftState::Saving {
            self.state = DraftState::Typing;
            self.name.handle_key(key);
        }
    }

    fn finish(&mut self, action: FieldAction) -> Option<RecallAction> {
        if action == FieldAction::Cancel {
            return Some(RecallAction::Close);
        }
        if self.state == DraftState::Saving {
            return None;
        }
        if self.name.text().trim().is_empty() {
            self.state = DraftState::Refused(EMPTY_NAME.to_owned());
            return None;
        }
        Some(RecallAction::Store(self.save(IfExists::Refuse)))
    }

    fn paste(&mut self, text: &str) {
        if self.state != DraftState::Saving {
            self.state = DraftState::Typing;
            self.name.paste(text);
        }
    }
}
