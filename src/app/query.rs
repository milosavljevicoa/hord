use std::collections::VecDeque;
use std::time::Duration;

use super::editor::Script;
use crate::db::{DbError, Outcome, RequestId, ResultColumn, ResultEnd, ServerNotice};
use crate::ui::grid::GridState;
use crate::ui::viewer::ViewerState;

/// More rows load when the selection is this close to the last loaded row.
const ROWS_LEFT_BEFORE_LOADING: usize = 100;
const MAX_SHOWN_NOTICES: usize = 3;

/// The latest run of statements from the editor.
pub(crate) struct Execution {
    pub request: RequestId,
    pub script: Script,
    /// The index of the statement that started last.
    pub statement: usize,
    /// How many rows that statement returned so far.
    loaded_rows: u64,
    /// When that statement started, in `elapsed`, until the history gets it.
    unrecorded_since: Option<Duration>,
    pub state: ExecutionState,
    /// Counted in ticks while the query runs, and then replaced by what the worker measured.
    pub elapsed: Duration,
}

/// A started statement that is not in the history yet.
pub(crate) struct UnrecordedStatement {
    pub sql: String,
    pub loaded_rows: u64,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ExecutionState {
    Running,
    /// More rows wait on the server.
    Paused,
    Finished(Outcome),
}

impl Execution {
    pub fn new(request: RequestId, script: Script) -> Self {
        Self {
            request,
            script,
            statement: 0,
            loaded_rows: 0,
            unrecorded_since: None,
            state: ExecutionState::Running,
            elapsed: Duration::ZERO,
        }
    }

    pub fn start_statement(&mut self, index: usize) {
        self.statement = index;
        self.loaded_rows = 0;
        self.unrecorded_since = Some(self.elapsed);
    }

    pub fn count_loaded_rows(&mut self, count: usize) {
        self.loaded_rows += count as u64;
    }

    /// How long the statement that started last runs, counted in ticks.
    pub fn statement_elapsed(&self) -> Duration {
        let since = self.unrecorded_since.unwrap_or(self.elapsed);
        self.elapsed.saturating_sub(since)
    }

    /// The statement that started last, but only once.
    pub fn take_unrecorded(&mut self) -> Option<UnrecordedStatement> {
        self.unrecorded_since.take()?;
        let sql = self.script.statement_texts().nth(self.statement)?;
        Some(UnrecordedStatement {
            sql: sql.to_owned(),
            loaded_rows: self.loaded_rows,
        })
    }

    pub fn is_running(&self) -> bool {
        self.state == ExecutionState::Running
    }

    pub fn is_paused(&self) -> bool {
        self.state == ExecutionState::Paused
    }

    pub fn error(&self) -> Option<&DbError> {
        match &self.state {
            ExecutionState::Finished(Outcome::Failed(error)) => Some(error),
            _ => None,
        }
    }

    /// Where the error is, as a byte offset into the text of the script.
    pub fn error_offset(&self) -> Option<usize> {
        let characters_before = self.error()?.position?.checked_sub(1)?;
        let span = self.script.statements.get(self.statement)?;
        let statement = &self.script.text[span.start..span.end];
        let offset = statement
            .char_indices()
            .nth(characters_before as usize)
            .map_or(statement.len(), |(offset, _)| offset);
        Some(span.start + offset)
    }
}

/// The rows of the last statement that returned any.
pub(crate) struct QueryResult {
    pub request: RequestId,
    pub columns: Vec<ResultColumn>,
    pub grid: GridState,
    pub end: LoadingEnd,
}

/// Why no more rows load.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LoadingEnd {
    NotYet,
    Complete,
    LimitReached,
    /// The query was closed, cancelled or failed.
    Closed,
}

impl QueryResult {
    pub fn new(request: RequestId, columns: Vec<ResultColumn>) -> Self {
        let names = columns.iter().map(|column| column.name.clone()).collect();
        Self {
            request,
            columns,
            grid: GridState::new(names, Vec::new()),
            end: LoadingEnd::NotYet,
        }
    }

    pub fn ended(&mut self, end: ResultEnd) {
        self.end = match end {
            ResultEnd::Complete => LoadingEnd::Complete,
            ResultEnd::LimitReached => LoadingEnd::LimitReached,
        };
    }

    pub fn close(&mut self) {
        if self.end == LoadingEnd::NotYet {
            self.end = LoadingEnd::Closed;
        }
    }

    pub fn view_selected_cell(&self) -> Option<ViewerState> {
        let value = self.grid.selected_value()?;
        let column = self.columns.get(self.grid.selected_column())?;
        let type_name = column.type_name.as_deref();
        Some(ViewerState::new(&column.name, type_name, value))
    }

    pub fn is_near_the_end(&self) -> bool {
        self.grid.selected_row() + ROWS_LEFT_BEFORE_LOADING >= self.grid.rows().len()
    }
}

/// The newest messages of the server since the last run.
#[derive(Default)]
pub(crate) struct ServerNotices {
    pub shown: VecDeque<ServerNotice>,
    pub hidden_count: usize,
}

impl ServerNotices {
    pub fn add(&mut self, notice: ServerNotice) {
        if self.shown.len() == MAX_SHOWN_NOTICES {
            self.shown.pop_front();
            self.hidden_count += 1;
        }
        self.shown.push_back(notice);
    }
}
