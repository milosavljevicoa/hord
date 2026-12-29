use std::borrow::Cow;
use std::time::Duration;

use crossterm::event::KeyEvent;
use edtui::EditorMode;
use ratatui::layout::{Position, Rect};

use super::cell_editor::CellEditor;
use super::changes::PendingChanges;
use super::completion::{CompletionPopup, Names};
use super::copy::{ClipboardCommand, ClipboardEvent};
use super::editor::{Editor, Script};
use super::event_loop::TICK;
use super::keys::{
    CompletionAction, EditorAction, FieldAction, GridAction, GridMove, KeyContext, TreeAction,
    ViewerAction,
};
use super::preview::{CountRequest, PageRequest, Preview};
use super::query::{Execution, ExecutionState, QueryResult, ServerNotices};
use super::row_changes::{CommitState, RowAction, change_count};
use super::search::{Search, SearchState};
use super::structure::StructurePanel;
use super::tree::Tree;
use crate::clipboard::CopyRoute;
use crate::db::{
    BrowseQuery, DbCommand, DbError, DbEvent, Outcome, PreviewOptions, QueryEvent, RequestId,
    ServerNotice, TableRef, TransactionStatus,
};
use crate::sql::{Filter, safety};
use crate::ui::grid::{GridState, SearchStep};
use crate::ui::text::fit;
use crate::ui::viewer::{MatchStep, ViewerState};

const LOADING_CANCELLED: &str = "Loading was cancelled.";
const COUNTING_CANCELLED: &str = "Counting was cancelled.";
const NAMES_STILL_LOADING: &str = "The names of tables and columns are still loading.";
const NOTHING_TO_RUN: &str = "There is no SQL to run.";
const ALREADY_RUNNING: &str = "A query is already running. Press Ctrl-C to cancel it.";
/// How much of a blocked statement the notice names, in terminal cells.
const BLOCKED_STATEMENT_WIDTH: u16 = 60;
/// How much of a searched text the notice repeats, in terminal cells.
const SEARCHED_TEXT_WIDTH: u16 = 60;
const LOST_WHILE_RUNNING: &str = "The connection was lost while the query ran.";

pub(crate) struct Workspace {
    pub database: String,
    /// Nothing changes this during a session.
    pub read_only: bool,
    pub focus: Panel,
    pub tree: Tree,
    pub editor: Editor,
    pub names: Names,
    /// Takes the keys of the editor that move in it.
    pub completion: Option<CompletionPopup>,
    pub grid: GridContent,
    pub search: Option<Search>,
    /// Covers the panels while it is there.
    pub viewer: Option<ViewerState>,
    /// Takes every key while it is there.
    pub cell_editor: Option<CellEditor>,
    /// Outlive the preview of their table.
    pub changes: Option<PendingChanges>,
    pub commit: CommitState,
    pub execution: Option<Execution>,
    pub transaction: TransactionStatus,
    pub server_notices: ServerNotices,
    /// Answers the last key.
    pub notice: Option<Cow<'static, str>>,
    /// What the last key copied, once it is in the clipboard.
    pub copied: Option<String>,
    /// Where the panels are, set while drawing.
    pub areas: PanelAreas,
    pub(super) clipboard_commands: Vec<ClipboardCommand>,
    last_request: RequestId,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Panel {
    Tree,
    Editor,
    Grid,
}

/// What the grid panel shows.
pub(crate) enum GridContent {
    Empty,
    Preview(Box<Preview>),
    Result(Box<QueryResult>),
}

/// A line of text outside the editor that takes every key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TextField {
    TreeFilter,
    RowFilter,
    Search,
    ViewerSearch,
}

/// What a key asks for that needs the database.
pub(crate) enum Task {
    RefreshTree,
    OpenPreview(TableRef),
    LoadPage(u64),
    CountRows,
    /// Loads the first page again, with another filter or order.
    LoadRows(PreviewOptions),
    LoadStructure,
    Run(Script),
    LoadMoreRows(RequestId),
    ReviewChanges,
}

#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct PanelAreas {
    pub tree: Rect,
    pub editor: Rect,
    pub grid: Rect,
}

impl PanelAreas {
    pub fn of(&self, panel: Panel) -> Rect {
        match panel {
            Panel::Tree => self.tree,
            Panel::Editor => self.editor,
            Panel::Grid => self.grid,
        }
    }

    pub fn panel_at(&self, position: Position) -> Option<Panel> {
        // The grid is first, because its title is on the line that it shares with the editor.
        let mut panels = [Panel::Grid, Panel::Editor, Panel::Tree].into_iter();
        panels.find(|panel| self.of(*panel).contains(position))
    }
}

