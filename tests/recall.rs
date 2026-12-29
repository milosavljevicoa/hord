mod common;

use std::env;
use std::path::PathBuf;
use std::process::Command;
use std::thread;
use std::time::Duration;

use common::driver::AppDriver;
use common::{TestDb, url_spec};
use crossterm::event::{KeyCode, KeyModifiers};
use hord::config::ConnectionSpec;
use hord::store::{RunStatus, StatementRun, Store, StoreCommand, StorePaths};
use serde_json::Value;

async fn open(db: &TestDb, read_only: bool) -> AppDriver {
    let mut app = AppDriver::open(ConnectionSpec {
        read_only,
        ..url_spec(db.url())
    });
    app.wait_for("│ Enter open").await;
    app.press(KeyCode::Char('2'));
    app
}

/// Types the script into the empty editor, runs all of it, and empties the editor again.
fn run(app: &mut AppDriver, script: &str) {
    app.press(KeyCode::Char('i'));
    app.type_text(script);
    app.press(KeyCode::F(5));
    app.press(KeyCode::Esc);
    app.type_text("dd");
}

/// The statement, status and rows of every line.
fn summary(history: &str) -> Vec<(String, String, u64)> {
    history
        .lines()
        .map(|line| {
            let entry: Value = serde_json::from_str(line).unwrap();
            let text = |key: &str| entry[key].as_str().unwrap().to_owned();
            (text("sql"), text("status"), entry["rows"].as_u64().unwrap())
        })
        .collect()
}

fn line(sql: &str, status: &str, rows: u64) -> (String, String, u64) {
    (sql.into(), status.into(), rows)
}

#[tokio::test]
async fn the_history_has_one_line_for_each_statement_that_ran() {
    let db = TestDb::create().await;
    let mut app = open(&db, false).await;
    run(
        &mut app,
        "create table t (a int); insert into t select generate_series(1, 7); select * from t; \
         select 'secret' as password; select 1/0; select 'never'",
    );
    app.wait_for("division by zero").await;
    run(&mut app, "select g from generate_series(1, 2000) g");
    app.wait_for("500 rows loaded, more available").await;
    run(&mut app, "copy t from stdin");
    app.wait_for("The statement was not sent").await;
    run(&mut app, "select 2; select pg_sleep(60)");
    app.wait_for("running statement 2 of 2").await;
    app.press_with(KeyCode::Char('c'), KeyModifiers::CONTROL);
    app.wait_for("cancelled, ").await;

    let history = app.quit_and_read_history();
    let expected = [
        line("create table t (a int)", "ok", 0),
        line("insert into t select generate_series(1, 7)", "ok", 7),
        line("select * from t", "ok", 7),
        line("select 1/0", "error", 0),
        line("select g from generate_series(1, 2000) g", "ok", 500),
        line("select 2", "ok", 1),
        line("select pg_sleep(60)", "cancelled", 0),
    ];
    assert_eq!(summary(&history), expected);
    assert!(!history.contains("secret") && !history.contains("postgres://"));
    let first: Value = serde_json::from_str(history.lines().next().unwrap()).unwrap();
    assert_eq!(first["connection"], url_spec(db.url()).label());
    assert_eq!(first["database"], db.name());
}

#[tokio::test]
async fn read_only_mode_records_only_what_ran() {
    let db = TestDb::create().await;
    let mut app = open(&db, true).await;
    run(&mut app, "create table t (a int)");
    run(&mut app, "select 1");
    app.wait_for("done, 1 row loaded").await;
    let history = app.quit_and_read_history();
    assert_eq!(summary(&history), [line("select 1", "ok", 1)]);
}

#[tokio::test]
async fn a_statement_can_be_loaded_again_from_the_history() {
    let db = TestDb::create().await;
    let mut app = open(&db, false).await;
    run(&mut app, "select 'again'");
    app.wait_for("done, 1 row loaded").await;
    assert!(!app.screen().contains("select 'again'"));
    app.press_with(KeyCode::Char('o'), KeyModifiers::CONTROL);
    app.wait_for("select 'again'").await;
    app.press(KeyCode::Enter);
    assert!(app.screen().contains("select 'again'"));
    let history = app.quit_and_read_history();
    assert_eq!(history.lines().count(), 1, "loading runs nothing");
}

const WRITER_FOLDER: &str = "HORD_TEST_WRITER_FOLDER";
const LINES_OF_EACH_WRITER: usize = 300;

/// Runs only as a child of the next test.
#[test]
#[ignore = "helper process"]
fn write_history() {
    let folder = env::var_os(WRITER_FOLDER).expect("the parent test sets the folder");
    let folder = PathBuf::from(folder);
    let store = Store::open(StorePaths {
        history: folder.join("history.jsonl"),
        favorites: folder.join("favorites.toml"),
    })
    .unwrap();
    for number in 0..LINES_OF_EACH_WRITER {
        let run = StatementRun {
            connection: "local".into(),
            database: "app".into(),
            sql: format!("select {number} -- {}", "x".repeat(5_000)),
            status: RunStatus::Ok,
            rows: 1,
            ms: 1,
        };
        store.send(StoreCommand::Record(run)).unwrap();
        // Makes the store write in many steps instead of one.
        thread::sleep(Duration::from_micros(200));
    }
    store.finish().unwrap();
}

#[test]
fn two_processes_do_not_corrupt_the_history() {
    let folder = tempfile::tempdir().unwrap();
    let mut writers: Vec<_> = (0..2)
        .map(|_| {
            Command::new(env::current_exe().unwrap())
                .args(["--exact", "write_history", "--ignored"])
                .env(WRITER_FOLDER, folder.path())
                .spawn()
                .unwrap()
        })
        .collect();
    for writer in &mut writers {
        assert!(writer.wait().unwrap().success());
    }
    let history = std::fs::read_to_string(folder.path().join("history.jsonl")).unwrap();
    assert_eq!(summary(&history).len(), 2 * LINES_OF_EACH_WRITER);
}
