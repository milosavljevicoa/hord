use tokio_postgres::SimpleQueryMessage;

use super::DbError;
use super::session::{CancelSignal, Session};
use crate::sql::ChangeScript;

/// Why a commit did not succeed. Only `OutcomeUnknown` can have changed the database.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommitError {
    Cancelled,
    Statement {
        statement: String,
        error: Box<DbError>,
    },
    WrongRowCount {
        statement: String,
        rows: u64,
    },
    /// The connection ended after `COMMIT` was sent and before the server answered.
    OutcomeUnknown(DbError),
}

/// Returns how many rows changed. Every failure before `COMMIT` rolls everything back.
pub async fn run(
    session: &Session,
    script: &ChangeScript,
    cancel: &mut CancelSignal,
) -> Result<u64, CommitError> {
    if let Err(error) = change_rows(session, script, cancel).await {
        // This fails only if the connection is lost, and then the server rolls back by itself.
        let _ = session.roll_back().await;
        return Err(error);
    }
    session
        .send(ChangeScript::COMMIT, cancel)
        .await
        .map_err(|error| {
            if error.ends_session() {
                CommitError::OutcomeUnknown(error)
            } else {
                failed(ChangeScript::COMMIT, error, cancel)
            }
        })?;
    Ok(script.row_statements().len() as u64)
}

async fn change_rows(
    session: &Session,
    script: &ChangeScript,
    cancel: &mut CancelSignal,
) -> Result<(), CommitError> {
    session
        .use_standard_strings()
        .await
        .map_err(|error| failed(ChangeScript::BEGIN, error, cancel))?;
    session
        .query(ChangeScript::BEGIN, cancel)
        .await
        .map_err(|error| failed(ChangeScript::BEGIN, error, cancel))?;
    for statement in script.row_statements() {
        let messages = session
            .query(statement, cancel)
            .await
            .map_err(|error| failed(statement, error, cancel))?;
        let rows = affected_rows(&messages);
        if rows != 1 {
            return Err(CommitError::WrongRowCount {
                statement: statement.clone(),
                rows,
            });
        }
    }
    if cancel.is_requested() {
        return Err(CommitError::Cancelled);
    }
    Ok(())
}

fn failed(statement: &str, error: DbError, cancel: &CancelSignal) -> CommitError {
    if cancel.is_requested() && (error.is_cancelled_statement() || !error.is_from_server()) {
        return CommitError::Cancelled;
    }
    CommitError::Statement {
        statement: statement.to_owned(),
        error: Box::new(error),
    }
}

fn affected_rows(messages: &[SimpleQueryMessage]) -> u64 {
    messages
        .iter()
        .find_map(|message| match message {
            SimpleQueryMessage::CommandComplete(rows) => Some(*rows),
            _ => None,
        })
        .unwrap_or(0)
}
