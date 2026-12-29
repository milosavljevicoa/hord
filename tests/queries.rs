mod common;

use std::time::{Duration, Instant};

use common::driver::AppDriver;
use common::{TestDb, database_with, query_value, run_on_server, url_spec};
use crossterm::event::{KeyCode, KeyModifiers};
use hord::config::ConnectionSpec;
use hord::db::{
    self, AttemptId, BrowseQuery, DbCommand, DbError, DbEvent, Outcome, QueryEvent, QueryLimits,
    RESULT_PAGE_SIZE, RequestId, ResultColumn, ResultEnd, SessionKind, Sessions, TextRow,
    TransactionStatus,
};
use hord::sql::split_statements;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};
use tokio::time::{sleep, timeout};

const PATIENCE: Duration = Duration::from_secs(30);
const SHORT_PAUSE: Duration = Duration::from_millis(300);
/// Long enough to pass only if something cancels it.
const SLEEP: &str = "select pg_sleep(60)";
const MANY_ROWS: &str = "select g from generate_series(1, 3000) g";
const ENDLESS_ROWS: &str =
    "with recursive n as (select 1::bigint g union all select g + 1 from n) select g from n";

/// Talks to the database worker the way the app does.
struct Editor {
    commands: UnboundedSender<DbCommand>,
    events: UnboundedReceiver<DbEvent>,
    last_request: RequestId,
}

/// Everything that a request reported until it paused or ended.
#[derive(Debug, Default)]
struct Report {
    started: usize,
    columns: Vec<ResultColumn>,
    rows: Vec<TextRow>,
    end: Option<ResultEnd>,
    notices: Vec<String>,
    /// `None` if the query paused.
    outcome: Option<Outcome>,
    transaction: TransactionStatus,
}

impl Report {
    fn is_paused(&self) -> bool {
        self.outcome.is_none()
    }

    #[track_caller]
    fn error(&self) -> &DbError {
        match &self.outcome {
            Some(Outcome::Failed(error)) => error,
            other => panic!("expected an error, got {other:?}"),
        }
    }

    #[track_caller]
    fn affected(&self) -> Option<u64> {
        match self.outcome {
            Some(Outcome::Done { affected }) => affected,
            ref other => panic!("expected success, got {other:?}"),
        }
    }

    #[track_caller]
    fn value(&self) -> &str {
        self.affected();
        self.rows[0][0].as_deref().expect("a value")
    }
}

impl Editor {
    async fn open(db: &TestDb) -> Self {
        Self::open_with(db, QueryLimits::default()).await
    }

    async fn open_with(db: &TestDb, limits: QueryLimits) -> Self {
        Self::connect(url_spec(db.url()), limits).await
    }

    async fn connect(spec: ConnectionSpec, limits: QueryLimits) -> Self {
        let (commands, events) = db::spawn_worker_with(limits);
        let mut editor = Self {
            commands,
            events,
            last_request: RequestId::default(),
        };
        editor.send(DbCommand::Connect {
            attempt: AttemptId::default(),
            spec,
            password: None,
        });
        let event = editor.next_event().await;
        assert!(matches!(event, DbEvent::Connected { .. }), "{event:?}");
        editor
    }

    fn send(&self, command: DbCommand) {
        self.commands.send(command).unwrap();
    }

    async fn next_event(&mut self) -> DbEvent {
        timeout(PATIENCE, self.events.recv())
            .await
            .expect("no event from the worker")
            .expect("the worker is running")
    }

    /// Sends a script without waiting for it.
    fn start(&mut self, script: &str) -> RequestId {
        self.last_request = self.last_request.next();
        self.send(DbCommand::RunQuery {
            request: self.last_request,
            statements: split_statements(script)
                .into_iter()
                .map(|span| script[span.start..span.end].to_owned())
                .collect(),
        });
        self.last_request
    }

    async fn run(&mut self, script: &str) -> Report {
        self.start(script);
        self.report().await
    }