impl Workspace {
    pub fn new(database: String, read_only: bool) -> Self {
        Self {
            database,
            read_only,
            focus: Panel::Tree,
            tree: Tree::new(),
            editor: Editor::default(),
            names: Names::default(),
            completion: None,
            grid: GridContent::Empty,
            search: None,
            viewer: None,
            cell_editor: None,
            changes: None,
            commit: CommitState::None,
            execution: None,
            transaction: TransactionStatus::default(),
            server_notices: ServerNotices::default(),
            notice: None,
            copied: None,
            areas: PanelAreas::default(),
            clipboard_commands: Vec::new(),
            last_request: RequestId::default(),
        }
    }

    pub fn key_context(&self) -> KeyContext {
        if let Some(cell_editor) = &self.cell_editor {
            return match cell_editor.editor.is_typing() {
                true => KeyContext::CellEditorTyping,
                false => KeyContext::CellEditor,
            };
        }
        if let Some(field) = self.edited_field() {
            return KeyContext::Field(field);
        }
        if let Some(viewer) = &self.viewer {
            return KeyContext::Viewer {
                is_searching: viewer.search().is_some(),
            };
        }
        match self.focus {
            Panel::Tree => KeyContext::Tree,
            Panel::Editor if self.completion.is_some() => KeyContext::Completion,
            Panel::Editor => match self.editor.mode() {
                EditorMode::Normal if self.editor.is_typing() => KeyContext::EditorCommand,
                EditorMode::Normal => KeyContext::EditorNormal,
                EditorMode::Insert => KeyContext::EditorInsert,
                EditorMode::Visual => KeyContext::EditorVisual,
                EditorMode::Search => KeyContext::EditorSearch,
            },
            Panel::Grid => self.grid_key_context(),
        }
    }

    fn grid_key_context(&self) -> KeyContext {
        let is_searching = self.search.is_some();
        let grid = match &self.grid {
            GridContent::Empty => return KeyContext::EmptyGrid,
            GridContent::Preview(preview) if preview.structure.is_some() => {
                return KeyContext::Structure;
            }
            GridContent::Preview(preview) => preview.page.as_ref().map(|page| &page.grid),
            GridContent::Result(result) => Some(&result.grid),
        };
        if grid.is_some_and(GridState::is_selecting_rows) {
            return KeyContext::SelectingRows;
        }
        match self.grid {
            GridContent::Result(_) => KeyContext::ResultRows { is_searching },
            GridContent::Preview(_) | GridContent::Empty => KeyContext::PreviewRows {
                is_searching,
                has_changes: self.pending_changes().is_some(),
            },
        }
    }

    pub fn edited_field(&self) -> Option<TextField> {
        if self.cell_editor.is_some() {
            return None;
        }
        if let Some(viewer) = &self.viewer {
            let is_typing = viewer
                .search()
                .is_some_and(|search| search.state == SearchState::Typing);
            return is_typing.then_some(TextField::ViewerSearch);
        }
        match self.focus {
            Panel::Tree => self.tree.filter.is_editing.then_some(TextField::TreeFilter),
            Panel::Editor => None,
            Panel::Grid if !self.shows_rows() => None,
            Panel::Grid => {
                let is_typing_search = self
                    .search
                    .as_ref()
                    .is_some_and(|search| search.state == SearchState::Typing);
                let is_typing_filter = self
                    .preview()
                    .and_then(|preview| preview.filter_draft.as_ref())
                    .is_some_and(|draft| draft.is_editing);
                if is_typing_search {
                    Some(TextField::Search)
                } else {
                    is_typing_filter.then_some(TextField::RowFilter)
                }
            }
        }
    }

    /// Whether the grid shows rows of data, and not the structure of a table.
    fn shows_rows(&self) -> bool {
        match &self.grid {
            GridContent::Empty => false,
            GridContent::Preview(preview) => preview.structure.is_none(),
            GridContent::Result(_) => true,
        }
    }

    pub fn preview(&self) -> Option<&Preview> {
        match &self.grid {
            GridContent::Preview(preview) => Some(preview),
            GridContent::Empty | GridContent::Result(_) => None,
        }
    }

    pub(super) fn preview_mut(&mut self) -> Option<&mut Preview> {
        match &mut self.grid {
            GridContent::Preview(preview) => Some(preview),
            GridContent::Empty | GridContent::Result(_) => None,
        }
    }

