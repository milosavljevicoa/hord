use std::collections::VecDeque;

use tokio::sync::watch;
use tokio::task::JoinSet;

use super::catalog::{self, ColumnInfo, TableRef, TextRow};
use super::commit;
use super::session::{CancelSignal, Session};
use super::structure;
use super::{DbError, DbEvent, RequestId};
use crate::sql::{ChangeScript, Filter, quote_identifier};

pub const PAGE_SIZE: u64 = 200;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BrowseQuery {
    ListTables,
    /// Loads the names that the editor suggests.
    LoadNames,
    /// `page` counts from 0.
    LoadPage {
        table: TableRef,
        options: PreviewOptions,
        page: u64,
    },
    CountRows {
        table: TableRef,
        filter: Option<Filter>,
    },
    LoadStructure(TableRef),
    Commit(ChangeScript),
}

/// Which rows of its table a preview shows, and their order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PreviewOptions {
    pub filter: Option<Filter>,
    /// Without it, the rows follow the primary key.
    pub sort: Option<Sort>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sort {
    pub column: String,
    pub direction: SortDirection,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortDirection {
    Ascending,
    Descending,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewPage {
    pub number: u64,
    pub columns: Vec<ColumnInfo>,
    pub rows: Vec<TextRow>,
    pub has_next: bool,
    /// Unknown for filtered rows, because PostgreSQL estimates only the whole table.
    pub estimated_total: Option<u64>,
}

/// Runs requests one after the other, because a session runs one statement at a time.
pub struct BrowseQueue {
    session: Session,
    waiting: VecDeque<Request>,
    running: Option<RunningRequest>,
    /// Holds at most the running request.
    task: JoinSet<DbEvent>,
}

struct Request {
    id: RequestId,
    query: BrowseQuery,
    /// Only a commit can be cancelled and still wait, because it must be answered.
    is_cancelled: bool,
}

struct RunningRequest {
    id: RequestId,
    is_commit: bool,
    cancel: watch::Sender<bool>,
}

impl BrowseQueue {
    pub fn new(session: Session) -> Self {
        Self {
            session,
            waiting: VecDeque::new(),
            running: None,
            task: JoinSet::new(),
        }
    }

    pub fn push(&mut self, id: RequestId, query: BrowseQuery) {
        self.waiting.push_back(Request {
            id,
            query,
            is_cancelled: false,
        });
        self.start_next();
    }

    pub fn cancel(&mut self, id: RequestId) {
        self.waiting
            .retain(|request| request.id != id || request.is_commit());
        for commit in self.waiting.iter_mut().filter(|request| request.id == id) {
            commit.is_cancelled = true;
        }
        if let Some(running) = &self.running
            && running.id == id
        {
            running.cancel.send_replace(true);
        }
    }

    /// Whether a commit still has to be answered.
    pub fn has_commit(&self) -> bool {
        self.running
            .as_ref()
            .is_some_and(|running| running.is_commit)
            || self.waiting.iter().any(Request::is_commit)
    }

    /// Waits forever while nothing runs.
    pub async fn next_event(&mut self) -> DbEvent {
        let Some(finished) = self.task.join_next().await else {
            return std::future::pending().await;
        };
        self.running = None;
        self.start_next();
        finished.expect("a browse request panicked")
    }

    fn start_next(&mut self) {
        if self.running.is_some() {
            return;
        }
        let Some(request) = self.waiting.pop_front() else {
            return;
        };
        let (cancel, signal) = CancelSignal::new();
        cancel.send_replace(request.is_cancelled);
        self.running = Some(RunningRequest {
            id: request.id,
            is_commit: request.is_commit(),
            cancel,
        });
        self.task
            .spawn(run(self.session.clone(), request.id, request.query, signal));
    }
}

impl Request {
    fn is_commit(&self) -> bool {
        matches!(self.query, BrowseQuery::Commit(_))
    }
}

async fn run(
    session: Session,
    request: RequestId,
    query: BrowseQuery,
    mut cancel: CancelSignal,
) -> DbEvent {
    match query {
        BrowseQuery::ListTables => DbEvent::TablesListed {
            request,
            result: catalog::list_tables(&session, &mut cancel).await,
        },
        BrowseQuery::LoadNames => DbEvent::NamesLoaded {
            request,
            result: catalog::database_names(&session, &mut cancel).await,
        },
        BrowseQuery::LoadPage {
            table,
            options,
            page,
        } => DbEvent::PageLoaded {
            request,
            result: session
                .read_only(load_page(&session, &table, &options, page, &mut cancel))
                .await,
        },
        BrowseQuery::CountRows { table, filter } => DbEvent::RowsCounted {
            request,
            result: session
                .read_only(count_rows(&session, &table, filter.as_ref(), &mut cancel))
                .await,
        },
        BrowseQuery::LoadStructure(table) => DbEvent::StructureLoaded {
            request,
            result: session
                .read_only(structure::load(&session, &table, &mut cancel))
                .await,
        },
        BrowseQuery::Commit(script) => DbEvent::Committed {
            request,
            result: commit::run(&session, &script, &mut cancel).await,
        },
    }
}

async fn load_page(
    session: &Session,
    table: &TableRef,
    options: &PreviewOptions,
    page: u64,
    cancel: &mut CancelSignal,
) -> Result<PreviewPage, DbError> {
    let shape = catalog::table_columns(session, table, cancel).await?;
    let estimated_total = match &options.filter {
        Some(_) => {
            use_standard_strings(session, cancel).await?;
            None
        }
        None => catalog::estimated_rows(session, table, cancel).await?,
    };
    let names = shape.columns.iter().map(|column| column.name.as_str());
    let sql = page_sql(table, names, &shape.primary_key, options, page);
    let mut rows = catalog::text_rows(session.query(&sql, cancel).await?)?;
    let has_next = rows.len() as u64 > PAGE_SIZE;
    rows.truncate(PAGE_SIZE as usize);
    Ok(PreviewPage {
        number: page,
        columns: shape.columns,
        rows,
        has_next,
        estimated_total,
    })
}

async fn count_rows(
    session: &Session,
    table: &TableRef,
    filter: Option<&Filter>,
    cancel: &mut CancelSignal,
) -> Result<u64, DbError> {
    if filter.is_some() {
        use_standard_strings(session, cancel).await?;
    }
    let sql = format!(
        "SELECT count(*) FROM {}{}",
        table.quoted(),
        where_clause(filter)
    );
    catalog::parse(&catalog::single_value(session.query(&sql, cancel).await?)?)
}

/// With `standard_conforming_strings` off, a backslash can move the end of a string, so the server
/// could find a second statement where the parser of `hord` saw only text. The setting ends with the
/// transaction.
async fn use_standard_strings(session: &Session, cancel: &mut CancelSignal) -> Result<(), DbError> {
    session
        .query("SET LOCAL standard_conforming_strings = on", cancel)
        .await?;
    Ok(())
}

/// Asks for one row more than a page holds, which shows whether there is a next page.
fn page_sql<'a>(
    table: &TableRef,
    columns: impl Iterator<Item = &'a str>,
    primary_key: &[String],
    options: &PreviewOptions,
    page: u64,
) -> String {
    format!(
        "SELECT {} FROM {}{}{} LIMIT {} OFFSET {}",
        columns.map(quote_identifier).collect::<Vec<_>>().join(", "),
        table.quoted(),
        where_clause(options.filter.as_ref()),
        order_clause(options.sort.as_ref(), primary_key),
        PAGE_SIZE + 1,
        page * PAGE_SIZE
    )
}

fn where_clause(filter: Option<&Filter>) -> String {
    filter.map_or_else(String::new, |filter| {
        format!(" WHERE {}", filter.condition())
    })
}

/// The key follows the sorted column, because rows with equal values could otherwise change places
/// between two pages.
fn order_clause(sort: Option<&Sort>, primary_key: &[String]) -> String {
    let sorted = sort.map(|sort| {
        let direction = match sort.direction {
            SortDirection::Ascending => "ASC",
            SortDirection::Descending => "DESC",
        };
        format!("{} {direction}", quote_identifier(&sort.column))
    });
    let key = primary_key
        .iter()
        .filter(|column| sort.is_none_or(|sort| sort.column != **column))
        .map(|column| quote_identifier(column));
    let order: Vec<_> = sorted.into_iter().chain(key).collect();
    if order.is_empty() {
        return String::new();
    }
    format!(" ORDER BY {}", order.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_sql_quotes_names_and_orders_by_the_key() {
        let table = TableRef::new("my schema", "Odd \"Name\"");
        let key = ["select".to_owned(), "Id".to_owned()];
        assert_eq!(
            page_sql(
                &table,
                ["Id", "select"].into_iter(),
                &key,
                &PreviewOptions::default(),
                2
            ),
            r#"SELECT "Id", "select" FROM "my schema"."Odd ""Name""" ORDER BY "select", "Id" LIMIT 201 OFFSET 400"#
        );
    }

    #[test]
    fn page_sql_without_a_key_has_no_order() {
        assert_eq!(
            page_sql(
                &TableRef::new("s", "t"),
                ["a"].into_iter(),
                &[],
                &PreviewOptions::default(),
                0
            ),
            r#"SELECT "a" FROM "s"."t" LIMIT 201 OFFSET 0"#
        );
    }

    #[test]
    fn page_sql_sorts_before_the_key_and_filters_in_parentheses() {
        let sorted_by = |column: &str, direction| PreviewOptions {
            filter: Filter::parse("a > 1 -- note").unwrap(),
            sort: Some(Sort {
                column: column.into(),
                direction,
            }),
        };
        let sql = |options: &PreviewOptions| {
            let key = ["id".to_owned(), "line".to_owned()];
            page_sql(
                &TableRef::new("s", "t"),
                ["a"].into_iter(),
                &key,
                options,
                0,
            )
        };
        assert_eq!(
            sql(&sorted_by("a", SortDirection::Ascending)),
            "SELECT \"a\" FROM \"s\".\"t\" WHERE (\na > 1 -- note\n) \
             ORDER BY \"a\" ASC, \"id\", \"line\" LIMIT 201 OFFSET 0"
        );
        let by_key = sql(&sorted_by("line", SortDirection::Descending));
        assert!(
            by_key.contains("ORDER BY \"line\" DESC, \"id\" LIMIT"),
            "{by_key}"
        );
    }
}