    /// What the latest request reports until it pauses or ends.
    async fn report(&mut self) -> Report {
        let mut report = Report::default();
        loop {
            match self.next_event().await {
                DbEvent::Notice(notice) => report
                    .notices
                    .push(format!("{}: {}", notice.severity, notice.message)),
                DbEvent::Query { request, event } if request == self.last_request => match event {
                    QueryEvent::StatementStarted { transaction, .. } => {
                        report.started += 1;
                        report.transaction = transaction;
                    }
                    QueryEvent::ResultStarted(columns) => {
                        report.columns = columns;
                        report.rows.clear();
                        report.end = None;
                    }
                    QueryEvent::RowsLoaded(rows) => report.rows.extend(rows),
                    QueryEvent::ResultEnded(end) => report.end = Some(end),
                    QueryEvent::Paused { .. } => return report,
                    QueryEvent::Finished {
                        outcome,
                        transaction,
                        ..
                    } => {
                        report.outcome = Some(outcome);
                        report.transaction = transaction;
                        return report;
                    }
                },
                DbEvent::Query { .. } | DbEvent::StatementRan { .. } => {}
                other => panic!("unexpected {other:?}"),
            }
        }
    }

    async fn load_more(&mut self) -> Report {
        self.send(DbCommand::LoadMoreRows(self.last_request));
        self.report().await
    }

    /// What the server knows about the transaction of the editor session, which must be newer than
    /// the observer.
    async fn server_transaction(&self, observer: &Sessions) -> TransactionStatus {
        let sql = "select state from pg_stat_activity
            where application_name = 'hord editor' and datname = current_database()
            order by backend_start desc limit 1";
        let state = query_value(observer, SessionKind::Browse, sql).await;
        match state.as_str() {
            "idle" => TransactionStatus::None,
            "idle in transaction" => TransactionStatus::Open,
            "idle in transaction (aborted)" => TransactionStatus::Failed,
            other => panic!("the session is {other}"),
        }
    }
}

/// A second connection, to see what is committed.
async fn observer(db: &TestDb) -> Sessions {
    Sessions::open(&url_spec(db.url()), None).await.unwrap()
}

async fn count(db: &TestDb, table: &str) -> String {
    let sql = format!("select count(*) from {table}");
    query_value(&observer(db).await, SessionKind::Browse, &sql).await
}

fn numbers(rows: &[TextRow]) -> Vec<u64> {
    rows.iter()
        .map(|row| row[0].as_deref().unwrap().parse().unwrap())
        .collect()
}

#[tokio::test]
async fn results_carry_type_names_and_special_values() {
    let db = database_with("create type mood as enum ('ok')").await;
    let mut editor = Editor::open(&db).await;
    let report = editor
        .run("select 1 a, '{}'::json b, '{}'::jsonb b, '{x}'::text[] c, 'ok'::mood d, null e, '' f")
        .await;
    let types: Vec<_> = report
        .columns
        .iter()
        .map(|column| (column.name.as_str(), column.type_name.as_deref().unwrap()))
        .collect();
    assert_eq!(
        types,
        [
            ("a", "int4"),
            ("b", "json"),
            ("b", "jsonb"),
            ("c", "_text"),
            ("d", "mood"),
            ("e", "text"),
            ("f", "text")
        ]
    );
    let row = &report.rows[0];
    assert_eq!((row[5].as_deref(), row[6].as_deref()), (None, Some("")));
    assert_eq!(report.end, Some(ResultEnd::Complete));

    let empty = editor.run("select 1 as a where false").await;
    assert_eq!((empty.columns.len(), empty.rows.len()), (1, 0));
    assert_eq!(empty.affected(), None);
}

#[tokio::test]
async fn scripts_stop_at_the_first_error_and_keep_earlier_work() {
    let db = database_with("create table t (a int)").await;
    let mut editor = Editor::open(&db).await;
    let report = editor
        .run("insert into t values (1); insert into t values (2), (3); insert into missing values (1); insert into t values (4)")
        .await;
    assert_eq!(report.started, 3);
    assert_eq!(report.error().sqlstate.as_deref(), Some("42P01"));
    assert_eq!(count(&db, "t").await, "3");

    let report = editor
        .run("begin; insert into t values (5); select 1/0; commit")
        .await;
    assert_eq!(report.started, 3);
    assert_eq!(report.transaction, TransactionStatus::Failed);
    editor.run("rollback").await.affected();
    assert_eq!(count(&db, "t").await, "3");
}