    /// The result of the given request, if the grid still shows it.
    fn result_of(&mut self, request: RequestId) -> Option<&mut QueryResult> {
        match &mut self.grid {
            GridContent::Result(result) if result.request == request => Some(result),
            _ => None,
        }
    }

    pub fn is_running_query(&self) -> bool {
        self.execution.as_ref().is_some_and(Execution::is_running)
    }

    pub fn tick(&mut self) {
        if let Some(execution) = &mut self.execution
            && execution.is_running()
        {
            execution.elapsed += TICK;
        }
    }

    /// Names the work that runs on the browse session.
    pub fn activity(&self) -> Option<String> {
        if let (true, Some(changes)) = (self.is_committing(), &self.changes) {
            return Some(format!("committing {}", change_count(changes.len())));
        }
        if let Some(preview) = self.preview() {
            if preview.loading.is_some() {
                return Some(format!("loading {}", preview.table));
            }
            if preview.counting.is_some() {
                return Some(format!("counting {}", preview.table));
            }
            if let Some(panel) = &preview.structure
                && panel.loading().is_some()
            {
                return Some(format!("loading the structure of {}", preview.table));
            }
        }
        if self.tree.loading.is_some() {
            return Some("loading tables".to_owned());
        }
        self.names
            .loading
            .map(|_| "loading names for suggestions".to_owned())
    }

    /// Handles a key that is text, or a Vim command of an editor.
    pub fn type_key(&mut self, key: KeyEvent) {
        if let Some(cell_editor) = &mut self.cell_editor {
            cell_editor.type_key(key);
            return;
        }
        match self.edited_field() {
            Some(TextField::TreeFilter) => self.tree.type_in_filter(key),
            Some(TextField::RowFilter) => {
                if let Some(input) = self.preview_mut().and_then(Preview::edited_filter) {
                    input.handle_key(key);
                }
            }
            Some(TextField::Search) => {
                if let Some(search) = &mut self.search {
                    search.input.handle_key(key);
                }
            }
            Some(TextField::ViewerSearch) => {
                if let Some(input) = self.viewer.as_mut().and_then(ViewerState::search_input) {
                    input.handle_key(key);
                }
            }
            None if self.focus == Panel::Editor && self.viewer.is_none() => {
                self.editor.handle_key(key);
                self.completion = self
                    .completion
                    .take()
                    .and_then(|popup| popup.after_key(key, &self.editor, &self.names.loaded));
            }
            None => {}
        }
    }

    pub fn paste(&mut self, text: &str) {
        if let Some(cell_editor) = &mut self.cell_editor {
            cell_editor.paste(text);
            return;
        }
        match self.edited_field() {
            Some(TextField::TreeFilter) => self.tree.paste_into_filter(text),
            Some(TextField::RowFilter) => {
                if let Some(input) = self.preview_mut().and_then(Preview::edited_filter) {
                    input.paste(text);
                }
            }
            Some(TextField::Search) => {
                if let Some(search) = &mut self.search {
                    search.input.paste(text);
                }
            }
            Some(TextField::ViewerSearch) => {
                if let Some(input) = self.viewer.as_mut().and_then(ViewerState::search_input) {
                    input.paste(text);
                }
            }
            None if self.focus == Panel::Editor => {
                self.completion = None;
                self.editor.paste(text);
            }
            None => {}
        }
    }

    /// What the last key or paste asks of the clipboard.
    pub fn take_clipboard_commands(&mut self) -> Vec<ClipboardCommand> {
        let mut commands = std::mem::take(&mut self.clipboard_commands);
        commands.extend(self.editor.take_clipboard_command());
        let cell_editor = self.cell_editor.as_mut();
        commands.extend(cell_editor.and_then(|cell| cell.editor.take_clipboard_command()));
        commands
    }

    pub fn handle_clipboard_event(&mut self, event: ClipboardEvent) {
        match (event, &mut self.cell_editor) {
            (ClipboardEvent::Copied { label, route }, _) => {
                self.copied = Some(match route {
                    CopyRoute::System => format!("copied {label}"),
                    CopyRoute::Terminal => format!("copied {label} through the terminal"),
                });
            }
            (ClipboardEvent::Read(text), Some(cell_editor)) => cell_editor.clipboard_arrived(&text),
            (ClipboardEvent::Read(text), None) => self.editor.clipboard_arrived(&text),
        }
    }

