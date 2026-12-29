use std::fmt;

use pg_query::protobuf::{AlterTableCmd, AlterTableType, CmdType, DefElem, ExplainStmt};
use pg_query::{NodeEnum, NodeRef};

use super::statement::only_reads;
use crate::APP_NAME;

const READ_ONLY_RULE: &str =
    "Only SELECT, VALUES, TABLE, SHOW and EXPLAIN of those can run on a read-only connection.";

/// What must be decided about a statement before it runs. A write inside a function that the
/// statement calls cannot be seen here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Safety {
    /// Whether it may run in read-only mode.
    pub read_only_allowed: bool,
    /// Why the user must confirm it. Empty for a statement that needs no confirmation.
    pub dangers: Vec<Danger>,
}

impl Safety {
    /// Why it may not run in read-only mode.
    pub fn read_only_refusal(&self) -> Option<String> {
        if self.read_only_allowed {
            return None;
        }
        let parser_error = self
            .dangers
            .iter()
            .find(|danger| matches!(danger, Danger::Unparsable(_)));
        Some(parser_error.map_or_else(|| READ_ONLY_RULE.into(), Danger::to_string))
    }
}

/// A reason to ask before a statement runs. `Display` gives the text for the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Danger {
    Delete,
    MergeWithDelete,
    UpdateWithoutWhere,
    Drop,
    Truncate,
    AlterThatDrops,
    DoBlock,
    /// Holds the error of the parser.
    Unparsable(String),
}

impl fmt::Display for Danger {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let reason = match self {
            Self::Delete => "DELETE removes rows.",
            Self::MergeWithDelete => "This MERGE can delete rows.",
            Self::UpdateWithoutWhere => "UPDATE without WHERE changes every row.",
            Self::Drop => "DROP removes the object and what it contains.",
            Self::Truncate => "TRUNCATE removes every row.",
            Self::AlterThatDrops => "This ALTER drops a part of the object.",
            Self::DoBlock => return write!(f, "{APP_NAME} cannot see what a DO block does."),
            Self::Unparsable(error) => {
                return write!(f, "{APP_NAME} cannot parse this SQL: {error}");
            }
        };
        f.write_str(reason)
    }
}

/// Expects one statement. Several are never allowed in read-only mode.
pub fn classify(statement: &str) -> Safety {
    let parsed = match pg_query::parse(statement, pg_query::ParserOptions::default()) {
        Ok(parsed) => parsed.protobuf,
        Err(error) => {
            return Safety {
                read_only_allowed: false,
                dangers: vec![Danger::Unparsable(parser_message(error))],
            };
        }
    };
    let statements: Vec<_> = parsed
        .stmts
        .iter()
        .filter_map(|statement| statement.stmt.as_ref()?.node.as_ref())
        .collect();
    let mut dangers = Vec::new();
    for danger in statements
        .iter()
        .flat_map(|statement| dangers_in(statement))
    {
        if !dangers.contains(&danger) {
            dangers.push(danger);
        }
    }
    Safety {
        read_only_allowed: matches!(statements[..], [statement] if is_allowed_read(statement)),
        dangers,
    }
}

fn parser_message(error: pg_query::Error) -> String {
    match error {
        pg_query::Error::Parse(message) => message,
        // The parser accepts it, but its answer exceeds the depth that the protobuf decoder reads.
        pg_query::Error::Decode(_) => "expressions are nested too deeply".into(),
        other => other.to_string(),
    }
}

fn is_allowed_read(statement: &NodeEnum) -> bool {
    match statement {
        NodeEnum::VariableShowStmt(_) => true,
        NodeEnum::ExplainStmt(explain) => explained(explain).is_some_and(only_reads),
        other => only_reads(other),
    }
}

/// `nodes` does not visit every expression. That hides nothing, because PostgreSQL rejects a
/// `WITH` that changes data anywhere below the top level of a statement.
fn dangers_in(statement: &NodeEnum) -> Vec<Danger> {
    let inner = match statement {
        NodeEnum::ExplainStmt(explain) if !executes(explain) => return Vec::new(),
        NodeEnum::ExplainStmt(explain) => explained(explain),
        NodeEnum::PrepareStmt(prepare) => {
            prepare.query.as_ref().and_then(|query| query.node.as_ref())
        }
        other => {
            let nodes = other.nodes().into_iter();
            return nodes.filter_map(|(node, ..)| danger_of(node)).collect();
        }
    };
    inner.map(dangers_in).unwrap_or_default()
}

