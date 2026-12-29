mod common;

use std::time::Duration;

use common::driver::AppDriver;
use common::{TestDb, database_with, execute, query_value, url_spec};
use crossterm::event::{KeyCode, KeyModifiers};
use hord::db::{SessionKind, Sessions};
use tokio::time::sleep;

const ROLLED_BACK: &str = "Nothing was committed";

/// Opens the only table of the database.
async fn open_table(db: &TestDb) -> AppDriver {
    let mut app = AppDriver::open(url_spec(db.url()));
    app.wait_for("idle").await;
    app.type_text("jlj");
    app.press(KeyCode::Enter);
    app.wait_for(" of ").await;
    app
}

/// Gives the selected cell another value.
fn edit(app: &mut AppDriver, value: &str) {
    app.type_text("e");
    replace_text(app, value);
}

/// Replaces every line in the cell editor and saves.
fn replace_text(app: &mut AppDriver, value: &str) {
    app.type_text("0v");
    app.press_with(KeyCode::Char('G'), KeyModifiers::SHIFT);
    app.type_text("$");
    app.type_text("d");
    app.paste(value);
    app.press_with(KeyCode::Char('s'), KeyModifiers::CONTROL);
    let screen = app.screen();
    assert!(!screen.contains("Ctrl-S save"), "not saved: {screen}");
}

async fn commit(app: &mut AppDriver, expected: &str) {
    app.type_text("w");
    app.wait_for("BEGIN;").await;
    app.type_text("y");
    app.wait_for(expected).await;
}

/// One value, read by another connection.
async fn value(db: &TestDb, sql: &str) -> String {
    let sessions = Sessions::open(&url_spec(db.url()), None).await.unwrap();
    query_value(&sessions, SessionKind::Editor, sql).await
}

/// Waits until a query of another connection answers `t`.
async fn wait_until(db: &TestDb, condition: &str) {
    for _ in 0..200 {
        if value(db, condition).await == "t" {
            return;
        }
        sleep(Duration::from_millis(50)).await;
    }
    panic!("never true: {condition}");
}