    pub fn perform_in_viewer(&mut self, action: ViewerAction) {
        match action {
            ViewerAction::Close => self.viewer = None,
            ViewerAction::Search => {
                if let Some(viewer) = &mut self.viewer {
                    viewer.start_search();
                }
            }
            ViewerAction::NextMatch => self.search_viewer(MatchStep::Next),
            ViewerAction::PreviousMatch => self.search_viewer(MatchStep::Previous),
            ViewerAction::EndSearch => {
                if let Some(viewer) = &mut self.viewer {
                    viewer.end_search();
                }
            }
            ViewerAction::EditCell if self.shows_structure() => {}
            ViewerAction::EditCell => {
                self.change_rows(RowAction::EditCell);
            }
        }
    }

    fn finish_viewer_search(&mut self, action: FieldAction) {
        let Some(viewer) = &mut self.viewer else {
            return;
        };
        match action {
            FieldAction::Cancel => viewer.end_search(),
            FieldAction::Accept => {
                viewer.accept_search();
                self.search_viewer(MatchStep::Next);
            }
        }
    }

    /// Does nothing without a search.
    fn search_viewer(&mut self, step: MatchStep) {
        let Some(viewer) = &mut self.viewer else {
            return;
        };
        let is_found = viewer.go_to_match(step);
        if let Some(search) = viewer.search()
            && !is_found
        {
            let text = fit(search.input.text(), SEARCHED_TEXT_WIDTH).text;
            self.notice = Some(format!("The value does not contain \"{text}\".").into());
        }
    }

    fn shows_structure(&self) -> bool {
        self.preview()
            .is_some_and(|preview| preview.structure.is_some())
    }

    pub fn finish_field(&mut self, action: FieldAction) -> Option<Task> {
        match self.edited_field()? {
            TextField::TreeFilter => {
                self.tree.finish_filter(action);
                None
            }
            TextField::RowFilter => self.finish_row_filter(action),
            TextField::Search => self.finish_search(action),
            TextField::ViewerSearch => {
                self.finish_viewer_search(action);
                None
            }
        }
    }

    /// `start` closes the text field, so that it stays open while the connection is down.
    fn finish_row_filter(&mut self, action: FieldAction) -> Option<Task> {
        let preview = self.preview_mut()?;
        if action == FieldAction::Cancel {
            preview.discard_filter_draft();
            return None;
        }
        let filter = match Filter::parse(preview.edited_filter()?.text()) {
            Ok(filter) => filter,
            Err(error) => {
                preview.error = Some(DbError::new(error));
                return None;
            }
        };
        let options = preview.requested_options();
        if filter.is_none() && options.filter.is_none() {
            preview.discard_filter_draft();
            return None;
        }
        Some(Task::LoadRows(PreviewOptions { filter, ..options }))
    }

    fn finish_search(&mut self, action: FieldAction) -> Option<Task> {
        let search = self.search.as_mut()?;
        if action == FieldAction::Cancel || search.input.text().is_empty() {
            self.search = None;
            return None;
        }
        search.state = SearchState::Browsing;
        self.search_rows(SearchStep::SelectedCell)
    }

    fn search_rows(&mut self, step: SearchStep) -> Option<Task> {
        let text = self.search.as_ref()?.input.text().to_owned();
        let is_found = self
            .rows_mut()
            .is_some_and(|grid| grid.select_match(&text, step));
        if !is_found {
            let text = fit(&text, SEARCHED_TEXT_WIDTH).text;
            self.notice = Some(format!("No loaded row contains \"{text}\".").into());
        }
        self.load_rows_near_the_end()
    }

    /// The rows of data, also while the structure of the table covers them.
    pub(super) fn rows_mut(&mut self) -> Option<&mut GridState> {
        match &mut self.grid {
            GridContent::Empty => None,
            GridContent::Preview(preview) => preview.page.as_mut().map(|page| &mut page.grid),
            GridContent::Result(result) => Some(&mut result.grid),
        }
    }

    pub fn perform_in_completion(&mut self, action: CompletionAction) {
        let Some(popup) = self.completion.take() else {
            return;
        };
        match action {
            CompletionAction::Accept => popup.accept(&mut self.editor),
            CompletionAction::Next => self.completion = Some(popup.with_next_selected()),
            CompletionAction::Previous => self.completion = Some(popup.with_previous_selected()),
            CompletionAction::Close => {}
        }
    }

    /// Replaces the text of the editor without running anything.
    pub fn load_into_editor(&mut self, sql: &str) {
        self.notice = None;
        self.completion = None;
        self.editor.load(sql);
        self.focus = Panel::Editor;
    }

    fn open_completion(&mut self) {
        self.completion = CompletionPopup::open(&self.editor, &self.names.loaded);
        self.notice = match &self.names.error {
            Some(error) => Some(
                format!(
                    "The names of tables and columns did not load: {}",
                    error.message
                )
                .into(),
            ),
            None if self.names.is_first_load() => Some(NAMES_STILL_LOADING.into()),
            None => None,
        };
    }