#[tokio::test]
async fn the_last_statement_with_rows_wins() {
    let db = database_with("create table t (a int)").await;
    let mut editor = Editor::open(&db).await;
    let script = format!("select 1; {MANY_ROWS}; insert into t values (1), (2)");
    let report = editor.run(&script).await;
    assert_eq!(report.rows.len(), 3000, "only the last statement may pause");
    assert_eq!(report.affected(), Some(2));
    assert_eq!(count(&db, "t").await, "2");

    assert_eq!(editor.run("create table u (a int)").await.affected(), None);
    assert_eq!(editor.run("delete from u").await.affected(), Some(0));
}

#[tokio::test]
async fn unclosed_quotes_are_reported_by_the_server() {
    let db = TestDb::create().await;
    let mut editor = Editor::open(&db).await;
    let report = editor.run("select 1; select 'open; select 3").await;
    assert_eq!(report.started, 2);
    assert_eq!(report.error().sqlstate.as_deref(), Some("42601"));
}

#[tokio::test]
async fn cancelling_stops_the_script_and_frees_the_session() {
    let db = database_with("create table t (a int)").await;
    let mut editor = Editor::open(&db).await;
    let script = format!("insert into t values (1); {SLEEP}; insert into t values (2)");
    let request = editor.start(&script);
    sleep(SHORT_PAUSE).await;
    let browse = request.next();
    editor.send(DbCommand::Browse {
        request: browse,
        query: BrowseQuery::ListTables,
    });
    loop {
        match editor.next_event().await {
            DbEvent::TablesListed { request, result } => {
                assert_eq!((request, result.is_ok()), (browse, true));
                break;
            }
            DbEvent::Query { .. } | DbEvent::StatementRan { .. } => {}
            other => panic!("unexpected {other:?}"),
        }
    }

    let start = Instant::now();
    editor.send(DbCommand::CancelRequest(request));
    let report = editor.report().await;
    assert_eq!(report.outcome, Some(Outcome::Cancelled));
    assert!(start.elapsed() < Duration::from_secs(2));
    assert_eq!(count(&db, "t").await, "1");
    assert_eq!(editor.run("select 7").await.value(), "7");
}

/// A cancel request that arrives late must not hit the statement after the cancelled one.
#[tokio::test]
async fn late_cancels_never_hit_the_next_query() {
    let db = TestDb::create().await;
    let mut editor = Editor::open(&db).await;
    for delay in 0..25 {
        let request = editor.start("select pg_sleep(0.01)");
        sleep(Duration::from_millis(delay)).await;
        editor.send(DbCommand::CancelRequest(request));
        let first = editor.report().await;
        assert!(!matches!(first.outcome, Some(Outcome::Failed(_))));
        let next = editor.run("select pg_sleep(0.05)").await;
        assert_eq!(next.outcome, Some(Outcome::Done { affected: None }));
    }
}

#[tokio::test]
async fn a_statement_that_waits_for_a_lock_can_be_cancelled() {
    let db = database_with("create table t (a int)").await;
    let blocker = observer(&db).await;
    let client = blocker.client(SessionKind::Browse);
    client
        .batch_execute("begin; lock table t in access exclusive mode")
        .await
        .unwrap();
    let mut editor = Editor::open(&db).await;
    let request = editor.start("select * from t");
    sleep(SHORT_PAUSE).await;
    editor.send(DbCommand::CancelRequest(request));
    assert_eq!(editor.report().await.outcome, Some(Outcome::Cancelled));
}

#[tokio::test]
async fn rows_load_page_by_page_until_the_end() {
    let db = TestDb::create().await;
    let mut editor = Editor::open(&db).await;
    let mut report = editor.run("select g from generate_series(1, 1200) g").await;
    let mut rows = Vec::new();
    let mut page_sizes = Vec::new();
    loop {
        page_sizes.push(report.rows.len());
        rows.extend(numbers(&report.rows));
        if !report.is_paused() {
            break;
        }
        report = editor.load_more().await;
    }
    assert_eq!(page_sizes, [500, 500, 200]);
    assert_eq!(rows, (1..=1200).collect::<Vec<_>>());
    assert_eq!(report.end, Some(ResultEnd::Complete));

    let exact = format!("select generate_series(1, {RESULT_PAGE_SIZE})");
    let report = editor.run(&exact).await;
    assert!(!report.is_paused(), "there is nothing left to load");
    assert_eq!(report.end, Some(ResultEnd::Complete));
}

