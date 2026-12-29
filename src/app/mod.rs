mod cell_editor;
mod changes;
mod completion;
mod copy;
mod editor;
pub mod event_loop;
mod input;
mod keys;
mod mouse;
mod preview;
mod query;
mod recall;
mod row_changes;
mod search;
mod structure;
mod tree;
mod workspace;

use std::collections::HashMap;
use std::time::Duration;

use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

use crate::config::ConnectionSpec;
use crate::db::{
    AttemptId, CommitError, DbCommand, DbError, DbEvent, Outcome, Password, RequestId, TableRef,
    TransactionStatus,
};
use crate::sql::safety::{self, Danger};
use crate::store::{IfExists, RunStatus, SaveOutcome, StatementRun, StoreCommand, StoreEvent};
use crate::ui::viewer::ViewerState;

pub(crate) use cell_editor::CellEditor;
pub(crate) use completion::{CompletionPopup, Suggestion, SuggestionKind};
pub use copy::{ClipboardCommand, ClipboardEvent};
pub(crate) use editor::Editor;
use editor::Script;
pub(crate) use input::TextInput;
pub(crate) use keys::Scroll;
pub(crate) use keys::{Action, Hint, KeyContext};
use keys::{Answer, FieldAction, PickerAction, RecallShortcut};
pub(crate) use preview::{LoadedPage, Preview};
pub(crate) use query::{Execution, ExecutionState, LoadingEnd, QueryResult};
use recall::RecallAction;
pub(crate) use recall::{DraftState, Entry, EntryList, FavoriteDraft, RecallPopup};
use row_changes::COMMIT_RUNNING;
pub(crate) use row_changes::{CommitReview, CommitState, change_count};
pub(crate) use search::{Search, SearchState};
pub(crate) use structure::{StructureContent, StructurePanel};
pub(crate) use tree::{Tree, TreeNode};
use workspace::Task;
pub(crate) use workspace::{GridContent, Panel, PanelAreas, TextField, Workspace};

const CANCELLED: &str = "Connecting was cancelled.";
const NOTHING_TO_SAVE: &str = "There is no SQL to save.";

#[derive(Debug)]
pub enum AppEvent {
    Terminal(Event),
    Db(DbEvent),
    Store(StoreEvent),
    Clipboard(ClipboardEvent),
    Tick,
}

/// The work that an event leads to.
#[derive(Debug, Default, PartialEq)]
pub struct Commands {
    pub db: Vec<DbCommand>,
    pub store: Vec<StoreCommand>,
    pub clipboard: Vec<ClipboardCommand>,
}

impl From<Vec<DbCommand>> for Commands {
    fn from(db: Vec<DbCommand>) -> Self {
        Self {
            db,
            ..Self::default()
        }
    }
}

impl Commands {
    fn extend(&mut self, more: Self) {
        self.db.extend(more.db);
        self.store.extend(more.store);
        self.clipboard.extend(more.clipboard);
    }
}

/// What the command line and the config file ask for.
#[derive(Debug, Default)]
pub struct Launch {
    /// Empty when the user opened a URL; there is no picker then.
    pub saved: Vec<ConnectionSpec>,
    pub open: Option<ConnectionSpec>,
    pub warning: Option<String>,
}

pub struct App {
    pub(crate) saved: Vec<ConnectionSpec>,
    pub(crate) selected: usize,
    pub(crate) screen: Screen,
    pub(crate) warning: Option<String>,
    pub(crate) question: Option<Question>,
    pub(crate) recall: Option<RecallPopup>,
    /// Covers everything else, and takes every key while it is there.
    pub(crate) help: Option<ViewerState>,
    /// What the current event leads to, until `update` returns it.
    store_commands: Vec<StoreCommand>,
    /// Typed passwords by connection URL. They live only in memory.
    passwords: HashMap<String, Password>,
    last_attempt: AttemptId,
    /// Continues with the review that the user asked for while the connection was lost.
    reviews_after_connecting: bool,
    should_quit: bool,
}

/// Asks before an action that can lose data. The default answer is No.
#[derive(Debug)]
pub(crate) enum Question {
    /// Loses the open transaction.
    Quit,
    /// Confirms that the open transaction is lost.
    Reconnect,
    RunDangerous(DangerousScript),
    /// The favorite to save is in the popup.
    OverwriteFavorite {
        name: String,
    },
    DeleteFavorite {
        name: String,
    },
    LeaveChanges(LeavingQuestion),
    /// Shows the SQL before it runs.
    ReviewChanges(Box<CommitReview>),
    /// Nobody would report whether the commit succeeded.
    QuitDuringCommit,
}

