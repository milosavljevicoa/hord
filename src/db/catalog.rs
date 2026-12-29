use std::fmt;

use tokio_postgres::{SimpleQueryMessage, SimpleQueryRow};

use super::DbError;
use super::session::{CancelSignal, Session};
use crate::sql::{quote_identifier, quote_literal};

/// A row as PostgreSQL's own text output. `None` is `NULL`.
pub type TextRow = Vec<Option<String>>;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TableRef {
    pub schema: String,
    pub name: String,
}

impl TableRef {
    pub fn new(schema: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            schema: schema.into(),
            name: name.into(),
        }
    }

    pub fn quoted(&self) -> String {
        format!(
            "{}.{}",
            quote_identifier(&self.schema),
            quote_identifier(&self.name)
        )
    }

    /// An expression for the table's OID. The server reports an error if the table does not exist.
    pub(super) fn oid(&self) -> String {
        format!("{}::pg_catalog.regclass", quote_literal(&self.quoted()))
    }
}

/// For people to read. Use `quoted` in SQL.
impl fmt::Display for TableRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}", self.schema, self.name)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Schema {
    pub name: String,
    pub tables: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColumnInfo {
    pub name: String,
    pub type_name: String,
    pub nullable: bool,
    /// Includes identity columns, but not generated ones.
    pub has_default: bool,
    pub is_primary_key: bool,
    pub is_generated: bool,
    pub is_identity_always: bool,
    /// Whether `column = 'literal'` compares whole values. `json` has no equality, and `box`
    /// compares only areas.
    pub has_equality: bool,
}