#[tokio::test]
async fn loading_stops_at_the_row_limit() {
    let db = TestDb::create().await;
    let limits = QueryLimits {
        max_rows: 700,
        ..QueryLimits::default()
    };
    let mut editor = Editor::open_with(&db, limits).await;
    assert!(editor.run(MANY_ROWS).await.is_paused());
    let report = editor.load_more().await;
    assert_eq!(report.rows.len(), 200);
    assert_eq!(report.end, Some(ResultEnd::LimitReached));
    assert_eq!(report.outcome, Some(Outcome::Done { affected: None }));

    assert!(
        editor
            .run("select generate_series(1, 700)")
            .await
            .is_paused()
    );
    let report = editor.load_more().await;
    assert_eq!(report.end, Some(ResultEnd::Complete), "exactly the limit");

    editor.run("begin").await;
    editor.run(MANY_ROWS).await;
    let report = editor.load_more().await;
    assert_eq!(report.end, Some(ResultEnd::LimitReached));
    assert_eq!(report.transaction, TransactionStatus::Open);
}

#[tokio::test]
async fn loading_stops_at_the_memory_limit() {
    let db = TestDb::create().await;
    let limits = QueryLimits {
        max_bytes: 1_000_000,
        ..QueryLimits::default()
    };
    let mut editor = Editor::open_with(&db, limits).await;
    let report = editor
        .run("select repeat('x', 10000) from generate_series(1, 3000)")
        .await;
    assert_eq!(report.end, Some(ResultEnd::LimitReached));
    assert!((90..100).contains(&report.rows.len()));

    let huge = editor.run("select repeat('x', 2000000)").await;
    assert_eq!(huge.end, Some(ResultEnd::LimitReached));
    assert_eq!(huge.rows.len(), 0);
}

#[tokio::test]
async fn paused_queries_close_after_the_idle_limit() {
    let db = TestDb::create().await;
    let limits = QueryLimits {
        max_pause: SHORT_PAUSE,
        ..QueryLimits::default()
    };
    let mut editor = Editor::open_with(&db, limits).await;
    assert!(editor.run(MANY_ROWS).await.is_paused());
    let report = editor.report().await;
    assert_eq!(report.outcome, Some(Outcome::Done { affected: None }));
    assert_eq!(report.end, None, "neither complete nor at the limit");
    assert_eq!(editor.run("select 1").await.value(), "1");
}

#[tokio::test]
async fn the_idle_limit_does_not_apply_in_a_transaction() {
    let db = TestDb::create().await;
    let limits = QueryLimits {
        max_pause: SHORT_PAUSE,
        ..QueryLimits::default()
    };
    let mut editor = Editor::open_with(&db, limits).await;
    assert!(editor.run(&format!("begin; {MANY_ROWS}")).await.is_paused());
    let idle = timeout(SHORT_PAUSE * 3, editor.events.recv()).await;
    assert!(idle.is_err(), "{idle:?}");
    assert_eq!(editor.load_more().await.rows.len(), 500);
}

#[tokio::test]
async fn a_new_query_closes_the_paused_one() {
    let db = TestDb::create().await;
    let mut editor = Editor::open(&db).await;
    assert!(editor.run(ENDLESS_ROWS).await.is_paused());
    let start = Instant::now();
    assert_eq!(editor.run("select 1").await.value(), "1");
    assert!(start.elapsed() < Duration::from_secs(2));
}

#[tokio::test]
async fn closing_a_paused_query_keeps_the_transaction() {
    let db = database_with("create table t (a int)").await;
    let mut editor = Editor::open(&db).await;
    editor.run("begin; insert into t values (1)").await;
    assert!(editor.run(MANY_ROWS).await.is_paused());
    let report = editor.run("insert into t values (2)").await;
    assert_eq!(report.affected(), Some(1));
    assert_eq!(report.transaction, TransactionStatus::Open);

    assert!(editor.run(MANY_ROWS).await.is_paused());
    editor.send(DbCommand::CloseQuery(editor.last_request));
    let report = editor.report().await;
    assert_eq!(report.outcome, Some(Outcome::Done { affected: None }));
    assert_eq!(report.transaction, TransactionStatus::Open);

    editor.run("commit").await.affected();
    assert_eq!(count(&db, "t").await, "2");
}