    pub fn perform_in_editor(&mut self, action: EditorAction) -> Option<Task> {
        self.completion = None;
        let script = match action {
            EditorAction::RunStatement => self.editor.statement_under_cursor(),
            EditorAction::RunSelection => self.editor.take_selection(),
            EditorAction::RunWholeText => self.editor.whole_text(),
            EditorAction::Suggest => {
                self.open_completion();
                return None;
            }
        };
        if script.statements.is_empty() {
            self.notice = Some(NOTHING_TO_RUN.into());
            return None;
        }
        if self.is_running_query() {
            self.notice = Some(ALREADY_RUNNING.into());
            return None;
        }
        if self.read_only
            && let Some(refusal) = read_only_refusal(&script)
        {
            self.notice = Some(refusal.into());
            return None;
        }
        Some(Task::Run(script))
    }

    pub fn perform_in_tree(&mut self, action: TreeAction) -> Option<Task> {
        match action {
            TreeAction::Next => self.tree.select_next(),
            TreeAction::Previous => self.tree.select_previous(),
            TreeAction::Collapse => self.tree.collapse(),
            TreeAction::Expand => self.tree.expand(),
            TreeAction::EditFilter => self.tree.edit_filter(),
            TreeAction::ClearFilter => self.tree.clear_filter(),
            TreeAction::Refresh => return Some(Task::RefreshTree),
            TreeAction::OpenTable => {
                return self.tree.selected_table().cloned().map(Task::OpenPreview);
            }
        }
        None
    }

    pub fn perform_in_grid(&mut self, action: GridAction) -> Option<Task> {
        match action {
            GridAction::Move(step) => {
                if let Some(grid) = self.shown_grid_mut() {
                    move_in_grid(grid, step);
                }
                return self.load_rows_near_the_end();
            }
            GridAction::ViewCell => self.view_selected_cell(),
            GridAction::Search => self.search = Some(Search::default()),
            GridAction::NextMatch => return self.search_rows(SearchStep::NextCell),
            GridAction::PreviousMatch => return self.search_rows(SearchStep::PreviousCell),
            GridAction::EndSearch => self.search = None,
            GridAction::NextPage => return self.preview()?.next_page().map(Task::LoadPage),
            GridAction::PreviousPage => {
                return self.preview()?.previous_page().map(Task::LoadPage);
            }
            GridAction::Sort => {
                return self.preview()?.options_with_next_sort().map(Task::LoadRows);
            }
            GridAction::EditFilter => self.preview_mut()?.edit_filter(),
            GridAction::ShowStructure => return Some(Task::LoadStructure),
            GridAction::NextStructureView => {
                let preview = self.preview_mut()?;
                preview.structure = preview.structure.take().and_then(StructurePanel::into_next);
            }
            GridAction::CountRows => return Some(Task::CountRows),
            GridAction::ChangeRows(action) => return self.change_rows(action),
            GridAction::CopyCell => self.copy_cell(),
            GridAction::CopyRows => self.copy_rows(),
            GridAction::SelectRows => self.rows_mut()?.start_selecting_rows(),
            GridAction::StopSelecting => self.rows_mut()?.stop_selecting_rows(),
        }
        None
    }

    /// What the grid panel shows, which can be the structure of a table.
    pub(super) fn shown_grid_mut(&mut self) -> Option<&mut GridState> {
        if !self.shows_structure() {
            return self.rows_mut();
        }
        self.preview_mut()?.structure.as_mut()?.grid_mut()
    }

    /// Continues a paused query before the user reaches its last loaded row.
    pub(super) fn load_rows_near_the_end(&self) -> Option<Task> {
        let GridContent::Result(result) = &self.grid else {
            return None;
        };
        let execution = self.execution.as_ref()?;
        let can_load = execution.is_paused() && execution.request == result.request;
        (can_load && result.is_near_the_end()).then_some(Task::LoadMoreRows(result.request))
    }

    fn view_selected_cell(&mut self) {
        self.viewer = match &self.grid {
            GridContent::Empty => None,
            GridContent::Preview(preview) => preview.view_selected_cell(),
            GridContent::Result(result) => result.view_selected_cell(),
        };
    }

