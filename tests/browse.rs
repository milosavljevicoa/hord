mod common;

use std::time::{Duration, Instant};

use common::driver::AppDriver;
use common::{TestDb, database_with, execute, url_spec};
use crossterm::event::{KeyCode, KeyModifiers};
use hord::db::{
    self, AttemptId, BrowseQuery, ColumnInfo, DatabaseNames, DbCommand, DbError, DbEvent, Listing,
    PAGE_SIZE, PreviewOptions, PreviewPage, RequestId, Schema, SessionKind, Sessions, Sort,
    SortDirection, TableNames, TableRef, TableStructure,
};
use hord::sql::Filter;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};
use tokio::time::timeout;

const PATIENCE: Duration = Duration::from_secs(20);
/// Exists on every server and may read no tables, so that tests need not create a role.
const RESTRICTED_ROLE: &str = "pg_monitor";

/// Talks to the database worker the way the app does.
struct Browser {
    commands: UnboundedSender<DbCommand>,
    events: UnboundedReceiver<DbEvent>,
    last_request: RequestId,
}

impl Browser {
    async fn open(url: &str) -> Self {
        let (commands, events) = db::spawn_worker();
        let mut browser = Self {
            commands,
            events,
            last_request: RequestId::default(),
        };
        browser.send(DbCommand::Connect {
            attempt: AttemptId::default(),
            spec: url_spec(url),
            password: None,
        });
        let event = browser.next_event().await;
        assert!(matches!(event, DbEvent::Connected { .. }), "{event:?}");
        browser
    }

    fn send(&self, command: DbCommand) {
        self.commands.send(command).unwrap();
    }

    fn request(&mut self, query: BrowseQuery) -> RequestId {
        self.last_request = self.last_request.next();
        let request = self.last_request;
        self.send(DbCommand::Browse { request, query });
        request
    }

    async fn next_event(&mut self) -> DbEvent {
        timeout(PATIENCE, self.events.recv())
            .await
            .expect("no reply from the worker")
            .expect("the worker is running")
    }

    async fn tables(&mut self) -> Vec<Schema> {
        let sent = self.request(BrowseQuery::ListTables);
        match self.next_event().await {
            DbEvent::TablesListed { request, result } if request == sent => result.unwrap(),
            other => panic!("unexpected {other:?}"),
        }
    }

    async fn names(&mut self) -> DatabaseNames {
        let sent = self.request(BrowseQuery::LoadNames);
        match self.next_event().await {
            DbEvent::NamesLoaded { request, result } if request == sent => result.unwrap(),
            other => panic!("unexpected {other:?}"),
        }
    }

    async fn page(&mut self, table: TableRef, page: u64) -> Result<PreviewPage, DbError> {
        self.page_with(table, PreviewOptions::default(), page).await
    }

    async fn page_with(
        &mut self,
        table: TableRef,
        options: PreviewOptions,
        page: u64,
    ) -> Result<PreviewPage, DbError> {
        let sent = self.request(BrowseQuery::LoadPage {
            table,
            options,
            page,
        });
        match self.next_event().await {
            DbEvent::PageLoaded { request, result } if request == sent => result,
            other => panic!("unexpected {other:?}"),
        }
    }

    async fn count(&mut self, table: TableRef) -> Result<u64, DbError> {
        self.count_with(table, None).await
    }

    async fn count_with(
        &mut self,
        table: TableRef,
        filter: Option<Filter>,
    ) -> Result<u64, DbError> {
        let sent = self.request(BrowseQuery::CountRows { table, filter });
        match self.next_event().await {
            DbEvent::RowsCounted { request, result } if request == sent => result,
            other => panic!("unexpected {other:?}"),
        }
    }
}

impl Browser {
    async fn structure(&mut self, table: TableRef) -> Result<TableStructure, DbError> {
        let sent = self.request(BrowseQuery::LoadStructure(table));
        match self.next_event().await {
            DbEvent::StructureLoaded { request, result } if request == sent => result,
            other => panic!("unexpected {other:?}"),
        }
    }
}

