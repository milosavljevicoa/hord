use super::DbError;
use crate::sql::TransactionControl;

/// The transaction that the user opened in the editor session.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum TransactionStatus {
    /// Every statement commits by itself.
    #[default]
    None,
    Open,
    /// PostgreSQL rejects everything until the transaction ends.
    Failed,
}

impl TransactionStatus {
    /// The status after a statement ended. The driver does not pass on the status that PostgreSQL
    /// reports after each statement, so this follows the same rules.
    pub fn after<T>(
        self,
        control: Option<TransactionControl>,
        result: &Result<T, DbError>,
    ) -> Self {
        match (result, control) {
            (Ok(_), Some(TransactionControl::Begin | TransactionControl::EndAndBegin)) => {
                Self::Open
            }
            (Ok(_), Some(TransactionControl::RollbackToSavepoint)) => Self::Open,
            (Ok(_), Some(TransactionControl::End)) => Self::None,
            (Ok(_), None) => self,
            (Err(error), _) if !error.is_from_server() => self,
            // A failed commit rolls back, which also ends the transaction.
            (Err(_), Some(TransactionControl::End | TransactionControl::EndAndBegin)) => Self::None,
            (Err(_), _) if self == Self::None => Self::None,
            (Err(_), _) => Self::Failed,
        }
    }
}