fn danger_of(node: NodeRef) -> Option<Danger> {
    match node {
        NodeRef::DeleteStmt(_) => Some(Danger::Delete),
        NodeRef::MergeWhenClause(clause) if clause.command_type() == CmdType::CmdDelete => {
            Some(Danger::MergeWithDelete)
        }
        NodeRef::UpdateStmt(update) if update.where_clause.is_none() => {
            Some(Danger::UpdateWithoutWhere)
        }
        NodeRef::DropStmt(_)
        | NodeRef::DropdbStmt(_)
        | NodeRef::DropRoleStmt(_)
        | NodeRef::DropOwnedStmt(_)
        | NodeRef::DropTableSpaceStmt(_)
        | NodeRef::DropUserMappingStmt(_)
        | NodeRef::DropSubscriptionStmt(_) => Some(Danger::Drop),
        NodeRef::TruncateStmt(_) => Some(Danger::Truncate),
        NodeRef::AlterTableStmt(alter) => alter
            .cmds
            .iter()
            .any(|command| {
                matches!(&command.node, Some(NodeEnum::AlterTableCmd(command)) if drops(command))
            })
            .then_some(Danger::AlterThatDrops),
        NodeRef::DoStmt(_) => Some(Danger::DoBlock),
        _ => None,
    }
}

/// Whether the SQL of the command says `DROP`.
fn drops(command: &AlterTableCmd) -> bool {
    match command.subtype() {
        AlterTableType::AtDropColumn
        | AlterTableType::AtDropConstraint
        | AlterTableType::AtDropNotNull
        | AlterTableType::AtDropExpression
        | AlterTableType::AtDropIdentity => true,
        // `DROP DEFAULT` is the same command as `SET DEFAULT`, without a value.
        AlterTableType::AtColumnDefault => command.def.is_none(),
        _ => false,
    }
}

fn explained(explain: &ExplainStmt) -> Option<&NodeEnum> {
    explain.query.as_ref()?.node.as_ref()
}

/// Whether it is an `EXPLAIN ANALYZE`, which runs the statement.
fn executes(explain: &ExplainStmt) -> bool {
    explain.options.iter().any(|option| match &option.node {
        Some(NodeEnum::DefElem(option)) => option.defname == "analyze" && !is_off(option),
        _ => false,
    })
}