/// What the user wants to do although there are pending changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Leaving {
    Quit,
    Reconnect,
    OpenTable(TableRef),
}

#[derive(Debug)]
pub(crate) struct LeavingQuestion {
    pub leaving: Leaving,
    /// Such as `3 changes in public.users`.
    pub changes: String,
    /// Without a connection, nothing can be committed before the user quits.
    pub can_commit: bool,
}

/// A script that waits for the confirmation of the user.
#[derive(Debug)]
pub(crate) struct DangerousScript {
    script: Script,
    pub statements: Vec<DangerousStatement>,
    /// The first line that the prompt shows.
    pub scroll: u16,
}

#[derive(Debug)]
pub(crate) struct DangerousStatement {
    pub text: String,
    pub dangers: Vec<Danger>,
}

impl DangerousScript {
    /// Gives the script back if nothing in it is dangerous.
    fn check(script: Script) -> Result<Self, Script> {
        let statements: Vec<_> = script
            .statement_texts()
            .map(|text| DangerousStatement {
                text: text.to_owned(),
                dangers: safety::classify(text).dangers,
            })
            .filter(|statement| !statement.dangers.is_empty())
            .collect();
        if statements.is_empty() {
            return Err(script);
        }
        Ok(Self {
            script,
            statements,
            scroll: 0,
        })
    }
}

pub(crate) enum Screen {
    Picker { error: Option<DbError> },
    Connection(Connection),
}

/// One opened connection. The workspace outlives a lost link, so that its contents stay visible.
pub(crate) struct Connection {
    pub spec: ConnectionSpec,
    pub label: String,
    pub link: Link,
    pub workspace: Option<Box<Workspace>>,
}

pub(crate) enum Link {
    Connecting {
        ticks: u32,
    },
    AskingPassword {
        input: Password,
        error: Option<DbError>,
    },
    Up,
    Down(DbError),
}

impl App {
    pub fn new(launch: Launch) -> (Self, Vec<DbCommand>) {
        let mut app = Self {
            saved: launch.saved,
            selected: 0,
            screen: Screen::Picker { error: None },
            warning: launch.warning,
            question: None,
            recall: None,
            help: None,
            store_commands: Vec::new(),
            passwords: HashMap::new(),
            last_attempt: AttemptId::default(),
            reviews_after_connecting: false,
            should_quit: false,
        };
        let Some(spec) = launch.open else {
            return (app, Vec::new());
        };
        app.selected = app.saved.iter().position(|s| *s == spec).unwrap_or(0);
        let commands = app.open(spec);
        (app, commands)
    }

    pub fn should_quit(&self) -> bool {
        self.should_quit
    }

    /// Whether the screen changes with time and needs ticks.
    pub fn is_animating(&self) -> bool {
        match &self.screen {
            Screen::Picker { .. } => false,
            Screen::Connection(connection) => {
                matches!(connection.link, Link::Connecting { .. })
                    || connection
                        .workspace
                        .as_ref()
                        .is_some_and(|workspace| workspace.is_running_query())
            }
        }
    }

    /// Changes the state and returns the work to do. It does no input or output itself.
    pub fn update(&mut self, event: AppEvent) -> Commands {
        let db = self.handle_event(event);
        let workspace = self.workspace_mut();
        Commands {
            db,
            clipboard: workspace
                .map(Workspace::take_clipboard_commands)
                .unwrap_or_default(),
            store: std::mem::take(&mut self.store_commands),
        }
    }

    fn handle_event(&mut self, event: AppEvent) -> Vec<DbCommand> {
        match event {
            AppEvent::Terminal(Event::Key(key)) if key.kind != KeyEventKind::Release => {
                self.handle_key(key)
            }
            AppEvent::Terminal(Event::Paste(text)) => {
                self.paste(&text);
                Vec::new()
            }
            AppEvent::Terminal(Event::Mouse(event)) => self.handle_mouse(event),
            AppEvent::Terminal(_) => Vec::new(),
            AppEvent::Db(event) => self.handle_db_event(event),
            AppEvent::Store(event) => {
                self.handle_store_event(event);
                Vec::new()
            }
            AppEvent::Clipboard(event) => {
                if let Some(workspace) = self.workspace_mut() {
                    workspace.handle_clipboard_event(event);
                }
                Vec::new()
            }
            AppEvent::Tick => {
                self.handle_tick();
                Vec::new()
            }
        }
    }