#[tokio::test]
async fn special_characters_and_names_arrive_unchanged() {
    let db = database_with(
        "create schema \"My \"\"Schema\"\"\";
         create table \"My \"\"Schema\"\"\".\"it's a \\ table\"
             (\"the \"\"Key\"\"\" text primary key, \"select\" text, plain text);
         insert into \"My \"\"Schema\"\"\".\"it's a \\ table\" values (E'k''\\\\\"', 'old', 'x');
         drop schema public;",
    )
    .await;
    let setting = "set standard_conforming_strings = off";
    execute(&db, &format!("alter database {} {setting}", db.name())).await;
    let mut app = open_table(&db).await;
    app.type_text("l");
    let text = "it's \\ \"x\" \\' ; --\n\ttab\n日本 🎉 $1 '); DROP TABLE x; --\\";
    edit(&mut app, text);
    app.type_text("D");
    app.type_text("h");
    edit(&mut app, "\\");
    commit(&mut app, "committed, 2 rows affected").await;
    let sql = "select string_agg(\"select\", '|' order by \"the \"\"Key\"\"\" = chr(92)) ||
             '|' || bool_and(plain = 'x') || count(*) from \"My \"\"Schema\"\"\".\"it's a \\ table\"";
    assert_eq!(value(&db, sql).await, format!("{text}|{text}|true2"));
}

#[tokio::test]
async fn a_conflicting_change_rolls_back_the_whole_commit() {
    let db = database_with(
        "create table t (id int primary key, a text, b text);
         insert into t values (1, 'a', 'b'), (2, 'a', 'b'), (3, 'a', 'b');",
    )
    .await;
    let mut app = open_table(&db).await;
    app.type_text("l");
    edit(&mut app, "mine");
    app.type_text("j");
    edit(&mut app, "mine");
    app.type_text("jd");
    // A change of another column is no conflict, a change of the same column is one.
    execute(
        &db,
        "update t set b = 'theirs' where id = 1; update t set a = 'theirs' where id = 2",
    )
    .await;
    commit(&mut app, "The row was changed or deleted by someone else").await;
    let screen = app.screen();
    assert!(
        screen.contains(r#"SET "a" = 'mine' WHERE "id" = '2' AND "a" = 'a';"#),
        "{screen}"
    );
    assert!(screen.contains("3 changes pending"), "{screen}");
    let rows = "select string_agg(concat_ws(',', id, a, b), ' ' order by id) from t";
    assert_eq!(value(&db, rows).await, "1,a,theirs 2,theirs,b 3,a,b");

    // Without the conflicting edit, the other changes commit.
    app.type_text("k");
    edit(&mut app, "a");
    commit(&mut app, "committed, 2 rows affected").await;
    app.wait_for("theirs").await;
    assert_eq!(value(&db, rows).await, "1,mine,theirs 2,theirs,b");
}

#[tokio::test]
async fn a_failed_statement_rolls_back_the_earlier_ones() {
    let db = database_with(
        "create table t (id int primary key, n int check (n < 10), parent int,
             foreign key (parent) references t deferrable initially deferred);
         insert into t values (1, 1), (2, 2);",
    )
    .await;
    let mut app = open_table(&db).await;
    app.type_text("l");
    edit(&mut app, "5");
    app.type_text("j");
    edit(&mut app, "50");
    commit(&mut app, ROLLED_BACK).await;
    let screen = app.screen();
    assert!(screen.contains("violates check constraint"), "{screen}");
    assert!(screen.contains(r#"SET "n" = '50'"#), "{screen}");
    let numbers = "select string_agg(n::text, ',' order by id) from t";
    assert_eq!(value(&db, numbers).await, "1,2");

    // This one fails only when `COMMIT` checks the constraint.
    app.type_text("ul");
    edit(&mut app, "99");
    commit(&mut app, "violates foreign key constraint").await;
    assert!(app.screen().contains("Statement: COMMIT;"));
    assert_eq!(value(&db, numbers).await, "1,2");

    app.type_text("u");
    commit(&mut app, "committed, 1 row affected").await;
    assert_eq!(value(&db, numbers).await, "5,2");
}

#[tokio::test]
async fn rows_with_a_key_of_two_columns_change_alone() {
    let db = database_with(
        "create table t (note text, b int, a text, primary key (a, b));
         insert into t values ('x', 1, 'k'), ('x', 2, 'k'), ('x', 1, 'l');",
    )
    .await;
    let mut app = open_table(&db).await;
    edit(&mut app, "changed");
    app.type_text("jd");
    app.type_text("jl");
    edit(&mut app, "9");
    commit(&mut app, "committed, 3 rows affected").await;
    let rows = "select string_agg(concat_ws(',', a, b, note), ' ' order by a, b) from t";
    assert_eq!(value(&db, rows).await, "k,1,changed l,9,x");
}

/// Each type is edited once with the right old value and once after another connection changed it.
#[tokio::test]
async fn every_type_checks_its_old_value() {
    let db = database_with(
        "create extension citext;
         create type mood as enum ('sad', 'happy');
         create type pair as (a int, b text);
         create domain document as json;
         create domain moods as mood[];
         create table t (
             id regclass primary key, c_json json, c_jsonb jsonb, c_xml xml, c_jsons json[],
             c_pair pair, c_box box, c_class regclass, c_document document, c_moods moods,
             c_mood mood, c_range int4range, c_varchar varchar(9), c_char char(5), c_cidr cidr,
             c_float float8, c_time timestamptz, c_bytes bytea, c_bit bit(3), c_interval interval,
             c_citext citext
         );
         create function row_of(key regclass) returns t language sql as $$ select
             key, '{\"a\":  1}'::json, '{\"a\": 1}'::jsonb, '<a/>'::xml, array['1'::json],
             row(1, 'x y')::pair, '(1,1),(0,0)'::box, 'pg_class'::regclass, '[1,  2]'::document,
             '{sad,happy}'::moods, 'sad'::mood, '[1,5)'::int4range, 'v'::varchar(9), 'c'::char(5),
             '10.0.0.0/8'::cidr, 0.1::float8 + 0.2, '2024-01-01 00:00:00.123456+00'::timestamptz,
             '\\xdead'::bytea, '101'::bit(3), '1 day 02:03'::interval, 'Text'::citext $$;
         insert into t select (row_of('pg_class')).*;
         insert into t select (row_of('pg_type')).*;",
    )
    .await;
    let new_values = [
        "{\"b\": 2}",
        "{\"b\": 2}",
        "<b/>",
        "{2}",
        "(2,z)",
        "(2,2),(1,1)",
        "pg_type",
        "[3]",
        "{happy}",
        "happy",
        "[2,3)",
        "w",
        "d",
        "11.0.0.0/8",
        "0.5",
        "2025-01-01 00:00:00+00",
        "\\xbeef",
        "010",
        "3 days",
        "Other",
    ];
    let mut app = open_table(&db).await;
    for new_value in new_values {
        app.type_text("l");
        edit(&mut app, new_value);
    }
    commit(&mut app, "committed, 1 row affected").await;
    let is_new =
        "select c_json->>'b' = '2' and c_jsons::text = '{2}' and c_box::text = '(2,2),(1,1)'
         and c_class = 'pg_type'::regclass and c_citext = 'Other' from t
         where id = 'pg_type'::regclass";
    assert_eq!(value(&db, is_new).await, "t");

    // Changes that `=` cannot see, or that it cannot compare at all.
    for (column, position, mine, theirs) in [
        ("c_json", 1, "[]", "{\"a\": 1}"),
        ("c_box", 6, "(9,9),(8,8)", "(3,3),(2,2)"),
        ("c_class", 7, "pg_type", "pg_index"),
    ] {
        let mut app = open_table(&db).await;
        app.type_text("j");
        app.type_text(&"l".repeat(position));
        edit(&mut app, mine);
        let change = format!("update t set {column} = '{theirs}' where id = 'pg_class'::regclass");
        execute(&db, &change).await;
        commit(&mut app, "changed or deleted by someone else").await;
    }
}

#[tokio::test]
async fn a_table_without_a_key_takes_only_new_rows() {
    let db =
        database_with("create table t (a text, b text); insert into t values ('x', 'y');").await;
    let mut app = open_table(&db).await;
    for key in ["e", "d", "D", "x"] {
        app.type_text(key);
        app.wait_for("public.t has no primary key").await;
    }
    app.type_text("ol");
    edit(&mut app, "new");
    commit(&mut app, "committed, 1 row affected").await;
    let rows = "select string_agg(concat(a, ',', b, ',', a is null), ' ' order by b) from t";
    assert_eq!(value(&db, rows).await, ",new,t x,y,f");
}

#[tokio::test]
async fn new_and_duplicated_rows_get_defaults_keys_and_generated_values() {
    let db = database_with(
        "create table t (
             id int generated always as identity primary key, name text default 'unnamed',
             note text, doubled int generated always as (1 + 1) stored
         );
         insert into t (name, note) values ('first', '');",
    )
    .await;
    let mut app = open_table(&db).await;
    app.type_text("jDgo");
    app.type_text("llx");
    let screen = app.screen();
    assert!(screen.contains("<default>"), "{screen}");
    commit(&mut app, "committed, 2 rows affected").await;
    let rows =
        "select string_agg(format('%s,%s,%L,%s', id, name, note, doubled), ' ' order by id) from t";
    assert_eq!(
        value(&db, rows).await,
        "1,first,'',2 2,first,'',2 3,unnamed,NULL,2"
    );
}

#[tokio::test]
async fn an_insert_that_a_trigger_skips_is_no_success() {
    let db = database_with(
        "create table t (id int primary key);
         create function skip() returns trigger language plpgsql as 'begin return null; end';
         create trigger skip before insert on t for each row execute function skip();",
    )
    .await;
    let mut app = AppDriver::open(url_spec(db.url()));
    app.wait_for("idle").await;
    app.type_text("jj");
    app.press(KeyCode::Enter);
    app.wait_for("0 rows").await;
    app.type_text("o");
    edit(&mut app, "1");
    commit(&mut app, "A statement affected 0 rows instead of 1").await;
}

const LOCKED: &str = "select count(*) > 0 from pg_stat_activity
     where application_name = 'hord browse' and wait_event_type = 'Lock'
         and datname = current_database()";

#[tokio::test]
async fn ctrl_c_cancels_a_commit_that_waits_and_rolls_it_back() {
    let db = database_with(
        "create table t (id int primary key, a text); insert into t values (1, 'a'), (2, 'a');",
    )
    .await;
    let other = Sessions::open(&url_spec(db.url()), None).await.unwrap();
    let lock = "begin; select * from t where id = 2 for update";
    let holder = other.client(SessionKind::Editor);
    holder.batch_execute(lock).await.unwrap();

    let mut app = open_table(&db).await;
    app.type_text("l");
    edit(&mut app, "b");
    app.type_text("j");
    edit(&mut app, "b");
    commit(&mut app, "committing 2 changes").await;
    wait_until(&db, LOCKED).await;
    app.press_with(KeyCode::Char('c'), KeyModifiers::CONTROL);
    app.wait_for("The commit was cancelled").await;
    let rows = "select string_agg(a, ',' order by id) from t";
    assert_eq!(value(&db, rows).await, "a,a");

    holder.batch_execute("rollback").await.unwrap();
    commit(&mut app, "committed, 2 rows affected").await;
    assert_eq!(value(&db, rows).await, "b,b");
}

/// A table whose changes take a while to commit, or to reach the `COMMIT`.
async fn slow_table(when: &str) -> TestDb {
    database_with(&format!(
        "create table t (id int primary key, a text);
         insert into t values (1, 'a');
         create function wait() returns trigger language plpgsql
             as 'begin perform pg_sleep(1.5); return null; end';
         create constraint trigger wait after update on t deferrable initially {when}
             for each row execute function wait();"
    ))
    .await
}

const WAITING_IN: &str = "select count(*) > 0 from pg_stat_activity
     where application_name = 'hord browse' and wait_event = 'PgSleep'
         and datname = current_database() and query ~ ";

async fn end_session(db: &TestDb, name: &str) {
    let sql = format!(
        "select pg_terminate_backend(pid) from pg_stat_activity
         where application_name = 'hord {name}' and pid <> pg_backend_pid() and datname = current_database()"
    );
    execute(db, &sql).await;
}

#[tokio::test]
async fn losing_the_connection_during_the_commit_leaves_the_outcome_unknown() {
    let db = slow_table("deferred").await;
    let mut app = open_table(&db).await;
    app.type_text("l");
    edit(&mut app, "b");
    commit(&mut app, "committing 1 change").await;
    wait_until(&db, &format!("{WAITING_IN} '^COMMIT'")).await;
    end_session(&db, "browse").await;
    app.wait_for("its outcome is unknown").await;
    app.wait_for("Press R to reconnect").await;
    let screen = app.screen();
    assert!(screen.contains("its outcome is unknown"), "{screen}");

    app.type_text("R");
    app.wait_for("reconnect and review").await;
    app.type_text("c");
    app.wait_for("BEGIN;").await;
    assert_eq!(value(&db, "select a from t").await, "a");
    app.type_text("y");
    app.wait_for("committed, 1 row affected").await;
    assert_eq!(value(&db, "select a from t").await, "b");
}

#[tokio::test]
async fn losing_the_connection_before_the_commit_changes_nothing() {
    let db = slow_table("immediate").await;
    let mut app = open_table(&db).await;
    app.type_text("l");
    edit(&mut app, "b");
    commit(&mut app, "committing 1 change").await;
    wait_until(&db, &format!("{WAITING_IN} '^UPDATE'")).await;
    end_session(&db, "browse").await;
    app.wait_for("Press R to reconnect").await;
    let screen = app.screen();
    assert!(
        screen.contains(ROLLED_BACK) && !screen.contains("unknown"),
        "{screen}"
    );
    assert_eq!(value(&db, "select a from t").await, "a");
}

#[tokio::test]
async fn a_commit_is_answered_even_if_the_other_session_ends() {
    let db = slow_table("deferred").await;
    let mut app = open_table(&db).await;
    app.type_text("l");
    edit(&mut app, "b");
    commit(&mut app, "committing 1 change").await;
    wait_until(&db, &format!("{WAITING_IN} '^COMMIT'")).await;
    end_session(&db, "editor").await;
    app.wait_for("Press R to reconnect").await;
    let screen = app.screen();
    assert!(!screen.contains("pending"), "{screen}");
    assert_eq!(value(&db, "select a from t").await, "b");
}

#[tokio::test]
async fn copied_rows_are_what_the_grid_shows() {
    let db = database_with(
        "create table t (id int primary key, a text);
         insert into t values (1, E'tab\\there'), (2, null), (3, 'plain');",
    )
    .await;
    let mut app = open_table(&db).await;
    app.type_text("Vjy");
    app.wait_for("copied 2 rows").await;
    assert_eq!(app.clipboard(), "id\ta\n1\t\"tab\there\"\n2\t");
    app.type_text("gly");
    app.wait_for("copied the cell").await;
    assert_eq!(app.clipboard(), "tab\there");
}
