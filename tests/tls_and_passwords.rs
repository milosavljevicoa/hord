mod common;

use common::cluster::{Cluster, PASSWORD};
use common::driver::AppDriver;
use common::{query_value, url_spec};
use crossterm::event::KeyCode;
use hord::db::session::OpenError;
use hord::db::{SessionKind, Sessions};

const RIGHT_HOST: &str = "localhost";
const WRONG_HOST: &str = "127.0.0.1";

/// Connects and returns whether both sessions are encrypted.
async fn is_encrypted(cluster: &Cluster, host: &str, query: &str) -> Result<bool, String> {
    let spec = url_spec(cluster.url_with_password(host, query));
    let sessions = match Sessions::open(&spec, None).await {
        Ok(sessions) => sessions,
        Err(OpenError::Failed(error)) => return Err(error.message),
        Err(OpenError::PasswordRequired) => panic!("the URL has a password"),
    };
    let sql = "select ssl from pg_stat_ssl where pid = pg_backend_pid()";
    let editor = query_value(&sessions, SessionKind::Editor, sql).await;
    let browse = query_value(&sessions, SessionKind::Browse, sql).await;
    assert_eq!(editor, browse);
    Ok(editor == "t")
}

fn assert_rejected(result: Result<bool, String>, reason: &str) {
    let error = result.expect_err("the connection must be rejected");
    assert!(error.contains(reason), "{error}");
}

#[tokio::test]
async fn disable_does_not_encrypt() {
    let cluster = Cluster::shared_with_tls();
    let encrypted = is_encrypted(&cluster, RIGHT_HOST, "sslmode=disable").await;
    assert_eq!(encrypted, Ok(false));
}

#[tokio::test]
async fn prefer_and_require_encrypt_without_checking_the_certificate() {
    let cluster = Cluster::shared_with_tls();
    let wrong_ca = format!("sslmode=require&sslrootcert={}", cluster.other_ca());
    for query in ["", "sslmode=prefer", "sslmode=require", &wrong_ca] {
        assert_eq!(
            is_encrypted(&cluster, WRONG_HOST, query).await,
            Ok(true),
            "{query}"
        );
    }
}

#[tokio::test]
async fn verify_ca_checks_the_chain_but_not_the_host_name() {
    let cluster = Cluster::shared_with_tls();
    let trusted = format!("sslmode=verify-ca&sslrootcert={}", cluster.ca());
    assert_eq!(is_encrypted(&cluster, RIGHT_HOST, &trusted).await, Ok(true));
    assert_eq!(is_encrypted(&cluster, WRONG_HOST, &trusted).await, Ok(true));

    let untrusted = format!("sslmode=verify-ca&sslrootcert={}", cluster.other_ca());
    assert_rejected(
        is_encrypted(&cluster, RIGHT_HOST, &untrusted).await,
        "invalid peer certificate",
    );
}

#[tokio::test]
async fn verify_full_checks_the_chain_and_the_host_name() {
    let cluster = Cluster::shared_with_tls();
    let trusted = format!("sslmode=verify-full&sslrootcert={}", cluster.ca());
    assert_eq!(is_encrypted(&cluster, RIGHT_HOST, &trusted).await, Ok(true));
    assert_rejected(
        is_encrypted(&cluster, WRONG_HOST, &trusted).await,
        "not valid for name",
    );

    let untrusted = format!("sslmode=verify-full&sslrootcert={}", cluster.other_ca());
    assert_rejected(
        is_encrypted(&cluster, RIGHT_HOST, &untrusted).await,
        "invalid peer certificate",
    );
}

#[tokio::test]
async fn verify_modes_use_the_system_roots_without_a_ca_file() {
    let cluster = Cluster::shared_with_tls();
    for query in ["sslmode=verify-ca", "sslmode=verify-full"] {
        assert_rejected(
            is_encrypted(&cluster, RIGHT_HOST, query).await,
            "UnknownIssuer",
        );
    }
}

#[tokio::test]
async fn unusable_ca_file_is_named() {
    let cluster = Cluster::shared_with_tls();
    let query = "sslmode=verify-full&sslrootcert=/nonexistent/ca.crt";
    assert_rejected(
        is_encrypted(&cluster, RIGHT_HOST, query).await,
        "/nonexistent/ca.crt",
    );
}

#[tokio::test]
async fn server_without_tls_accepts_prefer_but_not_require() {
    let cluster = Cluster::start_without_tls();
    let preferred = is_encrypted(&cluster, RIGHT_HOST, "sslmode=prefer").await;
    assert_eq!(preferred, Ok(false));
    for mode in ["require", "verify-ca", "verify-full"] {
        let query = format!("sslmode={mode}");
        let result = is_encrypted(&cluster, RIGHT_HOST, &query).await;
        assert_rejected(result, "server does not support TLS");
    }
}

#[tokio::test]
async fn missing_password_is_asked_for_and_kept_for_reconnecting() {
    let cluster = Cluster::shared_with_tls();
    let url = cluster.url(RIGHT_HOST, "application_name=reconnecting");
    let mut app = AppDriver::open(url_spec(url));
    app.wait_for("Password for localhost").await;

    app.type_text("wrong");
    app.press(KeyCode::Enter);
    app.wait_for("password authentication failed").await;

    app.type_text(PASSWORD);
    app.press(KeyCode::Enter);
    app.wait_for("idle").await;

    let spec = url_spec(cluster.url_with_password(RIGHT_HOST, ""));
    let other = Sessions::open(&spec, None).await.unwrap();
    // Only the sessions of this test, because other tests use the same server.
    let terminate = "select count(pg_terminate_backend(pid)) from pg_stat_activity \
                     where application_name = 'reconnecting'";
    assert_eq!(
        query_value(&other, SessionKind::Browse, terminate).await,
        "2"
    );
    app.wait_for("Press R to reconnect").await;
    app.press(KeyCode::Char('R'));
    app.wait_for("idle").await;
}

#[tokio::test]
async fn wrong_password_in_the_url_shows_the_error_and_asks() {
    let cluster = Cluster::shared_with_tls();
    let url = cluster.url_with_password(RIGHT_HOST, "");
    let mut app = AppDriver::open(url_spec(url.replace(PASSWORD, "wrong")));
    app.wait_for("password authentication failed").await;
    assert!(app.screen().contains("Password for localhost"));
}