    fn handle_tick(&mut self) {
        let Screen::Connection(connection) = &mut self.screen else {
            return;
        };
        if let Link::Connecting { ticks } = &mut connection.link {
            *ticks = ticks.saturating_add(1);
        }
        if let Some(workspace) = &mut connection.workspace {
            workspace.tick();
        }
    }

    fn paste(&mut self, text: &str) {
        if self.question.is_some() || self.help.is_some() {
            return;
        }
        let Screen::Connection(connection) = &mut self.screen else {
            return;
        };
        if let Link::AskingPassword { input, .. } = &mut connection.link {
            text.chars()
                .filter(|character| !character.is_control())
                .for_each(|character| input.push(character));
        } else if let Some(popup) = &mut self.recall {
            popup.paste(text);
        } else if let Some(workspace) = &mut connection.workspace {
            workspace.paste(text);
        }
    }

    /// Decides what the next key means.
    pub(crate) fn key_context(&self) -> KeyContext {
        if self.help.is_some() {
            let covers_prompt = self.is_asking_password() || self.question.is_some();
            return KeyContext::Help { covers_prompt };
        }
        self.key_context_below_help()
    }

    fn key_context_below_help(&self) -> KeyContext {
        if self.is_asking_password() {
            return KeyContext::Password;
        }
        if let Some(question) = &self.question {
            return question.key_context();
        }
        if let Some(popup) = &self.recall {
            return popup.key_context();
        }
        match &self.screen {
            Screen::Picker { .. } => KeyContext::Picker,
            Screen::Connection(connection) => connection
                .workspace
                .as_ref()
                .map_or(KeyContext::Offline, |workspace| workspace.key_context()),
        }
    }

    /// The hints for the status bar.
    pub(crate) fn hints(&self) -> Vec<Hint> {
        let context = self.key_context();
        let Screen::Connection(connection) = &self.screen else {
            return context.hints(None);
        };
        let context = if context.is_panel() && !matches!(connection.link, Link::Up) {
            KeyContext::Offline
        } else {
            context
        };
        context.hints(connection.urgent_action())
    }

    fn handle_key(&mut self, key: KeyEvent) -> Vec<DbCommand> {
        match self.key_context().action_of(key) {
            Some(action) => self.perform(action),
            None => {
                self.type_key(key);
                Vec::new()
            }
        }
    }

    /// Handles a key that is text, or a Vim command of an editor.
    fn type_key(&mut self, key: KeyEvent) {
        if self.help.is_some() {
            return;
        }
        if let Some(input) = self.password_input() {
            match key.code {
                KeyCode::Backspace => input.pop(),
                KeyCode::Char('u') if is_ctrl(key, 'u') => input.clear(),
                KeyCode::Char(character) if !has_command_modifier(key) => input.push(character),
                _ => {}
            }
        } else if self.question.is_some() {
            // Asks again after a key that is no answer.
        } else if let Some(popup) = &mut self.recall {
            self.warning = None;
            popup.type_key(key);
        } else {
            self.in_workspace(|workspace| {
                workspace.type_key(key);
                None
            });
        }
    }

    fn perform(&mut self, action: Action) -> Vec<DbCommand> {
        match action {
            Action::OpenHelp => {
                let text = self.key_context().help_text();
                self.help = Some(ViewerState::exact("Keys".to_owned(), text));
            }
            Action::CloseHelp => self.help = None,
            Action::Quit => {
                self.help = None;
                self.quit_or_ask();
            }
            Action::Reconnect if self.is_disconnected() => {
                self.help = None;
                match self.question_about_changes(Leaving::Reconnect) {
                    Some(question) => self.question = Some(question),
                    None => return self.reconnect_or_ask(),
                }
            }
            Action::Reconnect => {}
            Action::Cancel => return self.cancel(),
            Action::Recall(shortcut) => self.open_recall(shortcut),
            Action::Picker(action) => return self.perform_in_picker(action),
            Action::Answer(answer) => {
                if let Some(question) = self.question.take() {
                    return self.answer(question, answer);
                }
            }
            Action::Scroll(scroll) => self.scroll(scroll),
            Action::Field(action) if self.is_asking_password() => {
                return self.finish_password(action);
            }
            Action::Field(action) if self.recall.is_some() => {
                self.perform_in_recall(|popup| popup.finish_field(action));
            }
            Action::RecallList(action) => {
                self.perform_in_recall(|popup| popup.perform(action));
            }
            Action::Focus(panel) => {
                return self.in_workspace(|workspace| {
                    workspace.focus = panel;
                    None
                });
            }
            Action::Field(action) => {
                return self.in_workspace(|workspace| workspace.finish_field(action));
            }
            Action::CellEditor(action) => {
                return self.in_workspace(|workspace| {
                    workspace.perform_in_cell_editor(action);
                    None
                });
            }
            Action::Viewer(action) => {
                return self.in_workspace(|workspace| {
                    workspace.perform_in_viewer(action);
                    None
                });
            }
            Action::Tree(action) => {
                return self.in_workspace(|workspace| workspace.perform_in_tree(action));
            }
            Action::Editor(action) => {
                return self.in_workspace(|workspace| workspace.perform_in_editor(action));
            }
            Action::Completion(action) => {
                return self.in_workspace(|workspace| {
                    workspace.perform_in_completion(action);
                    None
                });
            }
            Action::Grid(action) => {
                return self.in_workspace(|workspace| workspace.perform_in_grid(action));
            }
        }
        Vec::new()
    }