    /// Needs an open connection, because otherwise no reply ever comes.
    pub fn start(&mut self, task: Task) -> Vec<DbCommand> {
        match task {
            Task::RefreshTree => self.refresh_tree(),
            Task::OpenPreview(table) => self.open_preview(table),
            Task::LoadPage(page) => self.load_page(page),
            Task::CountRows => self.count_rows(),
            Task::LoadRows(options) => self.load_rows(options),
            Task::LoadStructure => self.load_structure(),
            Task::Run(script) => self.run(script),
            Task::LoadMoreRows(request) => {
                self.resume_query();
                vec![DbCommand::LoadMoreRows(request)]
            }
            // Asks the user first, which only `App` can do.
            Task::ReviewChanges => Vec::new(),
        }
    }

    fn run(&mut self, script: Script) -> Vec<DbCommand> {
        if !self.is_committing() {
            self.commit = CommitState::None;
        }
        if let Some(old) = &self.execution {
            let request = old.request;
            if let Some(result) = self.result_of(request) {
                result.close();
            }
        }
        self.server_notices = ServerNotices::default();
        let request = self.next_request();
        let statements = script.statement_texts().map(str::to_owned).collect();
        self.execution = Some(Execution::new(request, script));
        vec![DbCommand::RunQuery {
            request,
            statements,
        }]
    }

    fn resume_query(&mut self) {
        if let Some(execution) = &mut self.execution {
            execution.state = ExecutionState::Running;
        }
    }

    /// Gentle to an open transaction, unlike cancelling.
    fn close_paused_query(&mut self) -> Option<DbCommand> {
        let execution = self.execution.as_ref()?;
        let request = execution.is_paused().then_some(execution.request)?;
        self.resume_query();
        Some(DbCommand::CloseQuery(request))
    }

    fn refresh_tree(&mut self) -> Vec<DbCommand> {
        if self.tree.loading.is_some() {
            return Vec::new();
        }
        let mut commands = Vec::new();
        if let Some(outdated) = self.names.loading.take() {
            commands.push(DbCommand::CancelRequest(outdated));
        }
        let (request, command) = self.browse(BrowseQuery::ListTables);
        self.tree.loading = Some(request);
        self.tree.error = None;
        commands.push(command);
        let (request, command) = self.browse(BrowseQuery::LoadNames);
        self.names.loading = Some(request);
        commands.push(command);
        commands
    }

    fn open_preview(&mut self, table: TableRef) -> Vec<DbCommand> {
        if !self.is_committing() {
            self.commit = CommitState::None;
        }
        let mut commands = self.cancel_preview();
        // Its rows are about to disappear.
        commands.extend(self.close_paused_query());
        let (loading, command) = self.request_page(table.clone(), PreviewOptions::default(), 0);
        self.grid = GridContent::Preview(Box::new(Preview::new(table, loading)));
        self.search = None;
        self.focus = Panel::Grid;
        commands.push(command);
        commands
    }

    fn load_page(&mut self, page: u64) -> Vec<DbCommand> {
        let Some(preview) = self.preview() else {
            return Vec::new();
        };
        if preview.loading.is_some() {
            return Vec::new();
        }
        let options = preview.requested_options();
        self.replace_page(options, page).into_iter().collect()
    }

    fn load_rows(&mut self, options: PreviewOptions) -> Vec<DbCommand> {
        let Some(preview) = self.preview_mut() else {
            return Vec::new();
        };
        let mut commands = Vec::new();
        // It would count rows with the old filter, and the new rows would wait for it.
        let outdated_count = preview
            .counting
            .take_if(|counting| counting.filter != options.filter);
        if let Some(counting) = outdated_count {
            commands.push(DbCommand::CancelRequest(counting.request));
        }
        if let Some(draft) = &mut preview.filter_draft {
            draft.is_editing = false;
        }
        commands.extend(self.reload_rows(options, 0));
        commands
    }

    /// Loads a page also when another one is on its way.
    pub(super) fn reload_rows(&mut self, options: PreviewOptions, page: u64) -> Vec<DbCommand> {
        let outdated = self
            .preview_mut()
            .and_then(|preview| preview.loading.take())
            .map(|loading| DbCommand::CancelRequest(loading.request));
        outdated
            .into_iter()
            .chain(self.replace_page(options, page))
            .collect()
    }

    /// The page on screen stays there until the new one arrives.
    fn replace_page(&mut self, options: PreviewOptions, page: u64) -> Option<DbCommand> {
        let table = self.preview()?.table.clone();
        let (loading, command) = self.request_page(table, options, page);
        let preview = self.preview_mut()?;
        preview.loading = Some(loading);
        preview.error = None;
        Some(command)
    }

