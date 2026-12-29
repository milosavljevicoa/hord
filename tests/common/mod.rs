// Each test binary uses a different part of this module.
#![allow(dead_code)]

pub mod cluster;
pub mod driver;
pub mod pty;

use std::env;
use std::process;
use std::sync::atomic::{AtomicU32, Ordering};
use std::thread;

use hord::config::ConnectionSpec;
use hord::db::{SessionKind, Sessions};

const URL_VARIABLE: &str = "TEST_DATABASE_URL";

/// A uniquely named database on the test server. Dropping the value drops the database.
pub struct TestDb {
    name: String,
    url: String,
}

impl TestDb {
    pub async fn create() -> Self {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let name = format!(
            "hord_test_{}_{}",
            process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        );
        run_on_server(&format!("create database {name}")).await;
        Self {
            url: with_database(&server_url(), &name),
            name,
        }
    }

    pub fn url(&self) -> &str {
        &self.url
    }

    pub fn name(&self) -> &str {
        &self.name
    }
}

impl Drop for TestDb {
    fn drop(&mut self) {
        let statement = format!("drop database if exists {} with (force)", self.name);
        // A separate thread, because a runtime cannot block inside the runtime of the test.
        let dropped = thread::spawn(move || {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
                .block_on(run_on_server(&statement));
        })
        .join();
        if dropped.is_err() {
            eprintln!("could not drop the test database {}", self.name);
        }
    }
}

/// A database that already ran the statements.
pub async fn database_with(statements: &str) -> TestDb {
    let db = TestDb::create().await;
    execute(&db, statements).await;
    db
}

pub async fn execute(db: &TestDb, statements: &str) {
    let sessions = Sessions::open(&url_spec(db.url()), None).await.unwrap();
    sessions
        .client(SessionKind::Editor)
        .batch_execute(statements)
        .await
        .unwrap();
}

pub fn server_url() -> String {
    env::var(URL_VARIABLE).unwrap_or_else(|_| {
        panic!(
            "{URL_VARIABLE} is not set. Integration tests need a PostgreSQL server, for example: \
             export {URL_VARIABLE}=\"postgres://$USER@localhost:5432/postgres\""
        )
    })
}

pub fn url_spec(url: impl Into<String>) -> ConnectionSpec {
    ConnectionSpec {
        name: None,
        url: url.into(),
        read_only: false,
    }
}

/// The first column of the first row, as text.
pub async fn query_value(sessions: &Sessions, kind: SessionKind, sql: &str) -> String {
    let messages = sessions.client(kind).simple_query(sql).await.unwrap();
    messages
        .iter()
        .find_map(|message| match message {
            tokio_postgres::SimpleQueryMessage::Row(row) => row.get(0).map(str::to_owned),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no value for {sql}"))
}

pub async fn run_on_server(statement: &str) {
    let sessions = Sessions::open(&url_spec(server_url()), None)
        .await
        .unwrap_or_else(|error| panic!("cannot connect to {URL_VARIABLE}: {error:?}"));
    sessions
        .client(SessionKind::Browse)
        .batch_execute(statement)
        .await
        .unwrap();
}

fn with_database(url: &str, database: &str) -> String {
    let (base, query) = match url.split_once('?') {
        Some((base, query)) => (base, format!("?{query}")),
        None => (url, String::new()),
    };
    let authority_start = base.find("://").expect("a URL scheme") + "://".len();
    let authority_end = base[authority_start..]
        .find('/')
        .map_or(base.len(), |index| authority_start + index);
    format!("{}/{database}{query}", &base[..authority_end])
}