    /// Ends the messages that answer the previous key, and starts the task that the work leads to.
    fn in_workspace(
        &mut self,
        work: impl FnOnce(&mut Workspace) -> Option<Task>,
    ) -> Vec<DbCommand> {
        let Some(workspace) = self.workspace_mut() else {
            return Vec::new();
        };
        workspace.notice = None;
        workspace.copied = None;
        let task = work(workspace);
        self.warning = None;
        task.map(|task| self.start_or_ask(task)).unwrap_or_default()
    }

    /// Does nothing while the link is down, because no reply would ever come.
    fn start_or_ask(&mut self, task: Task) -> Vec<DbCommand> {
        let Screen::Connection(Connection { link: Link::Up, .. }) = &self.screen else {
            return Vec::new();
        };
        match task {
            Task::Run(script) => self.run_or_ask(script),
            Task::ReviewChanges => {
                self.review_changes(None);
                Vec::new()
            }
            Task::OpenPreview(table) => self.open_table_or_ask(table),
            task => self.start(task),
        }
    }

    /// Scrolls the text on top.
    fn scroll(&mut self, scroll: Scroll) {
        if let Some(help) = &mut self.help {
            help.scroll(scroll);
        } else if let Some(question) = &mut self.question {
            question.scroll(scroll);
        } else if let Some(workspace) = self.workspace_mut()
            && let Some(viewer) = &mut workspace.viewer
        {
            viewer.scroll(scroll);
            workspace.notice = None;
        }
    }

    fn quit_or_ask(&mut self) {
        let is_committing = self
            .workspace_mut()
            .is_some_and(|workspace| workspace.is_committing());
        if is_committing {
            self.question = Some(Question::QuitDuringCommit);
        } else if let Some(question) = self.question_about_changes(Leaving::Quit) {
            self.question = Some(question);
        } else if self.has_open_transaction() && !self.is_disconnected() {
            self.question = Some(Question::Quit);
        } else {
            self.quit();
        }
    }

    fn reconnect_or_ask(&mut self) -> Vec<DbCommand> {
        if self.has_open_transaction() {
            self.question = Some(Question::Reconnect);
            return Vec::new();
        }
        self.connect()
    }

    fn open_table_or_ask(&mut self, table: TableRef) -> Vec<DbCommand> {
        let Some(workspace) = self.workspace_mut() else {
            return Vec::new();
        };
        let changes = workspace.pending_changes();
        if changes.is_none_or(|changes| changes.table == table) {
            return self.start(Task::OpenPreview(table));
        }
        if workspace.is_committing() {
            workspace.notice = Some(COMMIT_RUNNING.into());
        } else {
            self.question = self.question_about_changes(Leaving::OpenTable(table));
        }
        Vec::new()
    }

    /// `None` if there are no pending changes.
    fn question_about_changes(&self, leaving: Leaving) -> Option<Question> {
        let Screen::Connection(connection) = &self.screen else {
            return None;
        };
        let changes = connection.workspace.as_ref()?.pending_changes()?;
        Some(Question::LeaveChanges(LeavingQuestion {
            can_commit: leaving == Leaving::Reconnect || matches!(connection.link, Link::Up),
            changes: format!("{} in {}", change_count(changes.len()), changes.table),
            leaving,
        }))
    }

    /// Continues after the pending changes are committed or discarded.
    fn leave(&mut self, leaving: Leaving) -> Vec<DbCommand> {
        match leaving {
            Leaving::Quit => {
                self.quit_or_ask();
                Vec::new()
            }
            Leaving::Reconnect => self.reconnect_or_ask(),
            Leaving::OpenTable(table) => self.start(Task::OpenPreview(table)),
        }
    }

