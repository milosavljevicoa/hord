use pg_query::protobuf::{TransactionStmt, TransactionStmtKind};
use pg_query::{NodeEnum, NodeRef};

/// What `hord` must know about a statement before it runs. SQL that the parser rejects has none of
/// the properties; the server reports what is wrong with it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StatementFacts {
    /// Whether nothing is lost when the statement stops before its last row. A function that writes
    /// cannot be seen here.
    pub only_reads: bool,
    /// Whether it is an `INSERT`, `UPDATE`, `DELETE` or `MERGE`.
    pub changes_rows: bool,
    /// Whether it is a `COPY` whose data travels over the connection.
    pub copies_over_connection: bool,
    pub transaction: Option<TransactionControl>,
}

/// A statement that starts or ends a transaction, or repairs a failed one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransactionControl {
    Begin,
    End,
    /// `COMMIT AND CHAIN` or `ROLLBACK AND CHAIN`.
    EndAndBegin,
    RollbackToSavepoint,
}

pub fn inspect(statement: &str) -> StatementFacts {
    let Ok(parsed) = pg_query::parse(statement, pg_query::ParserOptions::default()) else {
        return StatementFacts::default();
    };
    let [statement] = parsed.protobuf.stmts.as_slice() else {
        return StatementFacts::default();
    };
    let node = statement.stmt.as_ref().and_then(|node| node.node.as_ref());
    let mut facts = StatementFacts {
        only_reads: node.is_some_and(only_reads),
        ..StatementFacts::default()
    };
    match node {
        Some(
            NodeEnum::InsertStmt(_)
            | NodeEnum::UpdateStmt(_)
            | NodeEnum::DeleteStmt(_)
            | NodeEnum::MergeStmt(_),
        ) => facts.changes_rows = true,
        Some(NodeEnum::CopyStmt(copy)) => {
            facts.copies_over_connection = copy.filename.is_empty() && !copy.is_program;
        }
        Some(NodeEnum::TransactionStmt(transaction)) => {
            facts.transaction = transaction_control(transaction);
        }
        _ => {}
    }
    facts
}

/// Whether it is a `SELECT`, `VALUES` or `TABLE` that neither creates a table nor changes rows.
pub(super) fn only_reads(statement: &NodeEnum) -> bool {
    matches!(statement, NodeEnum::SelectStmt(_))
        && statement.nodes().iter().all(|(node, ..)| match node {
            NodeRef::SelectStmt(select) => select.into_clause.is_none(),
            NodeRef::InsertStmt(_)
            | NodeRef::UpdateStmt(_)
            | NodeRef::DeleteStmt(_)
            | NodeRef::MergeStmt(_) => false,
            _ => true,
        })
}

fn transaction_control(statement: &TransactionStmt) -> Option<TransactionControl> {
    match statement.kind() {
        TransactionStmtKind::TransStmtBegin | TransactionStmtKind::TransStmtStart => {
            Some(TransactionControl::Begin)
        }
        TransactionStmtKind::TransStmtCommit | TransactionStmtKind::TransStmtRollback => {
            Some(if statement.chain {
                TransactionControl::EndAndBegin
            } else {
                TransactionControl::End
            })
        }
        TransactionStmtKind::TransStmtPrepare => Some(TransactionControl::End),
        TransactionStmtKind::TransStmtRollbackTo => Some(TransactionControl::RollbackToSavepoint),
        TransactionStmtKind::Undefined
        | TransactionStmtKind::TransStmtSavepoint
        | TransactionStmtKind::TransStmtRelease
        | TransactionStmtKind::TransStmtCommitPrepared
        | TransactionStmtKind::TransStmtRollbackPrepared => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_plain_reads_may_stop_early() {
        let reads = [
            "select 1",
            "-- note\nselect * from t for update",
            "values (1)",
            "table t",
            "with a as (select 1) select * from a",
            "select 1 union select 2",
        ];
        for sql in reads {
            assert!(inspect(sql).only_reads, "{sql}");
        }
        let others = [
            "insert into t values (1) returning *",
            "update t set a = 1 returning *",
            "delete from t returning *",
            "with a as (insert into t values (1) returning *) select * from a",
            "with t as (delete from t returning *) select * from t",
            "with a as (with b as (delete from t returning *) select * from b) select * from a",
            "select * from (with a as (update t set b = 1 returning *) select * from a) c",
            "select 1 as a into t",
            "select 1 as a into t union select 2",
            "explain analyze delete from t",
            "execute prepared",
            "show all",
            "selec 1",
            "select 1; select 2",
            "",
        ];
        for sql in others {
            assert!(!inspect(sql).only_reads, "{sql}");
        }
    }

    #[test]
    fn only_client_copies_use_the_connection() {
        for sql in [
            "copy t from stdin",
            "copy t (a) from stdin csv",
            "COPY (select 1) TO STDOUT",
        ] {
            assert!(inspect(sql).copies_over_connection, "{sql}");
        }
        for sql in [
            "copy t from '/tmp/file'",
            "copy t to program 'cat'",
            "select 'copy t from stdin'",
        ] {
            assert!(!inspect(sql).copies_over_connection, "{sql}");
        }
    }

    #[test]
    fn transaction_statements_are_recognised() {
        let cases = [
            ("begin", Some(TransactionControl::Begin)),
            (
                "start transaction read only",
                Some(TransactionControl::Begin),
            ),
            ("commit", Some(TransactionControl::End)),
            ("end", Some(TransactionControl::End)),
            ("abort", Some(TransactionControl::End)),
            ("prepare transaction 'a'", Some(TransactionControl::End)),
            ("rollback and chain", Some(TransactionControl::EndAndBegin)),
            (
                "rollback to a",
                Some(TransactionControl::RollbackToSavepoint),
            ),
            ("savepoint a", None),
            ("commit prepared 'a'", None),
            ("select 1", None),
        ];
        for (sql, expected) in cases {
            assert_eq!(inspect(sql).transaction, expected, "{sql}");
        }
    }
}