#[tokio::test]
async fn reading_the_rest_in_a_transaction_can_be_cancelled() {
    let db = TestDb::create().await;
    let mut editor = Editor::open(&db).await;
    editor.run("begin").await;
    assert!(editor.run(ENDLESS_ROWS).await.is_paused());
    let request = editor.start("select 1");
    let early = timeout(SHORT_PAUSE, editor.report()).await;
    assert!(early.is_err(), "the rest is still being read");
    editor.send(DbCommand::CancelRequest(request));
    let report = editor.report().await;
    assert_eq!(report.outcome, Some(Outcome::Cancelled));
    assert_eq!(report.transaction, TransactionStatus::Failed);
    editor.run("rollback").await.affected();
    assert_eq!(editor.run("select 1").await.value(), "1");
}

#[tokio::test]
async fn an_error_in_the_unread_rows_is_not_lost() {
    let db = TestDb::create().await;
    let mut editor = Editor::open(&db).await;
    editor.run("begin").await;
    let fails_late = "select 1 / (2000 - g) from generate_series(1, 3000) g";
    assert!(editor.run(fails_late).await.is_paused());
    let report = editor.run("rollback").await;
    assert_eq!(report.outcome, Some(Outcome::Done { affected: None }));
    assert_eq!(report.transaction, TransactionStatus::None);
    assert!(
        report.notices[0].contains("division by zero"),
        "{:?}",
        report.notices
    );
}

#[tokio::test]
async fn writes_run_to_the_end_without_pausing() {
    let db = database_with("create table t (a int)").await;
    let limits = QueryLimits {
        max_rows: 700,
        ..QueryLimits::default()
    };
    let mut editor = Editor::open_with(&db, limits).await;
    let writes = [
        "insert into t select generate_series(1, 3000) returning a",
        "with i as (insert into t select generate_series(1, 3000) returning a) select * from i",
    ];
    for (index, sql) in writes.into_iter().enumerate() {
        let report = editor.run(sql).await;
        assert!(!report.is_paused());
        assert_eq!(report.rows.len(), 700);
        assert_eq!(report.end, Some(ResultEnd::LimitReached));
        assert_eq!(count(&db, "t").await, (3000 * (index + 1)).to_string());
    }
}

#[tokio::test]
async fn errors_carry_every_field_and_the_position() {
    let db = database_with("create table t (a int primary key); insert into t values (1)").await;
    let mut editor = Editor::open(&db).await;
    let report = editor.run("insert into t values (1)").await;
    let error = report.error();
    assert_eq!(error.sqlstate.as_deref(), Some("23505"));
    assert_eq!(error.detail.as_deref(), Some("Key (a)=(1) already exists."));

    let report = editor.run("select 1; select '日本', b from t").await;
    assert_eq!(report.error().position, Some(14));
    let report = editor.run("select lenght('a')").await;
    assert!(report.error().hint.is_some());

    // Preparing fails the transaction first, which must not hide the reason.
    let report = editor.run("begin; select b from t").await;
    assert_eq!(report.error().sqlstate.as_deref(), Some("42703"));
    assert_eq!(report.transaction, TransactionStatus::Failed);
    let report = editor.run("select 1").await;
    assert_eq!(report.error().sqlstate.as_deref(), Some("25P02"));
}

#[tokio::test]
async fn server_notices_are_reported() {
    let db = TestDb::create().await;
    let mut editor = Editor::open(&db).await;
    let report = editor
        .run("do $$ begin raise notice 'hello; you'; raise warning 'careful'; end $$; commit")
        .await;
    assert_eq!(
        report.notices,
        [
            "NOTICE: hello; you",
            "WARNING: careful",
            "WARNING: there is no transaction in progress"
        ]
    );
}

#[tokio::test]
async fn transaction_status_matches_the_server() {
    let db = database_with(
        "create table parent (a int primary key);
         create table child (a int references parent deferrable initially deferred)",
    )
    .await;
    let observer = observer(&db).await;
    let mut editor = Editor::open(&db).await;
    let statements = [
        "begin",
        "begin",
        "set transaction isolation level serializable",
        "select 1",
        "savepoint a",
        "select 1/0",
        "select 1",
        "rollback to a",
        "release a",
        "commit and chain",
        "selec",
        "rollback and chain",
        "rollback",
        "commit",
        "commit and chain",
        "rollback to a",
        "begin; insert into child values (1)",
        "commit",
        "start transaction",
        "prepare transaction 'hord'",
        "rollback prepared 'hord'",
        "begin",
        "copy parent from stdin",
        "abort",
        "do $$ begin perform 1/0; end $$",
        "select 1",
    ];
    for statement in statements {
        let report = editor.run(statement).await;
        let expected = editor.server_transaction(&observer).await;
        assert_eq!(report.transaction, expected, "after {statement}");
    }
}