    fn request_page(
        &mut self,
        table: TableRef,
        options: PreviewOptions,
        page: u64,
    ) -> (PageRequest, DbCommand) {
        let (request, command) = self.browse(BrowseQuery::LoadPage {
            table,
            options: options.clone(),
            page,
        });
        (PageRequest { request, options }, command)
    }

    fn count_rows(&mut self) -> Vec<DbCommand> {
        let Some(preview) = self.preview() else {
            return Vec::new();
        };
        if preview.counting.is_some() {
            return Vec::new();
        }
        let filter = preview.requested_options().filter;
        let (request, command) = self.browse(BrowseQuery::CountRows {
            table: preview.table.clone(),
            filter: filter.clone(),
        });
        if let Some(preview) = self.preview_mut() {
            preview.counting = Some(CountRequest { request, filter });
            preview.error = None;
        }
        vec![command]
    }

    fn load_structure(&mut self) -> Vec<DbCommand> {
        let Some(preview) = self.preview() else {
            return Vec::new();
        };
        let (request, command) = self.browse(BrowseQuery::LoadStructure(preview.table.clone()));
        if let Some(preview) = self.preview_mut() {
            preview.structure = Some(StructurePanel::new(request));
        }
        vec![command]
    }

    pub(super) fn browse(&mut self, query: BrowseQuery) -> (RequestId, DbCommand) {
        let request = self.next_request();
        (request, DbCommand::Browse { request, query })
    }

    fn next_request(&mut self) -> RequestId {
        self.last_request = self.last_request.next();
        self.last_request
    }

    /// Cancels a running commit, or else the running query. If none runs, it cancels everything that runs or waits on the
    /// browse session, and then closes a paused query.
    pub fn cancel(&mut self) -> Vec<DbCommand> {
        self.notice = None;
        if let Some(command) = self.cancel_commit() {
            return vec![command];
        }
        if let Some(execution) = &self.execution
            && execution.is_running()
        {
            return vec![DbCommand::CancelRequest(execution.request)];
        }
        let commands = self.cancel_browsing();
        if commands.is_empty() {
            return self.close_paused_query().into_iter().collect();
        }
        commands
    }

    fn cancel_browsing(&mut self) -> Vec<DbCommand> {
        let mut commands = self.cancel_preview();
        if let Some(request) = self.tree.loading.take() {
            self.tree.error = Some(DbError::new(LOADING_CANCELLED));
            commands.push(DbCommand::CancelRequest(request));
        }
        if let Some(request) = self.names.loading {
            self.names
                .finish_loading(Err(DbError::new(LOADING_CANCELLED)));
            commands.push(DbCommand::CancelRequest(request));
        }
        commands
    }

    pub(super) fn cancel_counting(&mut self) -> Vec<DbCommand> {
        let Some(preview) = self.preview_mut() else {
            return Vec::new();
        };
        let Some(counting) = preview.counting.take() else {
            return Vec::new();
        };
        preview.error = Some(DbError::new(COUNTING_CANCELLED));
        vec![DbCommand::CancelRequest(counting.request)]
    }

    fn cancel_preview(&mut self) -> Vec<DbCommand> {
        let mut commands = self.cancel_counting();
        let Some(preview) = self.preview_mut() else {
            return commands;
        };
        if let Some(loading) = preview.loading.take() {
            preview.loading_cancelled(LOADING_CANCELLED);
            commands.push(DbCommand::CancelRequest(loading.request));
        }
        if let Some(panel) = &mut preview.structure
            && let Some(request) = panel.loading()
        {
            panel.loaded(Err(DbError::new(LOADING_CANCELLED)));
            commands.push(DbCommand::CancelRequest(request));
        }
        commands
    }

    /// Replies to abandoned requests match no waiting request, so they change nothing.
    pub fn handle_reply(&mut self, event: DbEvent) -> Vec<DbCommand> {
        match event {
            DbEvent::TablesListed { request, result } if self.tree.loading == Some(request) => {
                self.tree.loading = None;
                match result {
                    Ok(schemas) => self.tree.replace_schemas(schemas),
                    Err(error) => self.tree.error = Some(error),
                }
            }
            DbEvent::NamesLoaded { request, result } if self.names.loading == Some(request) => {
                self.names.finish_loading(result);
            }
            DbEvent::PageLoaded { request, result } => {
                if let Some(preview) = self.preview_mut()
                    && let Some(loading) = &preview.loading
                    && loading.request == request
                {
                    preview.page_loaded(result);
                    self.show_changes();
                }
            }
            DbEvent::RowsCounted { request, result } => {
                if let Some(preview) = self.preview_mut()
                    && let Some(counting) = &preview.counting
                    && counting.request == request
                {
                    preview.rows_counted(result);
                }
            }
            DbEvent::StructureLoaded { request, result } => {
                if let Some(preview) = self.preview_mut()
                    && let Some(panel) = &mut preview.structure
                    && panel.loading() == Some(request)
                {
                    panel.loaded(result);
                }
            }
            DbEvent::Query { request, event } => {
                if let Some(execution) = &self.execution
                    && execution.request == request
                {
                    return self.handle_query_event(request, event);
                }
            }
            _ => {}
        }
        Vec::new()
    }

