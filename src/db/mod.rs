mod browse;
pub mod catalog;
mod commit;
pub mod error;
mod query;
pub mod session;
mod structure;
pub mod target;
mod tls;
mod transaction;
mod worker;

use std::fmt;
use std::time::Duration;

use crate::config::ConnectionSpec;

pub use browse::{BrowseQuery, PAGE_SIZE, PreviewOptions, PreviewPage, Sort, SortDirection};
pub use catalog::{ColumnInfo, DatabaseNames, Schema, TableNames, TableRef, TextRow};
pub use commit::CommitError;
pub use error::DbError;
pub use query::{
    MAX_RESULT_MEGABYTES, MAX_RESULT_ROWS, Outcome, QueryEvent, QueryLimits, RESULT_PAGE_SIZE,
    ResultColumn, ResultEnd,
};
pub use session::{SessionKind, Sessions};
pub use structure::{Listing, TableStructure};
pub use transaction::TransactionStatus;
pub use worker::{spawn_worker, spawn_worker_with};

/// Identifies one attempt to connect, so that late events of an abandoned attempt can be ignored.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AttemptId(u64);

impl AttemptId {
    pub fn next(self) -> Self {
        Self(self.0 + 1)
    }
}

/// Identifies one request to the database, so that late replies to an abandoned one can be ignored.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RequestId(u64);

impl RequestId {
    pub fn next(self) -> Self {
        Self(self.0 + 1)
    }
}

/// A password that the user typed. It is never printed.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Password(String);

impl Password {
    pub fn new(text: impl Into<String>) -> Self {
        Self(text.into())
    }

    pub fn push(&mut self, character: char) {
        self.0.push(character);
    }

    pub fn pop(&mut self) {
        self.0.pop();
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }

    pub fn char_count(&self) -> usize {
        self.0.chars().count()
    }

    fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Password {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Password(***)")
    }
}

/// A message that PostgreSQL sends beside the results, such as a warning.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerNotice {
    pub severity: String,
    pub message: String,
}

/// Work that the interface asks the database worker to do.
#[derive(Debug, PartialEq)]
pub enum DbCommand {
    /// Replaces the current connection and any attempt in progress.
    Connect {
        attempt: AttemptId,
        spec: ConnectionSpec,
        password: Option<Password>,
    },
    CancelConnect,
    /// Runs on the browse session, after the requests that were sent earlier.
    Browse {
        request: RequestId,
        query: BrowseQuery,
    },
    /// Runs on the editor session, after closing a paused query. Another query may not be running.
    RunQuery {
        request: RequestId,
        statements: Vec<String>,
    },
    /// Continues a paused query.
    LoadMoreRows(RequestId),
    /// Ends a paused query. Inside a transaction, the server still runs it to the end.
    CloseQuery(RequestId),
    /// The request may still be answered, for example when it has already finished.
    CancelRequest(RequestId),
}

/// What the database worker reports back.
#[derive(Debug)]
pub enum DbEvent {
    Connected {
        attempt: AttemptId,
        database: String,
    },
    PasswordRequired {
        attempt: AttemptId,
    },
    ConnectFailed {
        attempt: AttemptId,
        error: DbError,
    },
    ConnectionLost {
        attempt: AttemptId,
        error: DbError,
    },
    TablesListed {
        request: RequestId,
        result: Result<Vec<Schema>, DbError>,
    },
    NamesLoaded {
        request: RequestId,
        result: Result<DatabaseNames, DbError>,
    },
    PageLoaded {
        request: RequestId,
        result: Result<PreviewPage, DbError>,
    },
    RowsCounted {
        request: RequestId,
        result: Result<u64, DbError>,
    },
    StructureLoaded {
        request: RequestId,
        result: Result<TableStructure, DbError>,
    },
    /// Always follows a `BrowseQuery::Commit`, also when it is cancelled or the connection is lost.
    /// The number of rows is what the commit affected.
    Committed {
        request: RequestId,
        result: Result<u64, CommitError>,
    },
    Query {
        request: RequestId,
        event: QueryEvent,
    },
    /// Once for each statement that was not refused, when it ends or pauses for the first time.
    StatementRan {
        request: RequestId,
        outcome: Outcome,
        elapsed: Duration,
    },
    Notice(ServerNotice),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connect_command_debug_hides_passwords() {
        let command = DbCommand::Connect {
            attempt: AttemptId::default(),
            spec: ConnectionSpec {
                name: None,
                url: "postgres://me:secret@host/db".into(),
                read_only: false,
            },
            password: Some(Password::new("secret")),
        };
        let debug = format!("{command:?}");
        assert!(!debug.contains("secret"), "{debug}");
    }
}