#[tokio::test]
async fn copy_over_the_connection_is_refused() {
    let db = database_with("create table t (a int)").await;
    let mut editor = Editor::open(&db).await;
    for sql in ["copy t from stdin", "copy (select 1) to stdout"] {
        let report = editor.run(&format!("begin; {sql}")).await;
        assert!(report.error().message.contains("not supported"));
        assert_eq!(report.transaction, TransactionStatus::Open);
        editor.run("rollback").await.affected();
        assert_eq!(editor.run("select 1").await.value(), "1");
    }
}

#[tokio::test]
async fn undecodable_text_does_not_block_the_session() {
    let db = TestDb::create().await;
    let mut editor = Editor::open(&db).await;
    let report = editor
        .run("set client_encoding = 'latin1'; select chr(233) || g from generate_series(1, 100000) g")
        .await;
    assert!(!report.error().is_from_server());
    assert_eq!(editor.run("select 1").await.value(), "1");
}

#[tokio::test]
async fn the_app_shows_results_and_errors() {
    let db = database_with("create table t (a int)").await;
    let mut app = AppDriver::open(url_spec(db.url()));
    app.wait_for("idle").await;
    app.type_text("2i");
    app.type_text("select 41 + 1 as answer;");
    app.press(KeyCode::Enter);
    app.type_text("select nothing from t;");
    app.press(KeyCode::Enter);
    app.type_text("select 3");
    app.press(KeyCode::F(5));
    app.wait_for("error in statement 2 of 3").await;
    let screen = app.screen();
    assert!(screen.contains("42") && screen.contains("does not exist (42703)"));

    // The cursor stands on the unknown column, so this inserts in front of it.
    app.type_text("x");
    assert!(app.screen().contains("select xnothing"));
    app.press(KeyCode::Esc);
    app.press(KeyCode::Enter);
    app.wait_for("xnothing\" does not exist").await;
}

#[tokio::test]
async fn the_app_loads_more_rows_while_scrolling_and_cancels() {
    let db = TestDb::create().await;
    let mut app = AppDriver::open(url_spec(db.url()));
    app.wait_for("idle").await;
    app.type_text("2i");
    app.type_text(MANY_ROWS);
    app.press(KeyCode::Esc);
    app.press(KeyCode::Enter);
    app.wait_for("500 rows loaded, more available").await;
    app.type_text("3G");
    app.wait_for("1,000 rows loaded, more available").await;

    app.type_text("2o");
    app.type_text(&format!(";{SLEEP}"));
    app.press(KeyCode::Esc);
    app.press(KeyCode::Enter);
    app.wait_for("running").await;
    app.press_with(KeyCode::Char('c'), KeyModifiers::CONTROL);
    app.wait_for("cancelled").await;
}

fn read_only_spec(db: &TestDb) -> ConnectionSpec {
    ConnectionSpec {
        read_only: true,
        ..url_spec(db.url())
    }
}

/// A table with one row, and functions that try to delete it.
async fn guarded_database() -> TestDb {
    database_with(
        "create table t (a int);
        insert into t values (1);
        create function wipe() returns int language sql volatile as 'delete from t returning a';
        create function unlock_and_wipe() returns void language plpgsql as $$ begin
            perform set_config('transaction_read_only', 'off', false);
            delete from t;
        end $$",
    )
    .await
}

#[tokio::test]
async fn read_only_mode_rejects_writes_hidden_in_functions() {
    let db = guarded_database().await;
    let mut editor = Editor::connect(read_only_spec(&db), QueryLimits::default()).await;
    let write_rejected = "25006";
    let unlocking_rejected = "25001";
    for (script, sqlstate) in [
        ("select wipe()", write_rejected),
        ("explain analyze select wipe()", write_rejected),
        ("select unlock_and_wipe()", unlocking_rejected),
        (
            "select set_config('transaction_read_only', 'off', false), wipe()",
            unlocking_rejected,
        ),
    ] {
        let report = editor.run(script).await;
        assert_eq!(
            report.error().sqlstate.as_deref(),
            Some(sqlstate),
            "{script}"
        );
        assert_eq!(report.transaction, TransactionStatus::None);
    }
    assert_eq!(count(&db, "t").await, "1");
    assert_eq!(editor.run("select 1").await.value(), "1", "it still works");
}