/// The URL of sessions without the rights of a superuser.
fn restricted_url(db: &TestDb) -> String {
    let separator = if db.url().contains('?') { '&' } else { '?' };
    format!(
        "{}{separator}options=-c%20role%3D{RESTRICTED_ROLE}",
        db.url()
    )
}

fn count_all(table: TableRef) -> BrowseQuery {
    BrowseQuery::CountRows {
        table,
        filter: None,
    }
}

fn public(name: &str) -> TableRef {
    TableRef::new("public", name)
}

fn first_column(page: &PreviewPage) -> Vec<&str> {
    page.rows
        .iter()
        .map(|row| row[0].as_deref().unwrap_or("NULL"))
        .collect()
}

#[tokio::test]
async fn lists_only_ordinary_and_partitioned_tables() {
    let db = database_with(
        "create table plain (id int);
         create table parted (id int) partition by range (id);
         create table parted_1 partition of parted for values from (0) to (10);
         create view a_view as select 1;
         create materialized view a_matview as select 1;
         create sequence a_sequence;
         create schema \"Empty One\";
         create schema other;
         create table other.\"Odd \"\"Name\" (id int);",
    )
    .await;
    // Another session keeps a temporary table while the tree loads.
    let other = Sessions::open(&url_spec(db.url()), None).await.unwrap();
    other
        .client(SessionKind::Editor)
        .batch_execute("create temporary table temporary_one (id int)")
        .await
        .unwrap();

    let schema = |name: &str, tables: &[&str]| Schema {
        name: name.into(),
        tables: tables.iter().map(|table| (*table).into()).collect(),
    };
    let expected = [
        schema("Empty One", &[]),
        schema("other", &["Odd \"Name"]),
        schema("public", &["parted", "plain"]),
    ];
    assert_eq!(Browser::open(db.url()).await.tables().await, expected);
}

#[tokio::test]
async fn names_tell_what_sql_finds_without_a_schema() {
    let db = database_with(
        "create table orders (id int, dropped int, \"Total\" int, note text);
         alter table orders drop column dropped;
         create table no_columns ();
         create table parted (key int) partition by range (key);
         create table parted_1 partition of parted for values from (0) to (10);
         create view a_view as select 1 as hidden;
         create schema empty_one;
         create schema other;
         create table other.orders (elsewhere int);
         create table other.unique_name (id int);",
    )
    .await;
    let table = |table: TableRef, is_in_search_path, columns: &[&str]| TableNames {
        table,
        is_in_search_path,
        columns: columns.iter().map(|column| (*column).into()).collect(),
    };
    let expected = DatabaseNames {
        schemas: ["empty_one", "other", "public"].map(String::from).into(),
        tables: vec![
            table(TableRef::new("other", "orders"), false, &["elsewhere"]),
            table(TableRef::new("other", "unique_name"), false, &["id"]),
            table(public("no_columns"), true, &[]),
            table(public("orders"), true, &["id", "Total", "note"]),
            table(public("parted"), true, &["key"]),
        ],
    };
    assert_eq!(Browser::open(db.url()).await.names().await, expected);
}

#[tokio::test]
async fn suggestions_complete_a_query_that_runs() {
    let db = database_with(
        "create table \"Odd Name\" (\"Weird Column\" text);
         insert into \"Odd Name\" values ('found it');",
    )
    .await;
    let mut app = AppDriver::open(url_spec(db.url()));
    app.wait_for("idle").await;
    let suggest = |app: &mut AppDriver| {
        app.press_with(KeyCode::Char(' '), KeyModifiers::CONTROL);
        app.press(KeyCode::Tab);
    };
    app.type_text("2iselect o.wei from odd");
    suggest(&mut app);
    app.type_text(" o");
    app.press_with(KeyCode::Char('a'), KeyModifiers::CONTROL);
    for _ in 0.."select o.wei".len() {
        app.press(KeyCode::Right);
    }
    suggest(&mut app);
    let query = "select o.\"Weird Column\" from \"Odd Name\" o";
    assert!(app.screen().contains(query), "{}", app.screen());
    app.press(KeyCode::F(5));
    app.wait_for("found it").await;

    execute(&db, "create table brand_new (id int)").await;
    app.press(KeyCode::Esc);
    app.type_text("1r");
    app.wait_for("│ Enter open").await;
    app.type_text("2i");
    app.press_with(KeyCode::Char('e'), KeyModifiers::CONTROL);
    app.type_text("; table bra");
    suggest(&mut app);
    assert!(app.screen().contains("; table brand_new"));
}