    fn review_changes(&mut self, leaving: Option<Leaving>) {
        let review = self
            .workspace_mut()
            .and_then(|workspace| workspace.review(leaving));
        self.question = review.map(|review| Question::ReviewChanges(Box::new(review)));
    }

    fn quit(&mut self) {
        self.record_interrupted(&Outcome::Cancelled);
        self.should_quit = true;
    }

    /// Records a statement whose end nobody will report.
    fn record_interrupted(&mut self, outcome: &Outcome) {
        if let Screen::Connection(connection) = &mut self.screen {
            let run = connection.interrupted_statement(outcome);
            self.store_commands.extend(run.map(StoreCommand::Record));
        }
    }

    fn workspace_mut(&mut self) -> Option<&mut Workspace> {
        match &mut self.screen {
            Screen::Connection(connection) => connection.workspace.as_deref_mut(),
            Screen::Picker { .. } => None,
        }
    }

    fn open_recall(&mut self, shortcut: RecallShortcut) {
        self.warning = None;
        let Some(workspace) = self.workspace_mut() else {
            return;
        };
        workspace.notice = None;
        workspace.completion = None;
        self.recall = match shortcut {
            RecallShortcut::History => {
                self.store_commands.push(StoreCommand::LoadHistory);
                Some(RecallPopup::History(EntryList::loading()))
            }
            RecallShortcut::Favorites => {
                self.store_commands.push(StoreCommand::LoadFavorites);
                Some(RecallPopup::Favorites(EntryList::loading()))
            }
            RecallShortcut::SaveFavorite => {
                let sql = workspace.editor.take_text_to_save();
                if sql.trim().is_empty() {
                    workspace.notice = Some(NOTHING_TO_SAVE.into());
                    return;
                }
                Some(RecallPopup::SaveFavorite(FavoriteDraft::new(sql)))
            }
        };
    }

    fn perform_in_recall(&mut self, work: impl FnOnce(&mut RecallPopup) -> Option<RecallAction>) {
        self.warning = None;
        let action = self.recall.as_mut().and_then(work);
        match action {
            Some(RecallAction::Close) => self.recall = None,
            Some(RecallAction::Load(sql)) => {
                self.recall = None;
                if let Some(workspace) = self.workspace_mut() {
                    workspace.load_into_editor(&sql);
                }
            }
            Some(RecallAction::AskToDelete(name)) => {
                self.question = Some(Question::DeleteFavorite { name });
            }
            Some(RecallAction::Store(command)) => self.store_commands.push(command),
            None => {}
        }
    }

    /// Answers to a popup that was closed in the meantime change nothing, but failures always show.
    fn handle_store_event(&mut self, event: StoreEvent) {
        match (event, &mut self.recall) {
            (StoreEvent::HistoryLoaded(result), Some(RecallPopup::History(list))) => {
                list.loaded(result);
            }
            (StoreEvent::FavoritesLoaded(result), Some(RecallPopup::Favorites(list))) => {
                list.loaded(result);
            }
            (StoreEvent::HistoryLoaded(_) | StoreEvent::FavoritesLoaded(_), _) => {}
            (StoreEvent::HistoryNotSaved(error), _) => {
                self.warning = Some(format!("The history was not saved: {error}"));
            }
            (StoreEvent::FavoriteSaved { name, result }, popup) => {
                let draft = match popup {
                    Some(RecallPopup::SaveFavorite(draft)) => Some(draft),
                    _ => None,
                };
                match (result, draft) {
                    (Ok(SaveOutcome::Saved), draft) => {
                        if draft.is_some() {
                            self.recall = None;
                        }
                        if let Some(workspace) = self.workspace_mut() {
                            workspace.notice =
                                Some(format!("Saved the favorite \"{name}\".").into());
                        }
                    }
                    (Ok(SaveOutcome::NameTaken), Some(draft)) => {
                        draft.state = DraftState::Typing;
                        self.question = Some(Question::OverwriteFavorite { name });
                    }
                    (Ok(SaveOutcome::NameTaken), None) => {}
                    (Err(error), Some(draft)) => {
                        draft.state = DraftState::Refused(error.to_string());
                    }
                    (Err(error), None) => self.warning = Some(error.to_string()),
                }
            }
            (StoreEvent::FavoriteDeleted { name, result }, popup) => match (result, popup) {
                (Ok(()), Some(RecallPopup::Favorites(list))) => list.deleted(&name),
                (Ok(()), _) => {}
                (Err(error), Some(RecallPopup::Favorites(list))) => {
                    list.error = Some(error.to_string());
                }
                (Err(error), _) => self.warning = Some(error.to_string()),
            },
        }
    }