#[tokio::test]
async fn read_only_mode_survives_changed_settings() {
    let db = guarded_database().await;
    let mut editor = Editor::connect(read_only_spec(&db), QueryLimits::default()).await;
    for setting in ["transaction_read_only", "default_transaction_read_only"] {
        let unlock = format!("select set_config('{setting}', 'off', false)");
        editor.run(&unlock).await;
        let report = editor.run(&format!("{unlock}; select wipe()")).await;
        assert!(matches!(report.outcome, Some(Outcome::Failed(_))));
        let report = editor.run("select wipe()").await;
        assert_eq!(
            report.error().sqlstate.as_deref(),
            Some("25006"),
            "{setting}"
        );
    }
    assert_eq!(count(&db, "t").await, "1");
}

#[tokio::test]
async fn read_only_mode_refuses_text_that_the_server_splits_differently() {
    let db = guarded_database().await;
    run_on_server(&format!(
        "alter database {} set standard_conforming_strings = off",
        db.name()
    ))
    .await;
    let mut editor = Editor::connect(read_only_spec(&db), QueryLimits::default()).await;
    let one_string_for_the_parser = r"select '\''; commit; delete from t; --'";
    let report = editor.run(one_string_for_the_parser).await;
    assert!(report.error().message.contains("multiple commands"));
    assert_eq!(count(&db, "t").await, "1");
}

#[tokio::test]
async fn read_only_worker_refuses_what_the_interface_blocks() {
    let db = guarded_database().await;
    let mut editor = Editor::connect(read_only_spec(&db), QueryLimits::default()).await;
    for script in ["commit", "begin read write", "delete from t"] {
        let report = editor.run(script).await;
        assert!(
            report.error().message.starts_with("Only SELECT"),
            "{script}"
        );
    }
    assert_eq!(count(&db, "t").await, "1");
}

#[tokio::test]
async fn read_only_results_stream_pause_and_cancel() {
    let db = guarded_database().await;
    let limits = QueryLimits {
        max_pause: SHORT_PAUSE,
        ..QueryLimits::default()
    };
    let mut editor = Editor::connect(read_only_spec(&db), limits).await;
    let observer = observer(&db).await;
    let is_idle = async |editor: &Editor| {
        editor.server_transaction(&observer).await == TransactionStatus::None
    };

    let report = editor.run(ENDLESS_ROWS).await;
    assert!(report.is_paused());
    assert_eq!(report.rows.len(), RESULT_PAGE_SIZE);
    let report = editor.load_more().await;
    assert!(report.is_paused());
    assert_eq!(report.rows.len(), RESULT_PAGE_SIZE);
    let report = editor.report().await;
    assert_eq!(report.affected(), None, "the idle limit closes it");
    assert!(is_idle(&editor).await);

    assert!(editor.run(ENDLESS_ROWS).await.is_paused());
    assert_eq!(editor.run("select 7").await.value(), "7");
    assert!(is_idle(&editor).await);

    let request = editor.start(SLEEP);
    sleep(SHORT_PAUSE).await;
    editor.send(DbCommand::CancelRequest(request));
    assert_eq!(editor.report().await.outcome, Some(Outcome::Cancelled));
    assert!(is_idle(&editor).await);

    let report = editor
        .run("show work_mem; values (1); table t; explain table t")
        .await;
    assert_eq!(report.started, 4);
    assert!(report.value().contains("Seq Scan"));
    assert!(is_idle(&editor).await);
}

#[tokio::test]
async fn the_app_asks_before_it_deletes() {
    let db = guarded_database().await;
    let mut app = AppDriver::open(url_spec(db.url()));
    app.wait_for("idle").await;
    app.type_text("2idelete from t");
    app.press(KeyCode::Esc);
    app.press(KeyCode::Enter);
    assert!(app.screen().contains("DELETE removes rows."));
    app.press(KeyCode::Enter);
    assert!(!app.screen().contains("DELETE removes rows."));
    assert_eq!(count(&db, "t").await, "1");
    app.press(KeyCode::Enter);
    app.type_text("y");
    app.wait_for("1 row affected").await;
    assert_eq!(count(&db, "t").await, "0");
}