#[tokio::test]
async fn pages_follow_the_order_of_the_primary_key() {
    let db = database_with(
        "create table numbers (label text, b int, a int, primary key (a, b) include (label));
         insert into numbers select n::text, n % 10, n / 10 from generate_series(0, 449) n
             order by random();",
    )
    .await;
    let mut browser = Browser::open(db.url()).await;
    for (number, has_next) in [(0, true), (1, true), (2, false)] {
        let page = browser.page(public("numbers"), number).await.unwrap();
        let first = number * PAGE_SIZE;
        let expected: Vec<_> = (first..(first + PAGE_SIZE).min(450))
            .map(|n| n.to_string())
            .collect();
        assert_eq!(first_column(&page), expected);
        assert_eq!(page.has_next, has_next);
        let key = page.columns.iter().map(|column| column.is_primary_key);
        assert_eq!(key.collect::<Vec<_>>(), [false, true, true]);
    }
}

#[tokio::test]
async fn a_last_page_that_is_exactly_full_has_no_next_page() {
    let db = database_with("create table t as select generate_series(1, 200) as id").await;
    let page = Browser::open(db.url())
        .await
        .page(public("t"), 0)
        .await
        .unwrap();
    assert_eq!((page.rows.len(), page.has_next), (200, false));
}

#[tokio::test]
async fn estimate_is_unknown_until_the_table_is_analysed() {
    let db = database_with(
        "create table t with (autovacuum_enabled = false) as select generate_series(1, 300) as id",
    )
    .await;
    let mut browser = Browser::open(db.url()).await;
    let page = browser.page(public("t"), 0).await.unwrap();
    assert_eq!(page.estimated_total, None);
    execute(&db, "analyze t").await;
    let page = browser.page(public("t"), 0).await.unwrap();
    assert_eq!(page.estimated_total, Some(300));
    assert_eq!(browser.count(public("t")).await, Ok(300));
}

#[tokio::test]
async fn describes_columns() {
    let db = database_with(
        "create table t (
             id int generated always as identity primary key,
             other_id int generated by default as identity,
             name varchar(20) not null default 'x',
             doubled int generated always as (1 + 1) stored,
             dropped int,
             note text
         );
         alter table t drop column dropped;",
    )
    .await;
    let page = Browser::open(db.url())
        .await
        .page(public("t"), 0)
        .await
        .unwrap();
    let plain = |name: &str, type_name: &str| ColumnInfo {
        name: name.into(),
        type_name: type_name.into(),
        nullable: false,
        has_default: true,
        is_primary_key: false,
        is_generated: false,
        is_identity_always: false,
        has_equality: true,
    };
    let expected = [
        ColumnInfo {
            is_primary_key: true,
            is_identity_always: true,
            ..plain("id", "integer")
        },
        plain("other_id", "integer"),
        plain("name", "character varying(20)"),
        ColumnInfo {
            nullable: true,
            has_default: false,
            is_generated: true,
            ..plain("doubled", "integer")
        },
        ColumnInfo {
            nullable: true,
            has_default: false,
            ..plain("note", "text")
        },
    ];
    assert_eq!(page.columns, expected);
}

#[tokio::test]
async fn every_type_shows_as_postgresql_prints_it() {
    let db = database_with(
        "create extension hstore;
         create type mood as enum ('sad', 'happy');
         create type pair as (a int, b text);
         create table t as select
             'happy'::mood as enumeration, array[1, null, 3] as list, int4range(1, 5) as span,
             'k=>v'::hstore as extension, row(1, 'x y')::pair as composite, '\\xdead'::bytea as bytes,
             interval '1 day 02:03' as duration, 'NaN'::numeric as number, true as flag,
             '{\"b\": 1,  \"a\": 2}'::json as document, null::text as nothing, '' as empty;",
    )
    .await;
    let page = Browser::open(db.url())
        .await
        .page(public("t"), 0)
        .await
        .unwrap();
    let expected = [
        Some("happy"),
        Some("{1,NULL,3}"),
        Some("[1,5)"),
        Some("\"k\"=>\"v\""),
        Some("(1,\"x y\")"),
        Some("\\xdead"),
        Some("1 day 02:03:00"),
        Some("NaN"),
        Some("t"),
        Some("{\"b\": 1,  \"a\": 2}"),
        None,
        Some(""),
    ];
    let row: Vec<_> = page.rows[0].iter().map(Option::as_deref).collect();
    assert_eq!(row, expected);
}

