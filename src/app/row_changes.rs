use std::borrow::Cow;

use super::Leaving;
use super::cell_editor::{CellEditor, CellEditorEnd};
use super::changes::{MissingKey, NewCell, PendingChanges, RowRef};
use super::copy::{ClipboardCommand, tab_separated};
use super::keys::CellEditorAction;
use super::preview::LoadedPage;
use super::workspace::{GridContent, Task, Workspace};
use crate::db::{BrowseQuery, ColumnInfo, CommitError, DbCommand, DbError, RequestId, TableRef};
use crate::sql::ChangeScript;
use crate::ui::grid::GridState;
use crate::ui::text::row_count;
use crate::ui::viewer::ViewerState;

const READ_ONLY: &str = "This connection is read-only, so rows cannot be changed.";
const RESULT_NOT_EDITABLE: &str =
    "The result of a query cannot be changed. Open the table from the tree to change its rows.";
pub(super) const COMMIT_RUNNING: &str =
    "The changes are being committed. Press Ctrl-C to cancel that.";
const OUTDATED_ROWS: &str =
    "These rows are older than the last commit. Load them again before you change them.";
const COLUMNS_CHANGED: &str =
    "The columns of this table changed. Commit or undo the pending changes first.";
const ROW_DELETED: &str = "This row will be deleted. Press u to undo that.";
const NOTHING_TO_UNDO: &str = "There is no change to undo.";
const NOTHING_TO_COMMIT: &str = "There are no changes to commit.";
const LOST_WHILE_COMMITTING: &str = "the connection was lost";

/// What a key does with the rows of a preview.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RowAction {
    EditCell,
    InsertRow,
    DuplicateRow,
    DeleteRow,
    SetNull,
    Undo,
    Review,
}

/// What became of the pending changes that the user committed last.
#[derive(Default)]
pub(crate) enum CommitState {
    #[default]
    None,
    Running(RunningCommit),
    Done {
        rows: u64,
    },
    Failed(CommitError),
}

pub(crate) struct RunningCommit {
    request: RequestId,
    is_cancelling: bool,
    /// What the user wants to do after a success.
    leaving: Option<Leaving>,
}

/// A commit that waits for the approval of the user.
#[derive(Debug)]
pub(crate) struct CommitReview {
    pub script: ChangeScript,
    pub view: ViewerState,
    pub leaving: Option<Leaving>,
}

impl Workspace {
    pub fn pending_changes(&self) -> Option<&PendingChanges> {
        self.changes.as_ref().filter(|changes| !changes.is_empty())
    }

    pub fn is_committing(&self) -> bool {
        matches!(self.commit, CommitState::Running(_))
    }

    pub(super) fn change_rows(&mut self, action: RowAction) -> Option<Task> {
        if let Err(refusal) = self.try_to_change_rows(action) {
            self.notice = Some(refusal);
            return None;
        }
        (action == RowAction::Review).then_some(Task::ReviewChanges)
    }