    fn run_or_ask(&mut self, script: Script) -> Vec<DbCommand> {
        match DangerousScript::check(script) {
            Ok(dangerous) => {
                self.question = Some(Question::RunDangerous(dangerous));
                Vec::new()
            }
            Err(harmless) => self.start(Task::Run(harmless)),
        }
    }

    fn start(&mut self, task: Task) -> Vec<DbCommand> {
        match &mut self.screen {
            Screen::Connection(connection) => connection.start(task),
            Screen::Picker { .. } => Vec::new(),
        }
    }

    fn answer(&mut self, question: Question, answer: Answer) -> Vec<DbCommand> {
        match (question, answer) {
            (_, Answer::No) => Vec::new(),
            (Question::LeaveChanges(question), answer) => self.answer_leaving(question, answer),
            (question, Answer::Yes) => self.confirm(question),
            (question, Answer::ReviewChanges | Answer::DiscardChanges) => {
                self.question = Some(question);
                Vec::new()
            }
        }
    }

    fn answer_leaving(&mut self, question: LeavingQuestion, answer: Answer) -> Vec<DbCommand> {
        match answer {
            Answer::DiscardChanges => {
                if let Some(workspace) = self.workspace_mut() {
                    workspace.discard_changes();
                }
                self.leave(question.leaving)
            }
            Answer::ReviewChanges if question.leaving == Leaving::Reconnect => {
                self.reviews_after_connecting = true;
                self.reconnect_or_ask()
            }
            Answer::ReviewChanges => {
                self.review_changes(Some(question.leaving));
                Vec::new()
            }
            Answer::Yes | Answer::No => Vec::new(),
        }
    }

    fn confirm(&mut self, question: Question) -> Vec<DbCommand> {
        match question {
            Question::Quit | Question::QuitDuringCommit => self.quit(),
            Question::Reconnect => return self.connect(),
            Question::RunDangerous(dangerous) => {
                return self.start(Task::Run(dangerous.script));
            }
            Question::OverwriteFavorite { .. } => {
                if let Some(RecallPopup::SaveFavorite(draft)) = &mut self.recall {
                    self.store_commands.push(draft.save(IfExists::Replace));
                }
            }
            Question::DeleteFavorite { name } => {
                self.store_commands
                    .push(StoreCommand::DeleteFavorite { name });
            }
            Question::ReviewChanges(review) => {
                return self
                    .workspace_mut()
                    .map(|workspace| workspace.start_commit(*review))
                    .unwrap_or_default();
            }
            Question::LeaveChanges(_) => {}
        }
        Vec::new()
    }

    fn commit_finished(
        &mut self,
        request: RequestId,
        result: Result<u64, CommitError>,
    ) -> Vec<DbCommand> {
        self.question
            .take_if(|question| matches!(question, Question::QuitDuringCommit));
        let Some(workspace) = self.workspace_mut() else {
            return Vec::new();
        };
        let (mut commands, leaving) = workspace.commit_finished(request, result);
        if let Some(leaving) = leaving {
            commands.extend(self.leave(leaving));
        }
        commands
    }

    fn has_open_transaction(&self) -> bool {
        matches!(
            &self.screen,
            Screen::Connection(Connection { workspace: Some(workspace), .. })
                if workspace.transaction != TransactionStatus::None
        )
    }

    fn is_asking_password(&self) -> bool {
        matches!(
            &self.screen,
            Screen::Connection(Connection {
                link: Link::AskingPassword { .. },
                ..
            })
        )
    }

    fn is_disconnected(&self) -> bool {
        matches!(
            &self.screen,
            Screen::Connection(Connection {
                link: Link::Down(_),
                ..
            })
        )
    }

    fn perform_in_picker(&mut self, action: PickerAction) -> Vec<DbCommand> {
        match action {
            PickerAction::Next => {
                let last = self.saved.len().saturating_sub(1);
                self.selected = (self.selected + 1).min(last);
            }
            PickerAction::Previous => self.selected = self.selected.saturating_sub(1),
            PickerAction::Open => {
                if let Some(spec) = self.saved.get(self.selected).cloned() {
                    return self.open(spec);
                }
            }
        }
        Vec::new()
    }

    /// The typed password, while the prompt is there.
    fn password_input(&mut self) -> Option<&mut Password> {
        match &mut self.screen {
            Screen::Connection(Connection {
                link: Link::AskingPassword { input, .. },
                ..
            }) => Some(input),
            _ => None,
        }
    }

