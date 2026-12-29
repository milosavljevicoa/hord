//! The only definition of the keys. Input, the help and the hints all read it, so they cannot
//! disagree.

use std::fmt;

use crossterm::event::{KeyCode, KeyEvent};

use super::row_changes::RowAction;
use super::{Leaving, Panel, TextField, has_command_modifier, is_ctrl};

/// What a key asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Action {
    OpenHelp,
    CloseHelp,
    Quit,
    Reconnect,
    Cancel,
    Focus(Panel),
    Recall(RecallShortcut),
    Picker(PickerAction),
    Answer(Answer),
    /// Moves in the long text on top: the help, a review or the viewer.
    Scroll(Scroll),
    /// Ends typing in the text field that has the focus.
    Field(FieldAction),
    RecallList(RecallListAction),
    CellEditor(CellEditorAction),
    Viewer(ViewerAction),
    Tree(TreeAction),
    Editor(EditorAction),
    Completion(CompletionAction),
    Grid(GridAction),
}

/// What a key opens. Saving works only in the editor, the lists in every panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RecallShortcut {
    History,
    Favorites,
    SaveFavorite,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PickerAction {
    Next,
    Previous,
    Open,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Answer {
    Yes,
    /// The default of every question.
    No,
    ReviewChanges,
    DiscardChanges,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Scroll {
    LineDown,
    LineUp,
    HalfPageDown,
    HalfPageUp,
    PageDown,
    PageUp,
    Start,
    End,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FieldAction {
    Accept,
    Cancel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RecallListAction {
    Next,
    Previous,
    First,
    Last,
    Load,
    EditFilter,
    Delete,
    Close,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CellEditorAction {
    Save,
    Close,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ViewerAction {
    Close,
    EditCell,
    Search,
    NextMatch,
    PreviousMatch,
    EndSearch,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TreeAction {
    Next,
    Previous,
    Collapse,
    Expand,
    OpenTable,
    EditFilter,
    ClearFilter,
    Refresh,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EditorAction {
    RunStatement,
    RunSelection,
    RunWholeText,
    Suggest,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CompletionAction {
    Accept,
    Next,
    Previous,
    Close,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GridAction {
    Move(GridMove),
    ViewCell,
    Search,
    NextMatch,
    PreviousMatch,
    EndSearch,
    NextPage,
    PreviousPage,
    Sort,
    EditFilter,
    ShowStructure,
    NextStructureView,
    CountRows,
    ChangeRows(RowAction),
    CopyCell,
    CopyRows,
    SelectRows,
    StopSelecting,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GridMove {
    Left,
    Down,
    Up,
    Right,
    FirstRow,
    LastRow,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Key {
    Plain(KeyCode),
    Ctrl(char),
}

impl Key {
    fn matches(self, event: KeyEvent) -> bool {
        match self {
            Self::Plain(code) => event.code == code && !has_command_modifier(event),
            Self::Ctrl(character) => is_ctrl(event, character),
        }
    }
}

impl fmt::Display for Key {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Ctrl(' ') => formatter.write_str("Ctrl-Space"),
            Self::Ctrl(character) => write!(formatter, "Ctrl-{}", character.to_ascii_uppercase()),
            Self::Plain(KeyCode::PageUp) => formatter.write_str("PgUp"),
            Self::Plain(KeyCode::PageDown) => formatter.write_str("PgDn"),
            // The same on every platform, unlike the names that `KeyCode` gives.
            Self::Plain(KeyCode::Enter) => formatter.write_str("Enter"),
            Self::Plain(code) => write!(formatter, "{code}"),
        }
    }
}

/// Keys with one meaning.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Binding {
    keys: &'static [Key],
    /// `None` leaves the key to the text that the user types in, or to the Vim commands of the
    /// editor.
    action: Option<Action>,
    help: &'static str,
    /// The short text beside the first key. Neighbors with the same one share it.
    hint: Option<&'static str>,
}

impl Binding {
    const fn new(keys: &'static [Key], action: Option<Action>, help: &'static str) -> Self {
        assert!(!keys.is_empty() && !help.is_empty());
        Self {
            keys,
            action,
            help,
            hint: None,
        }
    }

    const fn hint(self, hint: &'static str) -> Self {
        Self {
            hint: Some(hint),
            ..self
        }
    }
}

const fn on(keys: &'static [Key], action: Action, help: &'static str) -> Binding {
    Binding::new(keys, Some(action), help)
}

const fn typed(keys: &'static [Key], help: &'static str) -> Binding {
    Binding::new(keys, None, help)
}

/// Bindings under one heading of the help.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Section {
    title: &'static str,
    bindings: &'static [Binding],
}

/// What a key means depends on where the user is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum KeyContext {
    Help {
        /// Then the prompt must stay, so the keys that leave it do not work.
        covers_prompt: bool,
    },
    Password,
    YesOrNo,
    DangerousScript,
    LeaveChanges {
        destination: Destination,
        can_commit: bool,
    },
    Review,
    Picker,
    /// No panel can do its work, because there is no connection.
    Offline,
    History,
    Favorites,
    ListFilter,
    FavoriteName,
    CellEditor,
    CellEditorTyping,
    Viewer {
        is_searching: bool,
    },
    Field(TextField),
    Tree,
    Completion,
    EditorNormal,
    /// Such as after `f`, which waits for another key.
    EditorCommand,
    EditorInsert,
    EditorVisual,
    EditorSearch,
    EmptyGrid,
    Structure,
    SelectingRows,
    PreviewRows {
        is_searching: bool,
        has_changes: bool,
    },
    ResultRows {
        is_searching: bool,
    },
}

/// Where the user goes from the pending changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Destination {
    Quit,
    Reconnect,
    OpenTable,
}

impl From<&Leaving> for Destination {
    fn from(leaving: &Leaving) -> Self {
        match leaving {
            Leaving::Quit => Self::Quit,
            Leaving::Reconnect => Self::Reconnect,
            Leaving::OpenTable(_) => Self::OpenTable,
        }
    }
}

/// A short reminder of a key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Hint {
    /// Such as `j/k`.
    pub keys: String,
    pub text: &'static str,
    /// Leads to all other keys, so it is the last one to give up its space.
    pub is_help: bool,
}

impl KeyContext {
    /// `None` if the key is text or means nothing here.
    pub fn action_of(self, key: KeyEvent) -> Option<Action> {
        self.bindings()
            .find(|binding| binding.keys.iter().any(|known| known.matches(key)))?
            .action
    }

    fn bindings(self) -> impl Iterator<Item = &'static Binding> {
        let sections = self.sections().into_iter();
        sections.flat_map(|section| section.bindings)
    }

    /// The keys that work here, the most useful ones first.
    fn sections(self) -> Vec<Section> {
        let in_panel = [PANELS, RECALL, QUIT, RECONNECT, CANCEL, HELP];
        let while_typing = [RECALL, CANCEL];
        match self {
            Self::Help {
                covers_prompt: true,
            } => vec![HELP_POPUP, SCROLLING],
            Self::Help {
                covers_prompt: false,
            } => vec![HELP_POPUP, SCROLLING, QUIT, RECONNECT, CANCEL],
            Self::Password => vec![PASSWORD, TEXT],
            Self::YesOrNo => vec![YES_OR_NO, HELP],
            Self::DangerousScript => vec![YES_OR_NO, SCROLLING_LINES, HELP],
            Self::LeaveChanges {
                destination,
                can_commit,
            } => vec![leaving_changes(destination, can_commit), HELP],
            Self::Review => vec![REVIEW, SCROLLING, HELP],
            Self::Picker => vec![PICKER, QUIT, HELP],
            Self::Offline => vec![QUIT, RECONNECT, CANCEL, HELP],
            Self::History => vec![RECALL_LIST, QUIT, RECONNECT, CANCEL, HELP],
            Self::Favorites => vec![RECALL_LIST, DELETE_FAVORITE, QUIT, RECONNECT, CANCEL, HELP],
            Self::ListFilter => vec![LIST_FILTER, TEXT, CANCEL],
            Self::FavoriteName => vec![FAVORITE_NAME, TEXT, CANCEL],
            Self::CellEditor => vec![SAVE_CELL, CLOSE_CELL_EDITOR, VIM, CANCEL, HELP],
            Self::CellEditorTyping => vec![SAVE_CELL, LEAVE_MODE, CANCEL],
            Self::Viewer { is_searching } => {
                // `Esc` ends the search first.
                let first = match is_searching {
                    true => VIEWER_MATCHES,
                    false => CLOSE_VIEWER,
                };
                vec![first, VIEWER, SCROLLING, QUIT, RECONNECT, CANCEL, HELP]
            }
            // The history and the favorites do not open over the viewer.
            Self::Field(field @ TextField::ViewerSearch) => vec![field_keys(field), TEXT, CANCEL],
            Self::Field(field) => {
                let mut sections = vec![field_keys(field), TEXT];
                sections.extend(while_typing);
                sections
            }
            Self::Tree => [&[TREE][..], &in_panel].concat(),
            Self::Completion => [&[COMPLETION, TYPING_SQL][..], &while_typing].concat(),
            Self::EditorNormal => [
                &[RUN_STATEMENT, RUN_WHOLE_TEXT, VIM, SAVE_FAVORITE][..],
                &in_panel,
            ]
            .concat(),
            Self::EditorCommand | Self::EditorSearch => {
                [&[RUN_WHOLE_TEXT, SAVE_FAVORITE][..], &while_typing].concat()
            }
            Self::EditorInsert => {
                [&[TYPING_SQL, LEAVE_MODE, SAVE_FAVORITE][..], &while_typing].concat()
            }
            Self::EditorVisual => [
                &[SELECTION, LEAVE_MODE, RUN_WHOLE_TEXT, SAVE_FAVORITE][..],
                &while_typing,
            ]
            .concat(),
            Self::EmptyGrid => in_panel.to_vec(),
            Self::Structure => [&[STRUCTURE, MOVING][..], &in_panel].concat(),
            Self::SelectingRows => [&[SELECTED_ROWS, MOVING][..], &in_panel].concat(),
            Self::PreviewRows {
                is_searching,
                has_changes,
            } => {
                let browsing: &[_] = match is_searching {
                    true => &[MATCHES, ROWS, PREVIEW],
                    false => &[PAGES, PREVIEW, ROWS],
                };
                let sections = match has_changes {
                    true => [&[CHANGES][..], browsing].concat(),
                    false => [browsing, &[CHANGES]].concat(),
                };
                [&sections[..], &[MOVING, COPYING], &in_panel].concat()
            }
            Self::ResultRows { is_searching } => {
                let browsing: &[_] = match is_searching {
                    true => &[MATCHES, ROWS],
                    false => &[ROWS],
                };
                [browsing, &[COPYING, MOVING, RESULT_CHANGES], &in_panel].concat()
            }
        }
    }

    /// The keys that work here and, while the user does not type, those of the text fields and
    /// modes that this place leads to. They cannot show their own help, because `?` is text there.
    fn help_sections(self) -> Vec<Section> {
        let nearby = match self {
            Self::Tree => vec![field_keys(TextField::TreeFilter), TEXT],
            Self::EditorNormal => vec![TYPING_SQL, COMPLETION, SELECTION, LEAVE_MODE],
            Self::CellEditor => vec![LEAVE_MODE],
            Self::History | Self::Favorites => vec![LIST_FILTER, TEXT],
            Self::Viewer { .. } => vec![field_keys(TextField::ViewerSearch), TEXT],
            Self::EmptyGrid => vec![ROWS, MOVING, PAGES, PREVIEW, CHANGES, COPYING],
            Self::PreviewRows { .. } => vec![
                field_keys(TextField::RowFilter),
                field_keys(TextField::Search),
                SELECTED_ROWS,
                TEXT,
            ],
            Self::ResultRows { .. } => vec![field_keys(TextField::Search), SELECTED_ROWS, TEXT],
            _ => Vec::new(),
        };
        let (general, own): (Vec<_>, Vec<_>) = self
            .sections()
            .into_iter()
            .partition(|section| section.title == GENERAL);
        [own, nearby, general].concat()
    }

    /// One line for each key. Sections with the same title stand together.
    pub fn help_text(self) -> String {
        let sections = self.help_sections();
        let width = sections
            .iter()
            .flat_map(|section| section.bindings)
            .map(|binding| key_names(binding.keys).chars().count())
            .max()
            .unwrap_or(0);
        let mut text = String::new();
        for (index, Section { title, .. }) in sections.iter().enumerate() {
            let has_title = |section: &&Section| section.title == *title;
            if sections[..index].iter().any(|section| has_title(&section)) {
                continue;
            }
            text += &format!("{title}\n");
            for section in sections.iter().filter(has_title) {
                for Binding { keys, help, .. } in section.bindings {
                    text += &format!("  {:<width$}  {help}\n", key_names(keys));
                }
            }
            text += "\n";
        }
        text.truncate(text.trim_end().len());
        text
    }

    /// `urgent` is what the user probably needs now. It comes first, and without it there are no
    /// hints about cancelling and reconnecting, which would then do nothing.
    pub fn hints(self, urgent: Option<Action>) -> Vec<Hint> {
        let is_urgent = |binding: &&Binding| urgent.is_some() && binding.action == urgent;
        let is_shown = |binding: &&Binding| {
            !matches!(binding.action, Some(Action::Cancel | Action::Reconnect))
                && !is_urgent(binding)
        };
        let ordered = self
            .bindings()
            .filter(is_urgent)
            .chain(self.bindings().filter(is_shown));
        let mut hints: Vec<Hint> = Vec::new();
        for binding in ordered {
            let Some(text) = binding.hint else {
                continue;
            };
            let key = binding.keys[0].to_string();
            match hints.last_mut() {
                Some(last) if last.text == text => last.keys += &format!("/{key}"),
                _ => hints.push(Hint {
                    keys: key,
                    text,
                    is_help: binding.action == Some(Action::OpenHelp),
                }),
            }
        }
        hints
    }

    /// Whether the keys go to a panel and not to a text or a popup.
    pub fn is_panel(self) -> bool {
        matches!(
            self,
            Self::Tree
                | Self::EditorNormal
                | Self::EmptyGrid
                | Self::Structure
                | Self::SelectingRows
                | Self::PreviewRows { .. }
                | Self::ResultRows { .. }
        )
    }
}

fn key_names(keys: &[Key]) -> String {
    let names: Vec<_> = keys.iter().map(Key::to_string).collect();
    names.join("/")
}

fn field_keys(field: TextField) -> Section {
    match field {
        TextField::TreeFilter => TREE_FILTER,
        TextField::RowFilter => ROW_FILTER,
        TextField::Search | TextField::ViewerSearch => SEARCH,
    }
}

fn leaving_changes(destination: Destination, can_commit: bool) -> Section {
    let bindings: &'static [Binding] = match destination {
        Destination::Quit if !can_commit => QUIT_WITH_CHANGES.split_at(1).1,
        Destination::Quit => QUIT_WITH_CHANGES,
        Destination::Reconnect => RECONNECT_WITH_CHANGES,
        Destination::OpenTable => OPEN_TABLE_WITH_CHANGES,
    };
    Section {
        title: "Pending changes",
        bindings,
    }
}

const ENTER: Key = Key::Plain(KeyCode::Enter);
const ESC: Key = Key::Plain(KeyCode::Esc);
const TAB: Key = Key::Plain(KeyCode::Tab);
const LEFT: Key = Key::Plain(KeyCode::Left);
const RIGHT: Key = Key::Plain(KeyCode::Right);
const UP: Key = Key::Plain(KeyCode::Up);
const DOWN: Key = Key::Plain(KeyCode::Down);
const HOME: Key = Key::Plain(KeyCode::Home);
const END: Key = Key::Plain(KeyCode::End);
const PAGE_UP: Key = Key::Plain(KeyCode::PageUp);
const PAGE_DOWN: Key = Key::Plain(KeyCode::PageDown);
const F5: Key = Key::Plain(KeyCode::F(5));

const fn char(character: char) -> Key {
    Key::Plain(KeyCode::Char(character))
}

const GENERAL: &str = "General";

const HELP: Section = Section {
    title: GENERAL,
    bindings: &[on(&[char('?')], Action::OpenHelp, "show these keys").hint("help")],
};

const QUIT: Section = Section {
    title: GENERAL,
    bindings: &[on(&[char('q')], Action::Quit, "quit").hint("quit")],
};

const RECONNECT: Section = Section {
    title: GENERAL,
    bindings: &[on(
        &[char('R')],
        Action::Reconnect,
        "reconnect after a lost connection",
    )
    .hint("reconnect")],
};

const CANCEL: Section = Section {
    title: GENERAL,
    bindings: &[on(
        &[Key::Ctrl('c')],
        Action::Cancel,
        "cancel connecting, a running query, a commit or loading",
    )
    .hint("cancel")],
};

const PANELS: Section = Section {
    title: GENERAL,
    bindings: &[
        on(&[char('1')], Action::Focus(Panel::Tree), "go to the tree").hint("panels"),
        on(
            &[char('2')],
            Action::Focus(Panel::Editor),
            "go to the SQL editor",
        )
        .hint("panels"),
        on(&[char('3')], Action::Focus(Panel::Grid), "go to the grid").hint("panels"),
    ],
};

const RECALL: Section = Section {
    title: GENERAL,
    bindings: &[
        on(
            &[Key::Ctrl('o')],
            Action::Recall(RecallShortcut::History),
            "open the history",
        )
        .hint("history"),
        on(
            &[Key::Ctrl('f')],
            Action::Recall(RecallShortcut::Favorites),
            "open the favorites",
        )
        .hint("favorites"),
    ],
};

const HELP_POPUP: Section = Section {
    title: "Help",
    bindings: &[on(&[ESC, char('?')], Action::CloseHelp, "close the help").hint("close")],
};

const SCROLLING_LINES: Section = Section {
    title: "Long text",
    bindings: &[
        on(
            &[char('j'), DOWN],
            Action::Scroll(Scroll::LineDown),
            "scroll down",
        )
        .hint("scroll"),
        on(
            &[char('k'), UP],
            Action::Scroll(Scroll::LineUp),
            "scroll up",
        )
        .hint("scroll"),
    ],
};

const SCROLLING: Section = Section {
    title: "Long text",
    bindings: &[
        on(
            &[char('j'), DOWN],
            Action::Scroll(Scroll::LineDown),
            "scroll down",
        )
        .hint("scroll"),
        on(
            &[char('k'), UP],
            Action::Scroll(Scroll::LineUp),
            "scroll up",
        )
        .hint("scroll"),
        on(
            &[Key::Ctrl('d')],
            Action::Scroll(Scroll::HalfPageDown),
            "half a page down",
        ),
        on(
            &[Key::Ctrl('u')],
            Action::Scroll(Scroll::HalfPageUp),
            "half a page up",
        ),
        on(
            &[PAGE_DOWN, char(' ')],
            Action::Scroll(Scroll::PageDown),
            "next page",
        )
        .hint("page"),
        on(&[PAGE_UP], Action::Scroll(Scroll::PageUp), "previous page").hint("page"),
        on(
            &[char('g'), HOME],
            Action::Scroll(Scroll::Start),
            "go to the start",
        )
        .hint("start/end"),
        on(
            &[char('G'), END],
            Action::Scroll(Scroll::End),
            "go to the end",
        )
        .hint("start/end"),
    ],
};

const TEXT: Section = Section {
    title: "In a line of text",
    bindings: &[
        typed(&[LEFT, RIGHT, HOME, END], "move the cursor"),
        typed(&[Key::Ctrl('u')], "remove the whole text"),
    ],
};

const PASSWORD: Section = Section {
    title: "Password",
    bindings: &[
        on(&[ENTER], Action::Field(FieldAction::Accept), "connect").hint("connect"),
        on(
            &[ESC, Key::Ctrl('c')],
            Action::Field(FieldAction::Cancel),
            "do not connect",
        )
        .hint("cancel"),
    ],
};

const YES_OR_NO: Section = Section {
    title: "Question",
    bindings: &[
        on(&[char('y')], Action::Answer(Answer::Yes), "yes").hint("yes"),
        on(
            &[char('n'), ENTER, ESC, Key::Ctrl('c')],
            Action::Answer(Answer::No),
            "no",
        )
        .hint("no (default)"),
    ],
};

const REVIEW_KEY: &[Key] = &[char('c')];
const DISCARD_KEY: &[Key] = &[char('d')];
const STAY_KEYS: &[Key] = &[ESC, ENTER, Key::Ctrl('c')];

const fn leaving_keys(review: &'static str, discard: &'static str) -> [Binding; 3] {
    [
        on(REVIEW_KEY, Action::Answer(Answer::ReviewChanges), review).hint(review),
        on(DISCARD_KEY, Action::Answer(Answer::DiscardChanges), discard).hint(discard),
        on(
            STAY_KEYS,
            Action::Answer(Answer::No),
            "stay, and keep the changes",
        )
        .hint("stay (default)"),
    ]
}

const QUIT_WITH_CHANGES: &[Binding] = &leaving_keys("review and commit", "discard and quit");
const OPEN_TABLE_WITH_CHANGES: &[Binding] = &leaving_keys("review and commit", "discard and open");
const RECONNECT_WITH_CHANGES: &[Binding] =
    &leaving_keys("reconnect and review them", "discard and reconnect");

const REVIEW: Section = Section {
    title: "Review",
    bindings: &[
        on(
            &[char('y')],
            Action::Answer(Answer::Yes),
            "commit the changes",
        )
        .hint("commit"),
        on(
            &[ESC, Key::Ctrl('c')],
            Action::Answer(Answer::No),
            "go back without a commit",
        )
        .hint("back"),
    ],
};

const PICKER: Section = Section {
    title: "Connections",
    bindings: &[
        on(
            &[char('j'), DOWN],
            Action::Picker(PickerAction::Next),
            "next connection",
        )
        .hint("move"),
        on(
            &[char('k'), UP],
            Action::Picker(PickerAction::Previous),
            "previous connection",
        )
        .hint("move"),
        on(&[ENTER], Action::Picker(PickerAction::Open), "connect").hint("open"),
    ],
};

const RECALL_LIST: Section = Section {
    title: "List",
    bindings: &[
        on(
            &[ENTER],
            Action::RecallList(RecallListAction::Load),
            "load the SQL into the editor",
        )
        .hint("load"),
        on(
            &[char('/')],
            Action::RecallList(RecallListAction::EditFilter),
            "search",
        )
        .hint("search"),
        on(
            &[char('j'), DOWN],
            Action::RecallList(RecallListAction::Next),
            "next entry",
        )
        .hint("move"),
        on(
            &[char('k'), UP],
            Action::RecallList(RecallListAction::Previous),
            "previous entry",
        )
        .hint("move"),
        on(
            &[char('g'), HOME],
            Action::RecallList(RecallListAction::First),
            "first entry",
        ),
        on(
            &[char('G'), END],
            Action::RecallList(RecallListAction::Last),
            "last entry",
        ),
        on(
            &[ESC],
            Action::RecallList(RecallListAction::Close),
            "close the list",
        )
        .hint("close"),
    ],
};

const DELETE_FAVORITE: Section = Section {
    title: "List",
    bindings: &[on(
        &[char('d')],
        Action::RecallList(RecallListAction::Delete),
        "delete the favorite",
    )
    .hint("delete")],
};

const LIST_FILTER: Section = Section {
    title: "While searching the list",
    bindings: &[
        on(
            &[ENTER],
            Action::Field(FieldAction::Accept),
            "keep the search and return to the list",
        )
        .hint("keep"),
        on(
            &[ESC],
            Action::Field(FieldAction::Cancel),
            "show every entry",
        )
        .hint("clear"),
    ],
};

const FAVORITE_NAME: Section = Section {
    title: "Name of the favorite",
    bindings: &[
        on(&[ENTER], Action::Field(FieldAction::Accept), "save").hint("save"),
        on(&[ESC], Action::Field(FieldAction::Cancel), "do not save").hint("cancel"),
    ],
};

const SAVE_CELL: Section = Section {
    title: "Cell editor",
    bindings: &[on(
        &[Key::Ctrl('s')],
        Action::CellEditor(CellEditorAction::Save),
        "keep the new value as a pending change",
    )
    .hint("save")],
};

const CLOSE_CELL_EDITOR: Section = Section {
    title: "Cell editor",
    bindings: &[on(
        &[ESC],
        Action::CellEditor(CellEditorAction::Close),
        "close without a change",
    )
    .hint("cancel")],
};

const CLOSE_VIEWER: Section = Section {
    title: "Cell viewer",
    bindings: &[on(
        &[ESC],
        Action::Viewer(ViewerAction::Close),
        "close the viewer",
    )
    .hint("close")],
};

const VIEWER: Section = Section {
    title: "Cell viewer",
    bindings: &[
        on(
            &[char('/')],
            Action::Viewer(ViewerAction::Search),
            "search the value",
        )
        .hint("search"),
        on(
            &[char('e')],
            Action::Viewer(ViewerAction::EditCell),
            "edit the cell (only in a table)",
        )
        .hint("edit"),
    ],
};

const VIEWER_MATCHES: Section = Section {
    title: "Search",
    bindings: &[
        on(
            &[char('n')],
            Action::Viewer(ViewerAction::NextMatch),
            "next match",
        )
        .hint("next/previous match"),
        on(
            &[char('N')],
            Action::Viewer(ViewerAction::PreviousMatch),
            "previous match",
        )
        .hint("next/previous match"),
        on(
            &[ESC],
            Action::Viewer(ViewerAction::EndSearch),
            "end the search",
        )
        .hint("end search"),
    ],
};

const TREE: Section = Section {
    title: "Tree",
    bindings: &[
        on(
            &[ENTER],
            Action::Tree(TreeAction::OpenTable),
            "preview the rows of the table",
        )
        .hint("open"),
        on(
            &[char('/')],
            Action::Tree(TreeAction::EditFilter),
            "filter the tables",
        )
        .hint("filter"),
        on(
            &[ESC],
            Action::Tree(TreeAction::ClearFilter),
            "remove the filter",
        ),
        on(
            &[char('r')],
            Action::Tree(TreeAction::Refresh),
            "load the tables again",
        )
        .hint("refresh"),
        on(
            &[char('j'), DOWN],
            Action::Tree(TreeAction::Next),
            "next line",
        ),
        on(
            &[char('k'), UP],
            Action::Tree(TreeAction::Previous),
            "previous line",
        ),
        on(
            &[char('h'), LEFT],
            Action::Tree(TreeAction::Collapse),
            "collapse, or go to the parent",
        ),
        on(
            &[char('l'), RIGHT],
            Action::Tree(TreeAction::Expand),
            "expand",
        ),
    ],
};

const TREE_FILTER: Section = Section {
    title: "While filtering the tables",
    bindings: &[
        on(
            &[ENTER],
            Action::Field(FieldAction::Accept),
            "keep the filter and return to the tree",
        )
        .hint("keep"),
        on(
            &[ESC],
            Action::Field(FieldAction::Cancel),
            "remove the filter",
        )
        .hint("clear"),
    ],
};

const RUN_STATEMENT: Section = Section {
    title: "SQL editor",
    bindings: &[on(
        &[ENTER],
        Action::Editor(EditorAction::RunStatement),
        "run the statement under the cursor",
    )
    .hint("run")],
};

const RUN_WHOLE_TEXT: Section = Section {
    title: "SQL editor",
    bindings: &[on(
        &[F5],
        Action::Editor(EditorAction::RunWholeText),
        "run the whole text",
    )
    .hint("run all")],
};

const SAVE_FAVORITE: Section = Section {
    title: "SQL editor",
    bindings: &[on(
        &[Key::Ctrl('s')],
        Action::Recall(RecallShortcut::SaveFavorite),
        "save the selection or the whole text as a favorite",
    )
    .hint("save favorite")],
};

const VIM: Section = Section {
    title: "Vim commands, such as",
    bindings: &[
        typed(
            &[char('i'), char('a')],
            "insert text before or after the cursor",
        )
        .hint("insert"),
        typed(&[char('v'), char('V')], "select characters or lines").hint("select"),
        typed(&[char('y')], "copy, yy copies a line"),
        typed(&[char('d'), char('D')], "delete, dd deletes a line"),
        typed(&[char('p'), char('P')], "paste after or before the cursor"),
        typed(&[char('u'), Key::Ctrl('r')], "undo or redo"),
        typed(
            &[char('/')],
            "search, n and N go to the next and previous match",
        ),
    ],
};

const TYPING_SQL: Section = Section {
    title: "While typing SQL",
    bindings: &[
        on(
            &[Key::Ctrl(' ')],
            Action::Editor(EditorAction::Suggest),
            "suggest names and keywords",
        )
        .hint("suggest"),
        on(
            &[F5],
            Action::Editor(EditorAction::RunWholeText),
            "run the whole text",
        )
        .hint("run all"),
    ],
};

const LEAVE_MODE: Section = Section {
    title: "While typing or selecting text",
    bindings: &[
        typed(&[ESC], "return to normal mode, where keys are commands").hint("normal mode"),
    ],
};

const SELECTION: Section = Section {
    title: "While selecting SQL",
    bindings: &[
        on(
            &[ENTER],
            Action::Editor(EditorAction::RunSelection),
            "run the selection",
        )
        .hint("run selection"),
        typed(&[char('y')], "copy the selection").hint("copy"),
        typed(&[char('d')], "delete the selection").hint("delete"),
    ],
};

const COMPLETION: Section = Section {
    title: "While suggestions are open",
    bindings: &[
        on(
            &[TAB, ENTER],
            Action::Completion(CompletionAction::Accept),
            "write the suggestion",
        )
        .hint("accept"),
        on(
            &[DOWN, Key::Ctrl('n')],
            Action::Completion(CompletionAction::Next),
            "next suggestion",
        )
        .hint("move"),
        on(
            &[UP, Key::Ctrl('p')],
            Action::Completion(CompletionAction::Previous),
            "previous suggestion",
        )
        .hint("move"),
        on(
            &[ESC],
            Action::Completion(CompletionAction::Close),
            "close the suggestions",
        )
        .hint("close"),
    ],
};

const MOVING: Section = Section {
    title: "Grid",
    bindings: &[
        on(
            &[char('h'), LEFT],
            Action::Grid(GridAction::Move(GridMove::Left)),
            "one column to the left",
        ),
        on(
            &[char('j'), DOWN],
            Action::Grid(GridAction::Move(GridMove::Down)),
            "next row",
        ),
        on(
            &[char('k'), UP],
            Action::Grid(GridAction::Move(GridMove::Up)),
            "previous row",
        ),
        on(
            &[char('l'), RIGHT],
            Action::Grid(GridAction::Move(GridMove::Right)),
            "one column to the right",
        ),
        on(
            &[char('g')],
            Action::Grid(GridAction::Move(GridMove::FirstRow)),
            "first loaded row",
        ),
        on(
            &[char('G')],
            Action::Grid(GridAction::Move(GridMove::LastRow)),
            "last loaded row",
        ),
    ],
};

const ROWS: Section = Section {
    title: "Grid",
    bindings: &[
        on(
            &[char('/')],
            Action::Grid(GridAction::Search),
            "search the loaded rows",
        )
        .hint("search"),
        on(
            &[ENTER],
            Action::Grid(GridAction::ViewCell),
            "show the whole value of the cell",
        )
        .hint("view"),
    ],
};

const PAGES: Section = Section {
    title: "Table",
    bindings: &[
        on(
            &[char('n')],
            Action::Grid(GridAction::NextPage),
            "next page",
        )
        .hint("page"),
        on(
            &[char('p')],
            Action::Grid(GridAction::PreviousPage),
            "previous page",
        )
        .hint("page"),
    ],
};

const PREVIEW: Section = Section {
    title: "Table",
    bindings: &[
        on(
            &[char('s')],
            Action::Grid(GridAction::Sort),
            "sort by the column: up, down, not",
        )
        .hint("sort"),
        on(
            &[char('f')],
            Action::Grid(GridAction::EditFilter),
            "filter the rows with an SQL condition",
        )
        .hint("filter"),
        on(
            &[char('t')],
            Action::Grid(GridAction::ShowStructure),
            "show the structure of the table",
        )
        .hint("structure"),
        on(
            &[char('c')],
            Action::Grid(GridAction::CountRows),
            "count the rows exactly",
        )
        .hint("count"),
    ],
};

const MATCHES: Section = Section {
    title: "Search",
    bindings: &[
        on(
            &[char('n')],
            Action::Grid(GridAction::NextMatch),
            "next match",
        )
        .hint("next/previous match"),
        on(
            &[char('N')],
            Action::Grid(GridAction::PreviousMatch),
            "previous match",
        )
        .hint("next/previous match"),
        on(
            &[ESC],
            Action::Grid(GridAction::EndSearch),
            "end the search",
        )
        .hint("end search"),
    ],
};

const CHANGES: Section = Section {
    title: "Changing rows",
    bindings: &[
        on(
            &[char('w')],
            Action::Grid(GridAction::ChangeRows(RowAction::Review)),
            "review and commit the changes",
        )
        .hint("review and commit"),
        on(
            &[char('u')],
            Action::Grid(GridAction::ChangeRows(RowAction::Undo)),
            "undo the last change",
        )
        .hint("undo"),
        on(
            &[char('e')],
            Action::Grid(GridAction::ChangeRows(RowAction::EditCell)),
            "edit the cell",
        )
        .hint("edit"),
        on(
            &[char('o')],
            Action::Grid(GridAction::ChangeRows(RowAction::InsertRow)),
            "insert a row",
        )
        .hint("insert"),
        on(
            &[char('D')],
            Action::Grid(GridAction::ChangeRows(RowAction::DuplicateRow)),
            "duplicate the row",
        )
        .hint("duplicate"),
        on(
            &[char('d')],
            Action::Grid(GridAction::ChangeRows(RowAction::DeleteRow)),
            "delete the row",
        )
        .hint("delete"),
        on(
            &[char('x')],
            Action::Grid(GridAction::ChangeRows(RowAction::SetNull)),
            "set the cell to NULL",
        )
        .hint("NULL"),
    ],
};

const RESULT_CHANGES: Section = Section {
    title: "Changing rows",
    bindings: &[
        on(
            &[char('w')],
            Action::Grid(GridAction::ChangeRows(RowAction::Review)),
            "review and commit the changes of a table",
        ),
        // The attempt tells the user what to do instead.
        on(
            &[
                char('e'),
                char('o'),
                char('D'),
                char('d'),
                char('x'),
                char('u'),
            ],
            Action::Grid(GridAction::ChangeRows(RowAction::EditCell)),
            "not here, only in a table that you open from the tree",
        ),
    ],
};

const COPYING: Section = Section {
    title: "Copying",
    bindings: &[
        on(
            &[char('y')],
            Action::Grid(GridAction::CopyCell),
            "copy the cell",
        )
        .hint("copy"),
        on(
            &[char('Y')],
            Action::Grid(GridAction::CopyRows),
            "copy the row",
        )
        .hint("copy"),
        on(
            &[char('V')],
            Action::Grid(GridAction::SelectRows),
            "select rows",
        )
        .hint("select rows"),
    ],
};

const SELECTED_ROWS: Section = Section {
    title: "While selecting rows",
    bindings: &[
        on(
            &[char('y'), char('Y')],
            Action::Grid(GridAction::CopyRows),
            "copy the selected rows",
        )
        .hint("copy them"),
        on(
            &[ESC, char('V')],
            Action::Grid(GridAction::StopSelecting),
            "select no rows",
        )
        .hint("cancel"),
    ],
};

const STRUCTURE: Section = Section {
    title: "Structure of the table",
    bindings: &[
        on(
            &[char('t')],
            Action::Grid(GridAction::NextStructureView),
            "columns, constraints, foreign keys, indexes, then the rows again",
        )
        .hint("next view"),
        on(
            &[ENTER],
            Action::Grid(GridAction::ViewCell),
            "show the whole value of the cell",
        )
        .hint("view"),
    ],
};

const ROW_FILTER: Section = Section {
    title: "While typing a filter",
    bindings: &[
        on(
            &[ENTER],
            Action::Field(FieldAction::Accept),
            "apply the filter, an empty one shows every row",
        )
        .hint("apply (empty removes)"),
        on(
            &[ESC],
            Action::Field(FieldAction::Cancel),
            "keep the old filter",
        )
        .hint("cancel"),
    ],
};

const SEARCH: Section = Section {
    title: "While typing a search",
    bindings: &[
        on(
            &[ENTER],
            Action::Field(FieldAction::Accept),
            "go to the first match",
        )
        .hint("find"),
        on(&[ESC], Action::Field(FieldAction::Cancel), "end the search").hint("cancel"),
    ],
};

#[cfg(test)]
mod tests {
    use crossterm::event::KeyModifiers;

    use super::*;

    fn every_context() -> Vec<KeyContext> {
        let mut contexts = vec![
            KeyContext::Password,
            KeyContext::YesOrNo,
            KeyContext::DangerousScript,
            KeyContext::Review,
            KeyContext::Picker,
            KeyContext::Offline,
            KeyContext::History,
            KeyContext::Favorites,
            KeyContext::ListFilter,
            KeyContext::FavoriteName,
            KeyContext::CellEditor,
            KeyContext::CellEditorTyping,
            KeyContext::Field(TextField::TreeFilter),
            KeyContext::Field(TextField::RowFilter),
            KeyContext::Field(TextField::Search),
            KeyContext::Field(TextField::ViewerSearch),
            KeyContext::Tree,
            KeyContext::Completion,
            KeyContext::EditorNormal,
            KeyContext::EditorCommand,
            KeyContext::EditorInsert,
            KeyContext::EditorVisual,
            KeyContext::EditorSearch,
            KeyContext::EmptyGrid,
            KeyContext::Structure,
            KeyContext::SelectingRows,
        ];
        let destinations = [
            Destination::Quit,
            Destination::Reconnect,
            Destination::OpenTable,
        ];
        for flag in [false, true] {
            contexts.push(KeyContext::Help {
                covers_prompt: flag,
            });
            contexts.push(KeyContext::Viewer { is_searching: flag });
            contexts.push(KeyContext::ResultRows { is_searching: flag });
            contexts.extend(destinations.map(|destination| KeyContext::LeaveChanges {
                destination,
                can_commit: flag,
            }));
            contexts.extend([false, true].map(|has_changes| KeyContext::PreviewRows {
                is_searching: flag,
                has_changes,
            }));
        }
        contexts
    }

    fn event(key: Key) -> KeyEvent {
        match key {
            Key::Plain(code) => KeyEvent::new(code, KeyModifiers::NONE),
            Key::Ctrl(character) => KeyEvent::new(KeyCode::Char(character), KeyModifiers::CONTROL),
        }
    }

    #[test]
    fn every_key_has_a_help_text() {
        for context in every_context() {
            let help = context.help_text();
            for binding in context.bindings() {
                assert!(!binding.help.trim().is_empty(), "{context:?}: {binding:?}");
                let is_shown = help.lines().any(|line| {
                    let keys = line.trim_start().strip_prefix(&key_names(binding.keys));
                    keys.is_some_and(|text| text.trim_start() == binding.help)
                });
                assert!(is_shown, "{context:?} does not show {binding:?}:\n{help}");
            }
        }
    }

    #[test]
    fn no_key_has_two_meanings() {
        for context in every_context() {
            let keys: Vec<_> = context
                .bindings()
                .flat_map(|binding| binding.keys)
                .collect();
            for (index, key) in keys.iter().enumerate() {
                assert!(!keys[..index].contains(key), "{context:?}: {key}");
            }
        }
    }

    #[test]
    fn every_place_without_text_offers_help_and_no_text_does() {
        let question_mark = event(char('?'));
        for context in every_context() {
            let is_text = matches!(
                context,
                KeyContext::Password
                    | KeyContext::ListFilter
                    | KeyContext::FavoriteName
                    | KeyContext::CellEditorTyping
                    | KeyContext::Field(_)
                    | KeyContext::Completion
                    | KeyContext::EditorCommand
                    | KeyContext::EditorInsert
                    | KeyContext::EditorVisual
                    | KeyContext::EditorSearch
            );
            let expected = match context {
                KeyContext::Help { .. } => Some(Action::CloseHelp),
                _ if is_text => None,
                _ => Some(Action::OpenHelp),
            };
            assert_eq!(context.action_of(question_mark), expected, "{context:?}");
        }
    }

    #[test]
    fn hints_group_neighbors_and_put_what_is_urgent_first() {
        let texts = |urgent| -> Vec<String> {
            let hints = KeyContext::History.hints(urgent).into_iter();
            hints
                .map(|hint| format!("{} {}", hint.keys, hint.text))
                .collect()
        };
        let usual = [
            "Enter load",
            "/ search",
            "j/k move",
            "Esc close",
            "q quit",
            "? help",
        ];
        assert_eq!(texts(None), usual);
        let while_running = [&["Ctrl-C cancel"][..], &usual].concat();
        assert_eq!(texts(Some(Action::Cancel)), while_running);
    }
}