    pub fn add_server_notice(&mut self, notice: ServerNotice) {
        self.server_notices.add(notice);
    }

    fn handle_query_event(&mut self, request: RequestId, event: QueryEvent) -> Vec<DbCommand> {
        match event {
            QueryEvent::StatementStarted { index, transaction } => {
                self.transaction = transaction;
                if let Some(execution) = &mut self.execution {
                    execution.start_statement(index);
                }
            }
            QueryEvent::ResultStarted(columns) => {
                let commands = self.cancel_preview();
                self.grid = GridContent::Result(Box::new(QueryResult::new(request, columns)));
                self.search = None;
                return commands;
            }
            QueryEvent::RowsLoaded(rows) => {
                if let Some(execution) = &mut self.execution {
                    execution.count_loaded_rows(rows.len());
                }
                if let Some(result) = self.result_of(request) {
                    result.grid.append(rows);
                }
            }
            QueryEvent::ResultEnded(end) => {
                if let Some(result) = self.result_of(request) {
                    result.ended(end);
                }
            }
            QueryEvent::Paused { elapsed } => {
                self.set_execution_state(ExecutionState::Paused, elapsed);
                // The user opened a preview in the meantime.
                if self.result_of(request).is_none() {
                    return self.close_paused_query().into_iter().collect();
                }
            }
            QueryEvent::Finished {
                outcome,
                elapsed,
                transaction,
            } => {
                self.transaction = transaction;
                self.finish_query(outcome, elapsed);
            }
        }
        Vec::new()
    }

    fn finish_query(&mut self, outcome: Outcome, elapsed: Duration) {
        self.set_execution_state(ExecutionState::Finished(outcome), elapsed);
        let Some(execution) = &self.execution else {
            return;
        };
        // In a text that changed since then, the position means nothing.
        if let Some(offset) = execution.error_offset()
            && execution.script.text == self.editor.text()
        {
            self.editor.move_cursor_to(offset);
        }
        let request = execution.request;
        if let Some(result) = self.result_of(request) {
            result.close();
        }
    }

    fn set_execution_state(&mut self, state: ExecutionState, elapsed: Duration) {
        if let Some(execution) = &mut self.execution {
            execution.state = state;
            execution.elapsed = elapsed;
        }
    }

    /// No reply comes after the connection is lost.
    pub fn connection_lost(&mut self, error: &DbError) {
        self.commit_lost();
        self.tree.loading = None;
        if self.names.loading.is_some() {
            self.names.finish_loading(Err(error.clone()));
        }
        if let Some(execution) = &self.execution {
            let elapsed = execution.elapsed;
            if execution.is_running() {
                let error = DbError::new(LOST_WHILE_RUNNING);
                self.finish_query(Outcome::Failed(error), elapsed);
            } else if execution.is_paused() {
                self.finish_query(Outcome::Done { affected: None }, elapsed);
            }
        }
        if let Some(preview) = self.preview_mut() {
            preview.counting = None;
            if preview.loading.take().is_some() {
                preview.error = Some(error.clone());
            }
            if let Some(panel) = &mut preview.structure
                && panel.loading().is_some()
            {
                panel.loaded(Err(error.clone()));
            }
        }
    }
}

/// Names the first statement that read-only mode blocks, and the reason.
fn read_only_refusal(script: &Script) -> Option<String> {
    script.statement_texts().find_map(|statement| {
        let refusal = safety::classify(statement).read_only_refusal()?;
        let name = fit(statement, BLOCKED_STATEMENT_WIDTH).text;
        Some(format!("Blocked, and nothing ran: {name}\n{refusal}"))
    })
}

fn move_in_grid(grid: &mut GridState, step: GridMove) {
    match step {
        GridMove::Left => grid.select_left(),
        GridMove::Down => grid.select_down(),
        GridMove::Up => grid.select_up(),
        GridMove::Right => grid.select_right(),
        GridMove::FirstRow => grid.select_first_row(),
        GridMove::LastRow => grid.select_last_row(),
    }
}
