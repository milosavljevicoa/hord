use tokio_postgres::SimpleQueryMessage;

use super::DbError;
use super::catalog::{self, TableRef, TextRow};
use super::session::{CancelSignal, Session};

/// What a table consists of, apart from its rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableStructure {
    pub columns: Listing,
    pub constraints: Listing,
    /// Those of the table and those of other tables that refer to it.
    pub foreign_keys: Listing,
    pub indexes: Listing,
}

/// Facts for people to read. The queries below name the columns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listing {
    pub columns: Vec<String>,
    pub rows: Vec<TextRow>,
}

pub async fn load(
    session: &Session,
    table: &TableRef,
    cancel: &mut CancelSignal,
) -> Result<TableStructure, DbError> {
    let oid = table.oid();
    Ok(TableStructure {
        columns: list(session, &columns_sql(&oid), cancel).await?,
        constraints: list(session, &constraints_sql(&oid), cancel).await?,
        foreign_keys: list(session, &foreign_keys_sql(&oid), cancel).await?,
        indexes: list(session, &indexes_sql(&oid), cancel).await?,
    })
}

async fn list(session: &Session, sql: &str, cancel: &mut CancelSignal) -> Result<Listing, DbError> {
    let messages = session.query(sql, cancel).await?;
    let columns = messages
        .iter()
        .find_map(|message| match message {
            SimpleQueryMessage::RowDescription(columns) => Some(columns),
            _ => None,
        })
        .map(|columns| columns.iter().map(|column| column.name().to_owned()))
        .ok_or_else(|| DbError::new("the server did not describe the columns of its answer"))?
        .collect();
    Ok(Listing {
        columns,
        rows: catalog::text_rows(messages)?,
    })
}

fn columns_sql(oid: &str) -> String {
    format!(
        "select a.attname as name,
            pg_catalog.format_type(a.atttypid, a.atttypmod) as type,
            case when a.attnotnull then 'no' else 'yes' end as nullable,
            case when a.attgenerated = '' then coalesce(e.expression, '') else '' end as \"default\",
            case when p.oid is null then '' else 'yes' end as \"primary key\",
            case
                when a.attidentity = 'a' then 'identity, always'
                when a.attidentity = 'd' then 'identity, by default'
                when a.attgenerated = 's' then 'stored: ' || e.expression
                when a.attgenerated <> '' then 'virtual: ' || e.expression
                else ''
            end as \"generated or identity\"
        from pg_catalog.pg_attribute a
        left join pg_catalog.pg_attrdef d on d.adrelid = a.attrelid and d.adnum = a.attnum
        left join lateral pg_catalog.pg_get_expr(d.adbin, d.adrelid) as e(expression) on true
        left join pg_catalog.pg_constraint p
            on p.conrelid = a.attrelid and p.contype = 'p' and a.attnum = any (p.conkey)
        where a.attrelid = {oid} and a.attnum > 0 and not a.attisdropped
        order by a.attnum"
    )
}

/// A foreign key from or to a partitioned table has a copy for each partition (`conparentid`), here
/// and below. Listing them would repeat the same key many times.
fn constraints_sql(oid: &str) -> String {
    format!(
        "select c.conname as name,
            case c.contype
                when 'p' then 'primary key'
                when 'u' then 'unique'
                when 'f' then 'foreign key'
                when 'c' then 'check'
                when 'n' then 'not null'
                when 'x' then 'exclusion'
                when 't' then 'constraint trigger'
                else c.contype::pg_catalog.text
            end as kind,
            pg_catalog.pg_get_constraintdef(c.oid, true) as definition
        from pg_catalog.pg_constraint c
        where c.conrelid = {oid} and c.conparentid = 0
        order by pg_catalog.strpos('pufxct', c.contype::pg_catalog.text) = 0,
            pg_catalog.strpos('pufxct', c.contype::pg_catalog.text), c.conname"
    )
}

fn foreign_keys_sql(oid: &str) -> String {
    let side = |table: &str, key: &str| {
        format!(
            "(select pg_catalog.format('%I.%I (%s)', n.nspname, r.relname,
                (select pg_catalog.string_agg(
                        pg_catalog.quote_ident(a.attname), ', ' order by k.position)
                    from pg_catalog.unnest({key}) with ordinality as k(attnum, position)
                    join pg_catalog.pg_attribute a
                        on a.attrelid = {table} and a.attnum = k.attnum))
            from pg_catalog.pg_class r
            join pg_catalog.pg_namespace n on n.oid = r.relnamespace
            where r.oid = {table})"
        )
    };
    let rule = |code: &str| {
        format!(
            "case {code}
                when 'a' then 'NO ACTION'
                when 'r' then 'RESTRICT'
                when 'c' then 'CASCADE'
                when 'n' then 'SET NULL'
                when 'd' then 'SET DEFAULT'
            end"
        )
    };
    format!(
        "select case
                when c.confrelid = c.conrelid then 'to itself'
                when c.conrelid = {oid} then 'outgoing'
                else 'incoming'
            end as direction,
            c.conname as name,
            {columns} as columns,
            {target} as target,
            {on_update} as \"on update\",
            {on_delete} as \"on delete\"
        from pg_catalog.pg_constraint c
        where c.contype = 'f'
            and (c.conrelid = {oid} or c.confrelid = {oid})
            and c.conparentid = 0
        order by c.conrelid <> {oid}, columns, name",
        columns = side("c.conrelid", "c.conkey"),
        target = side("c.confrelid", "c.confkey"),
        on_update = rule("c.confupdtype"),
        on_delete = rule("c.confdeltype"),
    )
}

fn indexes_sql(oid: &str) -> String {
    let yes_or_no = |condition: &str| format!("case when {condition} then 'yes' else 'no' end");
    format!(
        "select r.relname as name,
            (select pg_catalog.string_agg(
                    pg_catalog.pg_get_indexdef(i.indexrelid, position, true), ', '
                    order by position)
                from pg_catalog.generate_series(1, i.indnkeyatts::pg_catalog.int4) position
            ) as columns,
            {unique} as unique,
            {primary} as primary,
            {valid} as valid,
            pg_catalog.pg_get_indexdef(i.indexrelid) as definition
        from pg_catalog.pg_index i
        join pg_catalog.pg_class r on r.oid = i.indexrelid
        where i.indrelid = {oid}
        order by i.indisprimary desc, r.relname",
        unique = yes_or_no("i.indisunique"),
        primary = yes_or_no("i.indisprimary"),
        valid = yes_or_no("i.indisvalid"),
    )
}