#[tokio::test]
async fn names_with_special_characters_are_quoted() {
    let db = database_with(
        r#"create schema "it's ""odd""";
           create table "it's ""odd"""."select \ 'x' ; ""y""" (
               "from ""a""" int, "it's \" int primary key
           );
           insert into "it's ""odd"""."select \ 'x' ; ""y""" values (1, 2), (3, 0);"#,
    )
    .await;
    let mut browser = Browser::open(db.url()).await;
    let table = TableRef::new(r#"it's "odd""#, r#"select \ 'x' ; "y""#);
    let schemas = browser.tables().await;
    assert_eq!(schemas[0].name, table.schema);
    assert_eq!(schemas[0].tables, [table.name.as_str()]);
    let page = browser.page(table.clone(), 0).await.unwrap();
    assert_eq!(first_column(&page), ["3", "1"]);
    assert_eq!(browser.count(table).await, Ok(2));
}

#[tokio::test]
async fn previews_and_counts_cannot_write() {
    // Computing the policy of the table writes to another one, which READ ONLY must refuse.
    let db = database_with(&format!(
        "create table log (id int);
             create function write_log() returns boolean language plpgsql security definer
                 as 'begin insert into log values (1); return true; end';
             create table t (id int);
             insert into t values (1);
             alter table t enable row level security;
             create policy p on t using (write_log());
             grant select on t to {RESTRICTED_ROLE};"
    ))
    .await;
    let mut browser = Browser::open(&restricted_url(&db)).await;
    for error in [
        browser.page(public("t"), 0).await.unwrap_err(),
        browser.count(public("t")).await.unwrap_err(),
    ] {
        assert_eq!(error.sqlstate.as_deref(), Some("25006"), "{error}");
    }
}

#[tokio::test]
async fn forbidden_and_dropped_tables_report_the_error_and_the_app_goes_on() {
    let db = database_with(&format!(
        "create table secret (id int);
         create table visible (id int);
         create table dropped_later (id int);
         grant select on visible, dropped_later to {RESTRICTED_ROLE};"
    ))
    .await;

    let mut browser = Browser::open(&restricted_url(&db)).await;
    let error = browser.page(public("secret"), 0).await.unwrap_err();
    assert_eq!(error.message, "permission denied for table secret");
    execute(&db, "drop table dropped_later").await;
    let error = browser.page(public("dropped_later"), 0).await.unwrap_err();
    assert_eq!(error.sqlstate.as_deref(), Some("42P01"));
    assert!(browser.page(public("visible"), 0).await.is_ok());
}

/// Reading `slow` takes 100 seconds, because its policy makes each row take a second.
async fn database_with_slow_table() -> TestDb {
    database_with(&format!(
        "create table slow as select generate_series(1, 100) as id;
         create table quick as select 'quick row'::text as id;
         create function wait() returns boolean language plpgsql
             as 'begin perform pg_sleep(1); return true; end';
         alter table slow enable row level security;
         create policy p on slow using (wait());
         grant select on slow, quick to {RESTRICTED_ROLE};"
    ))
    .await
}

#[tokio::test]
async fn cancelling_stops_the_statement_and_frees_the_session() {
    let db = database_with_slow_table().await;
    let mut browser = Browser::open(&restricted_url(&db)).await;
    let slow = [
        BrowseQuery::LoadPage {
            table: public("slow"),
            options: PreviewOptions::default(),
            page: 0,
        },
        count_all(public("slow")),
    ];
    for query in slow {
        let start = Instant::now();
        let request = browser.request(query);
        tokio::time::sleep(Duration::from_millis(300)).await;
        browser.send(DbCommand::CancelRequest(request));
        let error = match browser.next_event().await {
            DbEvent::PageLoaded { result, .. } => result.unwrap_err(),
            DbEvent::RowsCounted { result, .. } => result.unwrap_err(),
            other => panic!("unexpected {other:?}"),
        };
        assert!(error.is_cancelled_statement(), "{error}");
        assert!(start.elapsed() < Duration::from_secs(5));
        assert!(browser.page(public("quick"), 0).await.is_ok());
    }
}

#[tokio::test]
async fn cancelling_at_any_moment_never_harms_the_next_request() {
    let db = database_with("create table t as select generate_series(1, 1000) as id").await;
    let mut browser = Browser::open(db.url()).await;
    for delay in 0..20 {
        let request = browser.request(count_all(public("t")));
        tokio::time::sleep(Duration::from_micros(delay * 200)).await;
        browser.send(DbCommand::CancelRequest(request));
        let next = browser.request(count_all(public("t")));
        loop {
            // The first request may be answered or not, depending on the moment.
            match browser.next_event().await {
                DbEvent::RowsCounted { request, result } if request == next => {
                    assert_eq!(result, Ok(1000));
                    break;
                }
                DbEvent::RowsCounted { .. } => {}
                other => panic!("unexpected {other:?}"),
            }
        }
    }
}

#[tokio::test]
async fn opening_another_table_abandons_the_slow_one() {
    let db = database_with_slow_table().await;
    let mut app = AppDriver::open(url_spec(restricted_url(&db)));
    app.wait_for("slow").await;
    app.type_text("/slow");
    app.press(KeyCode::Enter);
    app.press(KeyCode::Enter);
    assert!(app.screen().contains("loading public.slow"));

    app.type_text("1/");
    app.press_with(KeyCode::Char('u'), KeyModifiers::CONTROL);
    app.type_text("quick");
    app.press(KeyCode::Enter);
    app.press(KeyCode::Enter);
    app.wait_for("quick row").await;
    assert!(app.screen().contains("idle"));
}

#[tokio::test]
async fn browses_from_the_tree_to_an_exact_count() {
    let db = database_with(
        "create table numbers (id int primary key);
         insert into numbers select generate_series(1, 450);
         analyze numbers;",
    )
    .await;
    let mut app = AppDriver::open(url_spec(db.url()));
    app.wait_for("numbers").await;
    app.type_text("jj");
    app.press(KeyCode::Enter);
    app.wait_for("1–200 of ~450").await;
    app.type_text("n");
    app.wait_for("201–400 of ~450").await;
    app.type_text("n");
    app.wait_for("401–450 of ~450").await;
    app.type_text("nc");
    app.wait_for("401–450 of 450").await;
}

fn filtered(text: &str) -> PreviewOptions {
    PreviewOptions {
        filter: Filter::parse(text).unwrap(),
        sort: None,
    }
}

fn sorted(column: &str, direction: SortDirection) -> PreviewOptions {
    PreviewOptions {
        filter: None,
        sort: Some(Sort {
            column: column.into(),
            direction,
        }),
    }
}

#[tokio::test]
async fn pages_stay_stable_when_every_sorted_value_is_equal() {
    let db = database_with(
        "create table t (id int primary key, same text);
         insert into t select n, 'equal' from generate_series(1, 450) n order by random();",
    )
    .await;
    let mut browser = Browser::open(db.url()).await;
    for direction in [SortDirection::Ascending, SortDirection::Descending] {
        let mut ids = Vec::new();
        for number in 0..3 {
            let options = sorted("same", direction);
            let page = browser.page_with(public("t"), options, number).await;
            let page = page.unwrap();
            ids.extend(first_column(&page).into_iter().map(str::to_owned));
        }
        let expected: Vec<_> = (1..=450).map(|id| id.to_string()).collect();
        assert_eq!(ids, expected);
    }
    let options = sorted("id", SortDirection::Descending);
    let page = browser.page_with(public("t"), options, 0).await.unwrap();
    assert_eq!(first_column(&page)[..2], ["450", "449"]);
}

#[tokio::test]
async fn filters_apply_to_pages_and_counts() {
    let db = database_with(
        "create table t (id int primary key, status text);
         insert into t select n, case when n % 2 = 0 then 'paid' else 'new' end
             from generate_series(1, 1000) n;
         analyze t;",
    )
    .await;
    let mut browser = Browser::open(db.url()).await;
    let options = filtered("status = 'paid' AND id > 100 -- note");
    let page = browser.page_with(public("t"), options.clone(), 1).await;
    let page = page.unwrap();
    assert_eq!(first_column(&page)[0], "502");
    assert_eq!(page.estimated_total, None);
    let count = browser.count_with(public("t"), options.filter).await;
    assert_eq!(count, Ok(450));

    let error = browser
        .page_with(public("t"), filtered("nothing = 1"), 0)
        .await;
    let error = error.unwrap_err();
    assert_eq!(error.message, "column \"nothing\" does not exist");
    assert!(browser.page(public("t"), 0).await.is_ok());
}

#[tokio::test]
async fn filters_cannot_write_or_leave_their_condition() {
    let db = database_with(
        "create table t (id int);
         insert into t values (1);
         create function write() returns boolean language plpgsql
             as 'begin insert into t values (2); return true; end';",
    )
    .await;
    let setting = "set standard_conforming_strings = off";
    execute(&db, &format!("alter database {} {setting}", db.name())).await;
    let mut browser = Browser::open(db.url()).await;
    let writes = [
        "write()",
        "set_config('transaction_read_only', 'off', true) = 'off' and write()",
    ];
    for text in writes {
        let options = filtered(text);
        let error = browser.page_with(public("t"), options.clone(), 0).await;
        let code = error.unwrap_err().sqlstate;
        assert!(
            matches!(code.as_deref(), Some("25006" | "25001")),
            "{code:?}"
        );
        assert!(
            browser
                .count_with(public("t"), options.filter)
                .await
                .is_err()
        );
    }

    // With the setting of this database, the first string would end later than the parser thinks,
    // and the rest would be statements.
    let hidden = r"'\' <> ' ); COMMIT; DROP TABLE t; --'";
    let options = filtered(hidden);
    let page = browser.page_with(public("t"), options.clone(), 0).await;
    assert_eq!(first_column(&page.unwrap()), ["1"]);
    assert_eq!(browser.count_with(public("t"), options.filter).await, Ok(1));
}

/// Each row as one line, with ` | ` between the values.
fn text_of(listing: &Listing) -> Vec<String> {
    let line = |values: Vec<&str>| values.join(" | ");
    let header = line(listing.columns.iter().map(String::as_str).collect());
    let rows = listing.rows.iter().map(|row| {
        line(
            row.iter()
                .map(|value| value.as_deref().unwrap_or("NULL"))
                .collect(),
        )
    });
    std::iter::once(header).chain(rows).collect()
}

#[tokio::test]
async fn structure_describes_every_part_of_a_table() {
    let db = database_with(
        "create schema other;
         create table parent (
             a int, \"B b\" int, extra text,
             constraint parent_key primary key (\"B b\", a) include (extra)
         );
         create table t (
             id int generated always as identity constraint t_key primary key,
             code int generated by default as identity,
             name varchar(20) not null default 'x'::character varying,
             name_length int generated always as (length(name)) stored,
             dropped int,
             parent_a int, parent_b int,
             self_id int constraint t_self references t on delete set null,
             constraint t_parent foreign key (parent_b, parent_a) references parent
                 on update cascade on delete restrict,
             constraint t_positive check (code > 0),
             constraint t_name unique (name)
         );
         alter table t drop column dropped;
         create index t_lower on t (lower(name), code desc) include (id) where code > 5;
         create table other.child (
             t_id int constraint child_t references public.t on delete cascade
         ) partition by range (t_id);
         create table other.child_1 partition of other.child for values from (0) to (10);
         create table other.child_2 partition of other.child for values from (10) to (20);",
    )
    .await;
    let mut browser = Browser::open(db.url()).await;
    let structure = browser.structure(public("t")).await.unwrap();
    assert_eq!(
        text_of(&structure.columns),
        [
            "name | type | nullable | default | primary key | generated or identity",
            "id | integer | no |  | yes | identity, always",
            "code | integer | no |  |  | identity, by default",
            "name | character varying(20) | no | 'x'::character varying |  | ",
            "name_length | integer | yes |  |  | stored: length((name)::text)",
            "parent_a | integer | yes |  |  | ",
            "parent_b | integer | yes |  |  | ",
            "self_id | integer | yes |  |  | ",
        ]
    );
    let constraints: Vec<_> = text_of(&structure.constraints)
        .into_iter()
        // PostgreSQL lists these since version 18.
        .filter(|line| !line.contains("| not null |"))
        .collect();
    assert_eq!(
        constraints,
        [
            "name | kind | definition",
            "t_key | primary key | PRIMARY KEY (id)",
            "t_name | unique | UNIQUE (name)",
            "t_parent | foreign key | FOREIGN KEY (parent_b, parent_a) REFERENCES \
             parent(\"B b\", a) ON UPDATE CASCADE ON DELETE RESTRICT",
            "t_self | foreign key | FOREIGN KEY (self_id) REFERENCES t(id) ON DELETE SET NULL",
            "t_positive | check | CHECK (code > 0)",
        ]
    );
    assert_eq!(
        text_of(&structure.foreign_keys),
        [
            "direction | name | columns | target | on update | on delete",
            "outgoing | t_parent | public.t (parent_b, parent_a) | public.parent (\"B b\", a) \
             | CASCADE | RESTRICT",
            "to itself | t_self | public.t (self_id) | public.t (id) | NO ACTION | SET NULL",
            "incoming | child_t | other.child (t_id) | public.t (id) | NO ACTION | CASCADE",
        ]
    );
    assert_eq!(
        text_of(&structure.indexes),
        [
            "name | columns | unique | primary | valid | definition",
            "t_key | id | yes | yes | yes | CREATE UNIQUE INDEX t_key ON public.t USING btree (id)",
            "t_lower | lower(name::text), code | no | no | yes | CREATE INDEX t_lower ON public.t \
             USING btree (lower((name)::text), code DESC) INCLUDE (id) WHERE (code > 5)",
            "t_name | name | yes | no | yes | CREATE UNIQUE INDEX t_name ON public.t \
             USING btree (name)",
        ]
    );
    let parent = browser.structure(public("parent")).await.unwrap();
    assert_eq!(text_of(&parent.columns)[3], "extra | text | yes |  |  | ");
    assert_eq!(text_of(&parent.foreign_keys).len(), 2);

    let empty = browser.structure(TableRef::new("other", "child")).await;
    assert_eq!(text_of(&empty.unwrap().foreign_keys).len(), 2);
    let missing = browser.structure(public("missing")).await.unwrap_err();
    assert_eq!(missing.sqlstate.as_deref(), Some("42P01"));
}

#[tokio::test]
async fn a_filter_error_is_corrected_in_the_app() {
    let db = database_with(
        "create table numbers (id int primary key, body jsonb);
         insert into numbers select n, jsonb_build_object('n', n) from generate_series(1, 450) n;",
    )
    .await;
    let mut app = AppDriver::open(url_spec(db.url()));
    app.wait_for("numbers").await;
    app.type_text("jj");
    app.press(KeyCode::Enter);
    app.wait_for("1–200").await;
    app.type_text("fiid > 440");
    app.press(KeyCode::Enter);
    app.wait_for("column \"iid\" does not exist").await;
    app.press(KeyCode::Home);
    app.press(KeyCode::Delete);
    app.press(KeyCode::Enter);
    app.wait_for("1–10 of ?").await;
    app.type_text("s");
    app.wait_for("▲ id").await;
    app.type_text("s");
    app.wait_for("▼ id").await;
    app.type_text("c");
    app.wait_for("1–10 of 10").await;
    app.type_text("l");
    app.press(KeyCode::Enter);
    app.wait_for("\"n\": 450").await;
    app.press(KeyCode::Esc);
    app.type_text("t");
    app.wait_for("primary key").await;
}