/// Only for a value that PostgreSQL certainly reads as false.
fn is_off(option: &DefElem) -> bool {
    match option.arg.as_ref().and_then(|value| value.node.as_ref()) {
        Some(NodeEnum::Integer(value)) => value.ival == 0,
        Some(NodeEnum::String(value)) => {
            ["false", "off"].contains(&value.sval.to_ascii_lowercase().as_str())
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const READS: &[&str] = &[
        "select 1",
        "-- note\nselect * from t where a = 1",
        "select 'delete from t; drop table t'",
        "values (1), (2)",
        "table t",
        "show work_mem",
        "show all",
        "with a as (select 1) select * from a",
        "select 1 union all select 2",
        "explain select 1",
        "explain analyze select 1",
        "explain (analyze, buffers) with a as (select 1) table a",
        "explain (analyze off) values (1)",
        "select writes_in_a_function()",
    ];

    /// Blocked in read-only mode, and otherwise run without a question.
    const HARMLESS_WRITES: &[&str] = &[
        "insert into t values (1)",
        "insert into t values (1) on conflict (a) do update set a = 2",
        "update t set a = 1 where b = 2",
        "with a as (insert into t values (1) returning *) select * from a",
        "with a as (update t set a = 1 where b = 2 returning *) select * from a",
        "merge into t using s on t.a = s.a when matched then update set b = 1",
        "select 1 as a into t",
        "select 1 as a into t union select 2",
        "with a as (select 1) select * into t from a",
        "explain select 1 as a into t",
        "explain insert into t values (1)",
        "explain analyze insert into t values (1)",
        "explain delete from t",
        "explain (analyze false) delete from t",
        "explain (analyze 0) delete from t",
        "explain create table a as select 1",
        "explain execute p",
        "create table t (a int)",
        "create table t as select 1",
        "create view v as select 1",
        "create function f() returns int language sql begin atomic; delete from t; select 1; end",
        "create rule r as on insert to t do also delete from s",
        "alter table t add column a int",
        "alter table t alter column a set default 1",
        "set work_mem = '1MB'",
        "set transaction read write",
        "reset all",
        "begin",
        "begin read write",
        "start transaction",
        "commit",
        "rollback",
        "savepoint a",
        "copy t to stdout",
        "copy t from stdin",
        "copy (select 1) to '/tmp/file'",
        "call p()",
        "prepare p as select 1",
        "execute p",
        "deallocate p",
        "declare c cursor for select 1",
        "fetch c",
        "lock table t",
        "grant select on t to me",
        "vacuum t",
        "refresh materialized view m",
        "notify a",
        "listen a",
        "discard all",
        "checkpoint",
        "",
        "-- only a comment",
        "select 1; select 2",
    ];

    fn dangerous() -> Vec<(&'static str, Danger)> {
        vec![
            ("delete from t", Danger::Delete),
            ("delete from t where a = 1", Danger::Delete),
            (
                "with a as (delete from t returning *) select * from a",
                Danger::Delete,
            ),
            (
                "with t as (delete from t returning *) select * from t",
                Danger::Delete,
            ),
            (
                "with a as (delete from t returning *) insert into s table a",
                Danger::Delete,
            ),
            (
                "insert into s with a as (delete from t returning *) table a",
                Danger::Delete,
            ),
            (
                "with a as (with b as (delete from t returning *) table b) table a",
                Danger::Delete,
            ),
            ("explain analyze delete from t", Danger::Delete),
            ("explain (analyze) delete from t", Danger::Delete),
            ("explain (analyze 'on') delete from t", Danger::Delete),
            ("explain (analyse true) delete from t", Danger::Delete),
            (
                "explain (analyze off, analyze) delete from t",
                Danger::Delete,
            ),
            (
                "explain analyze with a as (delete from t returning *) table a",
                Danger::Delete,
            ),
            ("prepare p as delete from t", Danger::Delete),
            (
                "prepare p as with a as (delete from t returning *) table a",
                Danger::Delete,
            ),
            (
                "create table s as with a as (delete from t returning *) table a",
                Danger::Delete,
            ),
            (
                "copy (delete from t returning *) to '/tmp/file'",
                Danger::Delete,
            ),
            ("select 1; delete from t", Danger::Delete),
            (
                "merge into t using s on t.a = s.a when matched then delete",
                Danger::MergeWithDelete,
            ),
            ("update t set a = 1", Danger::UpdateWithoutWhere),
            (
                "update t set a = s.a from s returning *",
                Danger::UpdateWithoutWhere,
            ),
            (
                "with a as (update t set a = 1 returning *) table a",
                Danger::UpdateWithoutWhere,
            ),
            (
                "with a as (select 1 where true) update t set a = 1",
                Danger::UpdateWithoutWhere,
            ),
            (
                "explain analyze update t set a = 1",
                Danger::UpdateWithoutWhere,
            ),
            (
                "prepare p as update t set a = 1",
                Danger::UpdateWithoutWhere,
            ),
            ("drop table t", Danger::Drop),
            ("drop table if exists t cascade", Danger::Drop),
            ("drop schema s", Danger::Drop),
            ("drop function f()", Danger::Drop),
            ("drop index concurrently i", Danger::Drop),
            ("drop policy p on t", Danger::Drop),
            ("drop database d", Danger::Drop),
            ("drop role r", Danger::Drop),
            ("drop owned by r", Danger::Drop),
            ("drop tablespace s", Danger::Drop),
            ("drop subscription s", Danger::Drop),
            ("drop user mapping for r server s", Danger::Drop),
            ("truncate t", Danger::Truncate),
            ("truncate table t, s cascade", Danger::Truncate),
            ("alter table t drop column a", Danger::AlterThatDrops),
            (
                "alter table t add column b int, drop a",
                Danger::AlterThatDrops,
            ),
            ("alter table t drop constraint c", Danger::AlterThatDrops),
            (
                "alter table t alter column a drop not null",
                Danger::AlterThatDrops,
            ),
            (
                "alter table t alter column a drop default",
                Danger::AlterThatDrops,
            ),
            (
                "alter table t alter column a drop identity",
                Danger::AlterThatDrops,
            ),
            (
                "alter table t alter column a drop expression",
                Danger::AlterThatDrops,
            ),
            ("do $$ begin delete from t; end $$", Danger::DoBlock),
            ("do language plpgsql $$ begin null; end $$", Danger::DoBlock),
            (
                "selec 1",
                Danger::Unparsable("syntax error at or near \"selec\"".into()),
            ),
            (
                "select 'open",
                Danger::Unparsable("unterminated quoted string at or near \"'open\"".into()),
            ),
        ]
    }

    #[test]
    fn only_reads_are_allowed_in_read_only_mode() {
        for sql in READS {
            let expected = Safety {
                read_only_allowed: true,
                dangers: Vec::new(),
            };
            assert_eq!(classify(sql), expected, "{sql}");
        }
    }

    #[test]
    fn harmless_writes_are_blocked_but_need_no_confirmation() {
        for sql in HARMLESS_WRITES {
            let expected = Safety {
                read_only_allowed: false,
                dangers: Vec::new(),
            };
            assert_eq!(classify(sql), expected, "{sql}");
        }
    }

    #[test]
    fn dangerous_statements_are_blocked_and_need_confirmation() {
        for (sql, danger) in dangerous() {
            let expected = Safety {
                read_only_allowed: false,
                dangers: vec![danger],
            };
            assert_eq!(classify(sql), expected, "{sql}");
        }
    }

    #[test]
    fn every_danger_of_a_statement_is_found_once() {
        let sql = "with a as (delete from t returning *), b as (delete from s returning *)
            update u set a = 1";
        let dangers = classify(sql).dangers;
        assert_eq!(dangers.len(), 2, "{dangers:?}");
        assert!(dangers.contains(&Danger::Delete));
        assert!(dangers.contains(&Danger::UpdateWithoutWhere));
    }

    #[test]
    fn sql_that_is_too_deep_or_not_text_counts_as_unparsable() {
        let deep = format!("select {}1", "1 + ".repeat(100));
        let too_deep = Danger::Unparsable("expressions are nested too deeply".into());
        assert_eq!(classify(&deep).dangers, [too_deep]);
        for sql in [&deep, &deep.repeat(50), "select '\0'"] {
            let safety = classify(sql);
            assert!(!safety.read_only_allowed);
            assert!(matches!(safety.dangers[..], [Danger::Unparsable(_)]));
        }
    }
}
