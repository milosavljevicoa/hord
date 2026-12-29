use std::error::Error;
use std::fmt;

use tokio_postgres::error::{ErrorPosition, SqlState};

/// An error to show to the user. Only errors that the server reports carry the optional fields.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DbError {
    pub message: String,
    pub detail: Option<String>,
    pub hint: Option<String>,
    pub sqlstate: Option<String>,
    /// One-based character position in the statement that was sent.
    pub position: Option<u32>,
}

impl DbError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            ..Self::default()
        }
    }

    pub fn is_wrong_password(&self) -> bool {
        self.sqlstate.as_deref() == Some(SqlState::INVALID_PASSWORD.code())
    }

    /// Whether PostgreSQL rejected the statement because an earlier one failed the transaction.
    pub fn is_failed_transaction(&self) -> bool {
        self.sqlstate.as_deref() == Some(SqlState::IN_FAILED_SQL_TRANSACTION.code())
    }

    /// Other errors come from the driver or from `hord` itself.
    pub fn is_from_server(&self) -> bool {
        self.sqlstate.is_some()
    }

    /// Whether the session ended, so that the server could not say more about the statement.
    pub fn ends_session(&self) -> bool {
        const OPERATOR_INTERVENTION: &str = "57P";
        const CONNECTION_EXCEPTION: &str = "08";
        self.sqlstate.as_deref().is_none_or(|code| {
            code.starts_with(OPERATOR_INTERVENTION) || code.starts_with(CONNECTION_EXCEPTION)
        })
    }

    pub fn is_cancelled_statement(&self) -> bool {
        self.sqlstate.as_deref() == Some(SqlState::QUERY_CANCELED.code())
    }
}

impl fmt::Display for DbError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl Error for DbError {}

impl From<tokio_postgres::Error> for DbError {
    fn from(error: tokio_postgres::Error) -> Self {
        let Some(server_error) = error.as_db_error() else {
            return Self::new(message_with_causes(&error));
        };
        Self {
            message: server_error.message().to_owned(),
            detail: server_error.detail().map(str::to_owned),
            hint: server_error.hint().map(str::to_owned),
            sqlstate: Some(server_error.code().code().to_owned()),
            position: match server_error.position() {
                Some(ErrorPosition::Original(position)) => Some(*position),
                Some(ErrorPosition::Internal { .. }) | None => None,
            },
        }
    }
}

/// The driver's own message is only a category such as "error connecting to server".
fn message_with_causes(error: &dyn Error) -> String {
    let mut message = error.to_string();
    let mut cause = error.source();
    while let Some(error) = cause {
        let text = error.to_string();
        if !message.contains(&text) {
            message = format!("{message}: {text}");
        }
        cause = error.source();
    }
    message
}
