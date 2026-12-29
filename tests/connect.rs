mod common;

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::time::Duration;

use common::driver::AppDriver;
use common::{TestDb, query_value, run_on_server, server_url, url_spec};
use crossterm::event::{KeyCode, KeyModifiers};
use hord::db::session::OpenError;
use hord::db::{SessionKind, Sessions};
use tokio::io::AsyncReadExt;
use tokio::net::TcpListener;
use tokio::time::timeout;

async fn terminate_sessions_of(db: &TestDb) {
    run_on_server(&format!(
        "select pg_terminate_backend(pid) from pg_stat_activity where datname = '{}'",
        db.name()
    ))
    .await;
}

async fn database_exists(name: &str) -> bool {
    let sessions = Sessions::open(&url_spec(server_url()), None).await.unwrap();
    let sql = format!("select count(*) from pg_database where datname = '{name}'");
    query_value(&sessions, SessionKind::Browse, &sql).await == "1"
}

#[tokio::test]
async fn opens_two_separate_sessions() {
    let db = TestDb::create().await;
    let sessions = Sessions::open(&url_spec(db.url()), None).await.unwrap();
    assert_eq!(sessions.database(), db.name());

    let pid = "select pg_backend_pid()";
    let editor = query_value(&sessions, SessionKind::Editor, pid).await;
    let browse = query_value(&sessions, SessionKind::Browse, pid).await;
    assert_ne!(editor, browse);
}

#[tokio::test]
async fn shows_the_active_database_after_connecting() {
    let db = TestDb::create().await;
    let mut app = AppDriver::open(url_spec(db.url()));
    app.wait_for("idle").await;
    assert!(app.screen().contains(db.name()));
}

#[tokio::test]
async fn lost_connection_can_be_reopened() {
    let db = TestDb::create().await;
    let mut app = AppDriver::open(url_spec(db.url()));
    app.wait_for("idle").await;

    terminate_sessions_of(&db).await;
    app.wait_for("Press R to reconnect").await;
    assert!(app.screen().contains("terminating connection"));

    app.press(KeyCode::Char('R'));
    app.wait_for("idle").await;
}

#[tokio::test]
async fn unreachable_server_offers_to_retry() {
    let mut app = AppDriver::open(url_spec("postgres://localhost:1/nope"));
    app.wait_for("R reconnect").await;
    assert!(app.screen().contains("error connecting to server"));
}

#[tokio::test]
async fn unknown_database_reports_the_server_error() {
    let db = TestDb::create().await;
    let url = db.url().replace(db.name(), "hord_test_missing");
    let Err(OpenError::Failed(error)) = Sessions::open(&url_spec(url), None).await else {
        panic!("the database must not exist");
    };
    assert_eq!(error.sqlstate.as_deref(), Some("3D000"));
}

#[tokio::test]
async fn cancelling_closes_a_connection_that_never_answers() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let mut app = AppDriver::open(url_spec(format!("postgres://127.0.0.1:{port}/db")));
    let (mut silent_server, _) = listener.accept().await.unwrap();
    assert!(app.screen().contains("Connecting to"));

    app.press_with(KeyCode::Char('c'), KeyModifiers::CONTROL);
    assert!(app.screen().contains("Connecting was cancelled"));
    let mut received = Vec::new();
    let closed = silent_server.read_to_end(&mut received);
    timeout(Duration::from_secs(5), closed)
        .await
        .expect("cancelling must close the socket")
        .unwrap();
}

#[tokio::test]
async fn test_database_is_dropped_after_a_panic() {
    let db = TestDb::create().await;
    let name = db.name().to_owned();
    assert!(database_exists(&name).await);
    let failed_test = catch_unwind(AssertUnwindSafe(move || {
        let _db = db;
        panic!("a failing test");
    }));
    assert!(failed_test.is_err());
    assert!(!database_exists(&name).await);
}