    fn finish_password(&mut self, action: FieldAction) -> Vec<DbCommand> {
        if action == FieldAction::Cancel {
            return self.cancel();
        }
        let Some(password) = self.password_input().map(std::mem::take) else {
            return Vec::new();
        };
        if let Screen::Connection(connection) = &self.screen {
            self.passwords.insert(connection.spec.url.clone(), password);
        }
        self.connect()
    }

    fn open(&mut self, spec: ConnectionSpec) -> Vec<DbCommand> {
        self.screen = Screen::Connection(Connection {
            label: spec.label(),
            spec,
            link: Link::Connecting { ticks: 0 },
            workspace: None,
        });
        self.connect()
    }

    fn connect(&mut self) -> Vec<DbCommand> {
        let Screen::Connection(connection) = &mut self.screen else {
            return Vec::new();
        };
        connection.link = Link::Connecting { ticks: 0 };
        if let Some(workspace) = &mut connection.workspace {
            workspace.transaction = TransactionStatus::None;
        }
        self.last_attempt = self.last_attempt.next();
        vec![DbCommand::Connect {
            attempt: self.last_attempt,
            spec: connection.spec.clone(),
            password: self.passwords.get(&connection.spec.url).cloned(),
        }]
    }

    fn cancel(&mut self) -> Vec<DbCommand> {
        let Screen::Connection(connection) = &mut self.screen else {
            return Vec::new();
        };
        match connection.link {
            Link::Connecting { .. } | Link::AskingPassword { .. } => {
                // The worker may already have finished this attempt, so its events must become stale.
                self.last_attempt = self.last_attempt.next();
                self.fail(DbError::new(CANCELLED));
                vec![DbCommand::CancelConnect]
            }
            Link::Up => connection
                .workspace
                .as_mut()
                .map(|workspace| workspace.cancel())
                .unwrap_or_default(),
            Link::Down(_) => Vec::new(),
        }
    }

    fn handle_db_event(&mut self, event: DbEvent) -> Vec<DbCommand> {
        if let DbEvent::ConnectionLost { attempt, error } = &event
            && *attempt == self.last_attempt
        {
            self.record_interrupted(&Outcome::Failed(error.clone()));
        }
        let Screen::Connection(connection) = &mut self.screen else {
            return Vec::new();
        };
        match event {
            DbEvent::Connected { attempt, .. }
            | DbEvent::PasswordRequired { attempt }
            | DbEvent::ConnectFailed { attempt, .. }
            | DbEvent::ConnectionLost { attempt, .. }
                if attempt != self.last_attempt => {}
            DbEvent::Connected { database, .. } => {
                let commands = connection.connected(database);
                if std::mem::take(&mut self.reviews_after_connecting) {
                    self.review_changes(None);
                }
                return commands;
            }
            DbEvent::PasswordRequired { .. } => connection.ask_password(None),
            DbEvent::ConnectFailed { error, .. } if error.is_wrong_password() => {
                self.passwords.remove(&connection.spec.url);
                connection.ask_password(Some(error));
            }
            DbEvent::ConnectFailed { error, .. } => self.fail(error),
            DbEvent::ConnectionLost { error, .. } => {
                connection.lost(error);
                self.question
                    .take_if(|question| question.needs_connection());
            }
            reply @ (DbEvent::TablesListed { .. }
            | DbEvent::NamesLoaded { .. }
            | DbEvent::PageLoaded { .. }
            | DbEvent::RowsCounted { .. }
            | DbEvent::StructureLoaded { .. }
            | DbEvent::Query { .. }) => {
                if let Some(workspace) = &mut connection.workspace {
                    return workspace.handle_reply(reply);
                }
            }
            DbEvent::Committed { request, result } => {
                return self.commit_finished(request, result);
            }
            DbEvent::StatementRan {
                request,
                outcome,
                elapsed,
            } => {
                let run = connection.statement_ran(request, &outcome, elapsed);
                self.store_commands.extend(run.map(StoreCommand::Record));
            }
            DbEvent::Notice(notice) => {
                if let Some(workspace) = &mut connection.workspace {
                    workspace.add_server_notice(notice);
                }
            }
        }
        Vec::new()
    }

    /// Returns to the picker, unless there is a workspace to keep or no picker to return to.
    fn fail(&mut self, error: DbError) {
        match &mut self.screen {
            Screen::Connection(connection)
                if connection.workspace.is_some() || self.saved.is_empty() =>
            {
                connection.link = Link::Down(error);
            }
            _ => self.screen = Screen::Picker { error: Some(error) },
        }
    }
}