    /// The error says why the action is not possible.
    fn try_to_change_rows(&mut self, action: RowAction) -> Result<(), Cow<'static, str>> {
        if self.read_only {
            return Err(READ_ONLY.into());
        }
        if self.is_committing() {
            return Err(COMMIT_RUNNING.into());
        }
        if action == RowAction::Review {
            return self.check_changes_are_complete();
        }
        if matches!(self.grid, GridContent::Result(_)) {
            return Err(RESULT_NOT_EDITABLE.into());
        }
        if action == RowAction::Undo {
            let is_undone = self.changes.as_mut().is_some_and(PendingChanges::undo);
            self.changes_changed();
            return is_undone.then_some(()).ok_or(NOTHING_TO_UNDO.into());
        }
        self.change_selected_row(action)
    }

    fn change_selected_row(&mut self, action: RowAction) -> Result<(), Cow<'static, str>> {
        let pending = self.pending_changes();
        let Some(preview) = self.preview() else {
            return Ok(());
        };
        let Some(page) = &preview.page else {
            return Ok(());
        };
        if page.is_outdated {
            return Err(OUTDATED_ROWS.into());
        }
        if pending.is_some_and(|changes| changes.columns != page.columns) {
            return Err(COLUMNS_CHANGED.into());
        }
        let (table, columns) = (preview.table.clone(), page.columns.clone());
        if action == RowAction::InsertRow {
            let cells = vec![NewCell::Unset; columns.len()];
            self.changes_of(table, columns).insert(cells);
            self.select_newest_row();
            return Ok(());
        }
        let Some(target) = page.selected_cell() else {
            return Ok(());
        };
        let is_new = matches!(target.row, RowRef::New(_));
        if !page.has_primary_key() && (!is_new || action == RowAction::DuplicateRow) {
            return Err(format!(
                "{table} has no primary key, so its rows cannot be told apart. Only o works, which \
                 adds a row."
            )
            .into());
        }
        if action == RowAction::DuplicateRow {
            if let Some(cells) = page.duplicate_of_selected_row() {
                self.changes_of(table, columns).insert(cells);
                self.select_newest_row();
            }
            return Ok(());
        }
        if pending.is_some_and(|changes| changes.is_deleted(&target.row)) {
            return Err(ROW_DELETED.into());
        }
        if action == RowAction::DeleteRow {
            self.changes_of(table, columns).delete(&target.row);
            self.changes_changed();
            return Ok(());
        }
        let Some(column) = page.selected_column().cloned() else {
            return Ok(());
        };
        if !column.is_writable() {
            return Err(format!("PostgreSQL generates the values of \"{}\".", column.name).into());
        }
        if action == RowAction::EditCell {
            let title = format!("{table}.{} ({})", column.name, column.type_name);
            self.viewer = None;
            self.cell_editor = Some(CellEditor::new(title, &column.type_name, target));
            return Ok(());
        }
        if !column.nullable {
            return Err(format!("\"{}\" does not allow NULL.", column.name).into());
        }
        let changes = self.changes_of(table, columns);
        changes.set_cell(&target.row, target.column, target.value, None);
        self.changes_changed();
        Ok(())
    }

    fn check_changes_are_complete(&mut self) -> Result<(), Cow<'static, str>> {
        let Some(changes) = self.pending_changes() else {
            return Err(NOTHING_TO_COMMIT.into());
        };
        let Some(MissingKey { new_row, column }) = changes.missing_key() else {
            return Ok(());
        };
        let message = format!(
            "A new row in {} needs a value for \"{}\", which is part of the primary key.",
            changes.table, changes.columns[column].name
        );
        if let Some(page) = self.shown_page() {
            page.grid.select_cell(new_row, column);
        }
        Err(message.into())
    }

    /// The changes to add to. Changes of another table must already be gone.
    fn changes_of(&mut self, table: TableRef, columns: Vec<ColumnInfo>) -> &mut PendingChanges {
        self.changes.take_if(|changes| {
            changes.is_empty() && (changes.table != table || changes.columns != columns)
        });
        self.changes
            .get_or_insert_with(|| PendingChanges::new(table, columns))
    }

    fn changes_changed(&mut self) {
        self.commit = CommitState::None;
        self.show_changes();
    }

    pub(super) fn show_changes(&mut self) {
        if let GridContent::Preview(preview) = &mut self.grid {
            let table = &preview.table;
            let changes = self.changes.as_ref();
            let changes = changes.filter(|changes| changes.table == *table);
            preview.show_changes(changes);
        }
    }

    /// New rows stand in front of the others, the newest one last.
    fn select_newest_row(&mut self) {
        self.changes_changed();
        let new_rows = self.pending_changes().map(PendingChanges::new_rows);
        let newest = new_rows.map_or(0, Iterator::count).saturating_sub(1);
        if let Some(page) = self.shown_page() {
            page.grid.select_cell(newest, page.grid.selected_column());
        }
    }

    fn shown_page(&mut self) -> Option<&mut LoadedPage> {
        self.preview_mut()?.page.as_mut()
    }

    pub fn perform_in_cell_editor(&mut self, action: CellEditorAction) {
        let end = self
            .cell_editor
            .as_mut()
            .and_then(|editor| editor.perform(action));
        match end {
            None => return,
            Some(CellEditorEnd::Unchanged) => {}
            Some(CellEditorEnd::Changed { target, new }) => {
                let Some(preview) = self.preview() else {
                    return;
                };
                let table = preview.table.clone();
                let columns = preview.page.as_ref().map(|page| page.columns.clone());
                let changes = self.changes_of(table, columns.unwrap_or_default());
                changes.set_cell(&target.row, target.column, target.value, Some(new));
                self.changes_changed();
            }
        }
        self.cell_editor = None;
    }

    /// `None` if there is nothing to commit. The notice then says why.
    pub(super) fn review(&mut self, leaving: Option<Leaving>) -> Option<CommitReview> {
        if let Err(problem) = self.try_to_change_rows(RowAction::Review) {
            self.notice = Some(problem);
            return None;
        }
        let changes = self.pending_changes()?;
        let count = change_count(changes.len());
        let title = format!("Commit {count} in {}?", changes.table);
        let script = changes.script();
        Some(CommitReview {
            view: ViewerState::exact(title, script.text()),
            script,
            leaving,
        })
    }

    pub(super) fn start_commit(&mut self, review: CommitReview) -> Vec<DbCommand> {
        // An exact count can take minutes, and the commit would wait for it.
        let mut commands = self.cancel_counting();
        let (request, command) = self.browse(BrowseQuery::Commit(review.script));
        self.commit = CommitState::Running(RunningCommit {
            request,
            is_cancelling: false,
            leaving: review.leaving,
        });
        commands.push(command);
        commands
    }

    /// The commit still answers after this.
    pub(super) fn cancel_commit(&mut self) -> Option<DbCommand> {
        match &mut self.commit {
            CommitState::Running(commit) if !commit.is_cancelling => {
                commit.is_cancelling = true;
                Some(DbCommand::CancelRequest(commit.request))
            }
            _ => None,
        }
    }

    /// Returns what the user wants to do next, if the commit succeeded.
    pub(super) fn commit_finished(
        &mut self,
        request: RequestId,
        result: Result<u64, CommitError>,
    ) -> (Vec<DbCommand>, Option<Leaving>) {
        if !matches!(&self.commit, CommitState::Running(commit) if commit.request == request) {
            return (Vec::new(), None);
        }
        self.notice = None;
        let state = match result {
            Ok(rows) => CommitState::Done { rows },
            Err(error) => CommitState::Failed(error),
        };
        let is_success = matches!(state, CommitState::Done { .. });
        let CommitState::Running(commit) = std::mem::replace(&mut self.commit, state) else {
            return (Vec::new(), None);
        };
        if !is_success {
            return (Vec::new(), None);
        }
        self.changes = None;
        (self.reload_after_commit(), commit.leaving)
    }

    /// The changes stay on the screen until the new rows replace them, so that no old value shows.
    fn reload_after_commit(&mut self) -> Vec<DbCommand> {
        let Some(preview) = self.preview_mut() else {
            return Vec::new();
        };
        preview.table_changed();
        let options = preview.requested_options();
        let page = preview.page.as_ref().map_or(0, |page| page.number);
        self.reload_rows(options, page)
    }

    /// The worker answers a commit before it reports a lost connection, so this is only a
    /// safeguard.
    pub(super) fn commit_lost(&mut self) {
        if self.is_committing() {
            let error = DbError::new(LOST_WHILE_COMMITTING);
            self.commit = CommitState::Failed(CommitError::OutcomeUnknown(error));
        }
    }

    pub(super) fn discard_changes(&mut self) {
        self.changes = None;
        self.changes_changed();
    }

    pub(super) fn copy_cell(&mut self) {
        let value = self.rows_mut().and_then(|grid| grid.selected_value());
        let Some(value) = value else {
            return;
        };
        let label = match value {
            Some(_) => "the cell",
            None => "a cell without a value",
        };
        let copy = ClipboardCommand::Copy {
            text: value.clone().unwrap_or_default(),
            label: label.to_owned(),
        };
        self.clipboard_commands.push(copy);
    }

    /// Copies the selected rows, or else the row of the selected cell.
    pub(super) fn copy_rows(&mut self) {
        let Some(grid) = self.rows_mut() else {
            return;
        };
        let copy = copy_of_selected_rows(grid);
        grid.stop_selecting_rows();
        self.clipboard_commands.extend(copy);
    }
}

fn copy_of_selected_rows(grid: &GridState) -> Option<ClipboardCommand> {
    let rows = grid.selected_rows();
    if rows.is_empty() {
        return None;
    }
    Some(ClipboardCommand::Copy {
        text: tab_separated(grid.columns(), rows),
        label: row_count(rows.len() as u64),
    })
}

/// Such as `1 change` or `3 changes`.
pub(crate) fn change_count(count: usize) -> String {
    let unit = if count == 1 { "change" } else { "changes" };
    format!("{count} {unit}")
}