impl ColumnInfo {
    /// Whether PostgreSQL lets the user write a value.
    pub fn is_writable(&self) -> bool {
        !self.is_generated && !self.is_identity_always
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableColumns {
    pub columns: Vec<ColumnInfo>,
    /// Column names in the order of the key, which can differ from the order of the columns.
    pub primary_key: Vec<String>,
}

/// The names that the editor can suggest.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DatabaseNames {
    pub schemas: Vec<String>,
    pub tables: Vec<TableNames>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableNames {
    pub table: TableRef,
    /// Whether SQL finds the table without its schema.
    pub is_in_search_path: bool,
    pub columns: Vec<String>,
}

const SCHEMAS_WITH_TABLES: &str = "pg_catalog.pg_namespace n
    left join pg_catalog.pg_class c
        on c.relnamespace = n.oid and c.relkind in ('r', 'p') and not c.relispartition";
const IS_USER_SCHEMA: &str = "n.nspname not in ('pg_catalog', 'information_schema', 'pg_toast')
    and n.nspname !~ '^pg_(toast_)?temp_'";

/// Looks inside domains and arrays. The equality that belongs to the default order of a type is the
/// one that compares whole values. Enumerations and ranges have such an order as families, and
/// `varchar` and `cidr` use the order of `text` and `inet`.
const HAS_EQUALITY: &str = "exists (
    with recursive part(type) as (
        select a.atttypid
        union all
        select case when t.typtype = 'd' then t.typbasetype else t.typelem end
        from part join pg_catalog.pg_type t on t.oid = part.type
        where t.typtype = 'd' or t.typoutput = 'pg_catalog.array_out'::pg_catalog.regproc
    )
    select from part join pg_catalog.pg_type t on t.oid = part.type
    where t.typtype in ('e', 'r', 'm')
        or t.oid in ('pg_catalog.varchar'::pg_catalog.regtype, 'pg_catalog.cidr'::pg_catalog.regtype)
        or t.typtype = 'b' and exists (
            select from pg_catalog.pg_opclass o join pg_catalog.pg_am m on m.oid = o.opcmethod
            where m.amname = 'btree' and o.opcdefault and o.opcintype = t.oid
        )
)";

pub async fn list_tables(
    session: &Session,
    cancel: &mut CancelSignal,
) -> Result<Vec<Schema>, DbError> {
    let sql = format!(
        "select n.nspname, c.relname
        from {SCHEMAS_WITH_TABLES}
        where {IS_USER_SCHEMA}
        order by n.nspname, c.relname"
    );
    let mut schemas: Vec<Schema> = Vec::new();
    for row in text_rows(session.query(&sql, cancel).await?)? {
        let [schema, table] = into_fields(row)?;
        let schema = required(schema)?;
        if schemas.last().is_none_or(|last| last.name != schema) {
            schemas.push(Schema {
                name: schema,
                tables: Vec::new(),
            });
        }
        if let Some(schema) = schemas.last_mut() {
            schema.tables.extend(table);
        }
    }
    Ok(schemas)
}

pub async fn database_names(
    session: &Session,
    cancel: &mut CancelSignal,
) -> Result<DatabaseNames, DbError> {
    let sql = format!(
        "select n.nspname, c.relname, pg_catalog.pg_table_is_visible(c.oid), a.attname
        from {SCHEMAS_WITH_TABLES}
        left join pg_catalog.pg_attribute a
            on a.attrelid = c.oid and a.attnum > 0 and not a.attisdropped
        where {IS_USER_SCHEMA}
        order by n.nspname, c.relname, a.attnum"
    );
    let mut names = DatabaseNames::default();
    for row in text_rows(session.query(&sql, cancel).await?)? {
        let [schema, table, is_in_search_path, column] = into_fields(row)?;
        let schema = required(schema)?;
        if names.schemas.last() != Some(&schema) {
            names.schemas.push(schema.clone());
        }
        let Some(table) = table else {
            continue;
        };
        let table = TableRef::new(schema, table);
        if names.tables.last().is_none_or(|last| last.table != table) {
            names.tables.push(TableNames {
                table,
                is_in_search_path: is_true(is_in_search_path),
                columns: Vec::new(),
            });
        }
        if let Some(table) = names.tables.last_mut() {
            table.columns.extend(column);
        }
    }
    Ok(names)
}

pub async fn table_columns(
    session: &Session,
    table: &TableRef,
    cancel: &mut CancelSignal,
) -> Result<TableColumns, DbError> {
    // A key can carry extra columns (`INCLUDE`), which follow the first `indnkeyatts`.
    let sql = format!(
        "select a.attname,
            pg_catalog.format_type(a.atttypid, a.atttypmod),
            not a.attnotnull,
            (a.atthasdef and a.attgenerated = '') or a.attidentity <> '',
            a.attgenerated <> '',
            a.attidentity = 'a',
            k.position,
            {HAS_EQUALITY}
        from pg_catalog.pg_attribute a
        left join (
            select key.attnum, key.position
            from pg_catalog.pg_index i,
                pg_catalog.unnest(i.indkey::pg_catalog.int2[]) with ordinality as key(attnum, position)
            where i.indrelid = {oid} and i.indisprimary and key.position <= i.indnkeyatts
        ) k on k.attnum = a.attnum
        where a.attrelid = {oid} and a.attnum > 0 and not a.attisdropped
        order by a.attnum",
        oid = table.oid()
    );
    let mut columns = Vec::new();
    let mut key = Vec::new();
    for row in text_rows(session.query(&sql, cancel).await?)? {
        let [
            name,
            type_name,
            nullable,
            has_default,
            generated,
            identity_always,
            position,
            has_equality,
        ] = into_fields(row)?;
        let name = required(name)?;
        let is_primary_key = position.is_some();
        if let Some(position) = position {
            key.push((parse::<u32>(&position)?, name.clone()));
        }
        columns.push(ColumnInfo {
            name,
            type_name: required(type_name)?,
            nullable: is_true(nullable),
            has_default: is_true(has_default),
            is_primary_key,
            is_generated: is_true(generated),
            is_identity_always: is_true(identity_always),
            has_equality: is_true(has_equality),
        });
    }
    key.sort();
    Ok(TableColumns {
        columns,
        primary_key: key.into_iter().map(|(_, name)| name).collect(),
    })
}

/// `None` if PostgreSQL has never counted the table.
pub async fn estimated_rows(
    session: &Session,
    table: &TableRef,
    cancel: &mut CancelSignal,
) -> Result<Option<u64>, DbError> {
    let sql = format!(
        "select c.reltuples::pg_catalog.int8 from pg_catalog.pg_class c where c.oid = {}",
        table.oid()
    );
    let estimate: i64 = parse(&single_value(session.query(&sql, cancel).await?)?)?;
    Ok(u64::try_from(estimate).ok())
}

pub fn text_rows(messages: Vec<SimpleQueryMessage>) -> Result<Vec<TextRow>, DbError> {
    messages
        .iter()
        .filter_map(|message| match message {
            SimpleQueryMessage::Row(row) => Some(row),
            _ => None,
        })
        .map(text_row)
        .collect()
}

pub fn text_row(row: &SimpleQueryRow) -> Result<TextRow, DbError> {
    // Results can hold many small rows, so they must not waste capacity.
    let mut values = Vec::with_capacity(row.len());
    for index in 0..row.len() {
        values.push(row.try_get(index)?.map(str::to_owned));
    }
    Ok(values)
}

pub fn single_value(messages: Vec<SimpleQueryMessage>) -> Result<String, DbError> {
    let row = text_rows(messages)?.pop().unwrap_or_default();
    let [value] = into_fields(row)?;
    required(value)
}

pub fn parse<T: std::str::FromStr>(text: &str) -> Result<T, DbError> {
    text.parse()
        .map_err(|_| DbError::new(format!("the server sent {text:?} instead of a number")))
}

fn into_fields<const COUNT: usize>(row: TextRow) -> Result<[Option<String>; COUNT], DbError> {
    row.try_into().map_err(|row: TextRow| {
        DbError::new(format!(
            "the server sent {} columns instead of {COUNT}",
            row.len()
        ))
    })
}

fn required(value: Option<String>) -> Result<String, DbError> {
    value.ok_or_else(|| DbError::new("the server sent NULL for a value that cannot be NULL"))
}

fn is_true(value: Option<String>) -> bool {
    value.as_deref() == Some("t")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_names_are_quoted_inside_the_literal_too() {
        let table = TableRef::new("it's", r#"a"b"#);
        assert_eq!(table.quoted(), r#""it's"."a""b""#);
        assert_eq!(table.oid(), r#"'"it''s"."a""b"'::pg_catalog.regclass"#);
    }
}