impl Question {
    /// Whether an answer can only be carried out while the link is up.
    fn needs_connection(&self) -> bool {
        matches!(
            self,
            Self::RunDangerous(_) | Self::LeaveChanges(_) | Self::ReviewChanges(_)
        )
    }

    pub fn key_context(&self) -> KeyContext {
        match self {
            Self::Quit
            | Self::Reconnect
            | Self::OverwriteFavorite { .. }
            | Self::DeleteFavorite { .. }
            | Self::QuitDuringCommit => KeyContext::YesOrNo,
            Self::RunDangerous(_) => KeyContext::DangerousScript,
            Self::LeaveChanges(question) => KeyContext::LeaveChanges {
                destination: (&question.leaving).into(),
                can_commit: question.can_commit,
            },
            Self::ReviewChanges(_) => KeyContext::Review,
        }
    }

    fn scroll(&mut self, scroll: Scroll) {
        match self {
            Self::ReviewChanges(review) => review.view.scroll(scroll),
            Self::RunDangerous(DangerousScript { scroll: line, .. }) => match scroll {
                // Drawing stops it at the last line.
                Scroll::LineDown => *line = line.saturating_add(1),
                Scroll::LineUp => *line = line.saturating_sub(1),
                Scroll::HalfPageDown
                | Scroll::HalfPageUp
                | Scroll::PageDown
                | Scroll::PageUp
                | Scroll::Start
                | Scroll::End => {}
            },
            _ => {}
        }
    }
}

impl Connection {
    /// What the user probably needs now.
    pub fn urgent_action(&self) -> Option<Action> {
        let is_busy = self.workspace.as_ref().is_some_and(|workspace| {
            workspace.is_running_query() || workspace.activity().is_some()
        });
        match self.link {
            Link::Down(_) => Some(Action::Reconnect),
            Link::Connecting { .. } => Some(Action::Cancel),
            Link::Up if is_busy => Some(Action::Cancel),
            Link::Up | Link::AskingPassword { .. } => None,
        }
    }

    fn start(&mut self, task: Task) -> Vec<DbCommand> {
        match &mut self.workspace {
            Some(workspace) => workspace.start(task),
            None => Vec::new(),
        }
    }

    fn connected(&mut self, database: String) -> Vec<DbCommand> {
        self.link = Link::Up;
        let read_only = self.spec.read_only;
        let workspace = self
            .workspace
            .get_or_insert_with(|| Box::new(Workspace::new(database.clone(), read_only)));
        workspace.database = database;
        workspace.start(Task::RefreshTree)
    }

    /// What the history says about the statement that ran last. Nothing if it already knows.
    fn statement_ran(
        &mut self,
        request: RequestId,
        outcome: &Outcome,
        elapsed: Duration,
    ) -> Option<StatementRun> {
        let workspace = self.workspace.as_mut()?;
        let execution = workspace.execution.as_mut()?;
        if execution.request != request {
            return None;
        }
        let statement = execution.take_unrecorded()?;
        let (status, affected) = match outcome {
            Outcome::Done { affected } => (RunStatus::Ok, *affected),
            Outcome::Failed(_) => (RunStatus::Error, None),
            Outcome::Cancelled => (RunStatus::Cancelled, None),
        };
        Some(StatementRun {
            connection: self.label.clone(),
            database: workspace.database.clone(),
            sql: statement.sql,
            status,
            rows: affected.unwrap_or(statement.loaded_rows),
            ms: u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX),
        })
    }

    fn interrupted_statement(&mut self, outcome: &Outcome) -> Option<StatementRun> {
        let execution = self.workspace.as_ref()?.execution.as_ref()?;
        if !execution.is_running() {
            return None;
        }
        let (request, elapsed) = (execution.request, execution.statement_elapsed());
        self.statement_ran(request, outcome, elapsed)
    }

    fn lost(&mut self, error: DbError) {
        if let Some(workspace) = &mut self.workspace {
            workspace.connection_lost(&error);
        }
        self.link = Link::Down(error);
    }

    fn ask_password(&mut self, error: Option<DbError>) {
        self.link = Link::AskingPassword {
            input: Password::default(),
            error,
        };
    }
}

fn is_ctrl(key: KeyEvent, character: char) -> bool {
    key.code == KeyCode::Char(character) && key.modifiers.contains(KeyModifiers::CONTROL)
}

fn has_command_modifier(key: KeyEvent) -> bool {
    key.modifiers
        .intersects(KeyModifiers::CONTROL | KeyModifiers::SUPER | KeyModifiers::META)
}

#[cfg(test)]
pub(crate) mod tests;
