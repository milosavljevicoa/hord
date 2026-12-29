mod changes;
mod help;
mod mouse;
mod recall;

use std::time::Duration;

use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use ratatui::Terminal;
use ratatui::backend::TestBackend;

use super::*;
use crate::db::{
    BrowseQuery, ColumnInfo, DatabaseNames, Listing, Outcome, PAGE_SIZE, PreviewOptions,
    PreviewPage, QueryEvent, RESULT_PAGE_SIZE, RequestId, ResultColumn, ResultEnd, Schema,
    ServerNotice, Sort, SortDirection, TableNames, TableRef, TableStructure,
};
use crate::sql::Filter;

pub fn spec(name: &str, read_only: bool) -> ConnectionSpec {
    ConnectionSpec {
        name: Some(name.into()),
        url: format!("postgres://me@{name}.example.com/app"),
        read_only,
    }
}

fn url_spec() -> ConnectionSpec {
    ConnectionSpec {
        name: None,
        url: "postgres://me@localhost:6000/app".into(),
        read_only: false,
    }
}

fn picker() -> App {
    App::new(Launch {
        saved: vec![
            spec("local", false),
            spec("prod", true),
            spec("staging", false),
        ],
        ..Launch::default()
    })
    .0
}

/// An app opened from a URL, and its first attempt.
fn opened_from_url() -> (App, AttemptId) {
    let (app, commands) = App::new(Launch {
        open: Some(url_spec()),
        ..Launch::default()
    });
    (app, attempt(&commands))
}

fn connected() -> (App, AttemptId) {
    let (mut app, attempt) = opened_from_url();
    connect(&mut app, attempt);
    (app, attempt)
}

/// Connects and lists the tables.
fn connect(app: &mut App, attempt: AttemptId) {
    let database = "app".into();
    let commands = app
        .update(AppEvent::Db(DbEvent::Connected { attempt, database }))
        .db;
    if !commands.is_empty() {
        let (tables, names) = tree_requests(&commands);
        list_tables(app, tables, sample_schemas());
        load_names(app, names, Ok(sample_names()));
    }
}

fn attempt(commands: &[DbCommand]) -> AttemptId {
    match commands {
        [DbCommand::Connect { attempt, .. }] => *attempt,
        other => panic!("expected one Connect command, got {other:?}"),
    }
}

fn typed_password(commands: &[DbCommand]) -> Option<Password> {
    match commands {
        [DbCommand::Connect { password, .. }] => password.clone(),
        other => panic!("expected one Connect command, got {other:?}"),
    }
}

fn press(app: &mut App, code: KeyCode) -> Vec<DbCommand> {
    press_with(app, code, KeyModifiers::NONE)
}

fn press_with(app: &mut App, code: KeyCode, modifiers: KeyModifiers) -> Vec<DbCommand> {
    app.update(AppEvent::Terminal(Event::Key(KeyEvent::new(
        code, modifiers,
    ))))
    .db
}

fn ctrl_c(app: &mut App) -> Vec<DbCommand> {
    press_with(app, KeyCode::Char('c'), KeyModifiers::CONTROL)
}

fn type_text(app: &mut App, text: &str) {
    for character in text.chars() {
        press(app, KeyCode::Char(character));
    }
}

fn wrong_password(attempt: AttemptId) -> AppEvent {
    let error = DbError {
        message: "password authentication failed for user \"me\"".into(),
        sqlstate: Some("28P01".into()),
        ..DbError::default()
    };
    AppEvent::Db(DbEvent::ConnectFailed { attempt, error })
}

fn refused(attempt: AttemptId) -> AppEvent {
    let error = DbError::new("error connecting to server: Connection refused");
    AppEvent::Db(DbEvent::ConnectFailed { attempt, error })
}

fn lost(attempt: AttemptId) -> AppEvent {
    let error = DbError::new("connection closed");
    AppEvent::Db(DbEvent::ConnectionLost { attempt, error })
}

fn draw(app: &mut App, width: u16, height: u16) -> Terminal<TestBackend> {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal
        .draw(|frame| crate::ui::render(app, frame))
        .unwrap();
    terminal
}

fn screen(app: &mut App) -> String {
    draw(app, 100, 20).backend().to_string()
}

fn focus(app: &App) -> Panel {
    match &app.screen {
        Screen::Connection(Connection {
            workspace: Some(workspace),
            ..
        }) => workspace.focus,
        _ => panic!("no workspace"),
    }
}

#[test]
fn picker_lists_connections_and_marks_read_only() {
    let mut app = picker();
    app.warning =
        Some("Other users can read a password in config.toml. Set the file mode to 600.".into());
    insta::assert_snapshot!(screen(&mut app));
}

#[test]
fn picker_selection_stays_inside_the_list() {
    let mut app = picker();
    press(&mut app, KeyCode::Char('k'));
    assert_eq!(app.selected, 0);
    for _ in 0..5 {
        press(&mut app, KeyCode::Char('j'));
    }
    assert_eq!(app.selected, 2);
    press(&mut app, KeyCode::Char('k'));
    assert_eq!(app.selected, 1);
}

#[test]
fn enter_connects_to_the_selected_connection() {
    let mut app = picker();
    let commands = press(&mut app, KeyCode::Enter);
    let expected = DbCommand::Connect {
        attempt: AttemptId::default().next(),
        spec: spec("local", false),
        password: None,
    };
    assert_eq!(commands, [expected]);
    assert!(app.is_animating());
    insta::assert_snapshot!(screen(&mut app));
}

#[test]
fn failure_returns_to_the_picker_with_the_same_selection() {
    let mut app = picker();
    press(&mut app, KeyCode::Char('j'));
    press(&mut app, KeyCode::Char('j'));
    let attempt = attempt(&press(&mut app, KeyCode::Enter));
    app.update(refused(attempt));
    assert_eq!(app.selected, 2);
    insta::assert_snapshot!(screen(&mut app));
}

#[test]
fn failure_of_a_url_offers_to_retry() {
    let (mut app, first) = opened_from_url();
    app.update(refused(first));
    insta::assert_snapshot!(screen(&mut app));

    let second = attempt(&press(&mut app, KeyCode::Char('R')));
    assert_ne!(first, second);
}

#[test]
fn ctrl_c_cancels_connecting_and_ignores_the_late_reply() {
    let (mut app, attempt) = opened_from_url();
    assert_eq!(ctrl_c(&mut app), [DbCommand::CancelConnect]);
    connect(&mut app, attempt);
    assert!(screen(&mut app).contains("Connecting was cancelled"));

    let mut app = picker();
    press(&mut app, KeyCode::Enter);
    ctrl_c(&mut app);
    assert!(matches!(app.screen, Screen::Picker { .. }));
}

#[test]
fn ctrl_c_never_quits() {
    let (connected, _) = connected();
    for mut app in [picker(), connected] {
        assert_eq!(ctrl_c(&mut app), []);
        assert!(!app.should_quit());
    }
}

#[test]
fn password_prompt_is_masked_and_takes_app_keys_as_text() {
    let (mut app, attempt) = opened_from_url();
    app.update(AppEvent::Db(DbEvent::PasswordRequired { attempt }));
    type_text(&mut app, "q1Rx");
    press(&mut app, KeyCode::Backspace);
    assert!(!app.should_quit());
    let screen = screen(&mut app);
    assert!(!screen.contains("q1R"));
    insta::assert_snapshot!(screen);

    let commands = press(&mut app, KeyCode::Enter);
    assert_eq!(typed_password(&commands), Some(Password::new("q1R")));
}

#[test]
fn wrong_password_asks_again_and_forgets_the_old_one() {
    let (mut app, first) = opened_from_url();
    app.update(AppEvent::Db(DbEvent::PasswordRequired { attempt: first }));
    type_text(&mut app, "wrong");
    let second = attempt(&press(&mut app, KeyCode::Enter));
    app.update(wrong_password(second));
    insta::assert_snapshot!(screen(&mut app));

    type_text(&mut app, "right");
    let commands = press(&mut app, KeyCode::Enter);
    assert_eq!(typed_password(&commands), Some(Password::new("right")));
}

#[test]
fn password_prompt_can_be_cancelled() {
    let (mut app, attempt) = opened_from_url();
    app.update(AppEvent::Db(DbEvent::PasswordRequired { attempt }));
    press(&mut app, KeyCode::Esc);
    assert_eq!(app.key_context(), KeyContext::Offline);
}

#[test]
fn connected_layout_shows_panels_and_status() {
    let (mut app, _) = connected();
    insta::assert_snapshot!(screen(&mut app));
}

#[test]
fn number_keys_change_focus_and_tab_does_not() {
    let (mut app, _) = connected();
    assert_eq!(focus(&app), Panel::Tree);
    press(&mut app, KeyCode::Char('3'));
    assert_eq!(focus(&app), Panel::Grid);
    press(&mut app, KeyCode::Tab);
    assert_eq!(focus(&app), Panel::Grid);
    press(&mut app, KeyCode::Char('2'));
    assert_eq!(focus(&app), Panel::Editor);
    press(&mut app, KeyCode::Char('1'));
    assert_eq!(focus(&app), Panel::Tree);
}

#[test]
fn q_quits() {
    let (connected, _) = connected();
    let (connecting, _) = opened_from_url();
    for mut app in [picker(), connected, connecting] {
        press(&mut app, KeyCode::Char('q'));
        assert!(app.should_quit());
    }
}

#[test]
fn q_does_not_quit_while_something_is_open_on_top() {
    let (mut help, _) = connected();
    press(&mut help, KeyCode::Char('?'));
    let mut help_in_picker = picker();
    press(&mut help_in_picker, KeyCode::Char('?'));
    for mut app in [
        help,
        help_in_picker,
        viewing(VIEWED_JSON),
        searching_viewer("a"),
        recall::showing_history(),
        recall::showing_favorites(),
    ] {
        let before = screen(&mut app);
        press(&mut app, KeyCode::Char('q'));
        assert!(!app.should_quit() && app.question.is_none());
        assert_eq!(screen(&mut app), before);
    }
}

#[test]
fn lost_connection_keeps_the_workspace_and_reconnects_on_request() {
    let (mut app, first) = opened_from_url();
    app.update(AppEvent::Db(DbEvent::PasswordRequired { attempt: first }));
    type_text(&mut app, "pw");
    let second = attempt(&press(&mut app, KeyCode::Enter));
    connect(&mut app, second);
    press(&mut app, KeyCode::Char('3'));

    app.update(lost(second));
    insta::assert_snapshot!(screen(&mut app));

    let commands = press(&mut app, KeyCode::Char('R'));
    assert_eq!(typed_password(&commands), Some(Password::new("pw")));
    connect(&mut app, attempt(&commands));
    assert_eq!(focus(&app), Panel::Grid);
    assert!(screen(&mut app).contains("idle"));
}

#[test]
fn r_does_nothing_while_connected() {
    let (mut app, _) = connected();
    assert_eq!(press(&mut app, KeyCode::Char('R')), []);
}

#[test]
fn every_screen_renders_at_any_size() {
    let mut failed_picker = picker();
    let picker_attempt = attempt(&press(&mut failed_picker, KeyCode::Enter));
    failed_picker.update(refused(picker_attempt));
    let (connecting, _) = opened_from_url();
    let (mut asking, asking_attempt) = opened_from_url();
    asking.update(wrong_password(asking_attempt));
    let (mut failed, failed_attempt) = opened_from_url();
    failed.update(refused(failed_attempt));
    let (up, _) = connected();
    let (mut down, down_attempt) = connected();
    down.update(lost(down_attempt));

    let mut apps = [
        picker(),
        failed_picker,
        connecting,
        asking,
        failed,
        up,
        down,
        previewing(),
        failed_script(),
        asking_to_quit(),
        asking_to_run("delete from t; drop table s"),
        typing_filter("status = 'paid"),
        searching("row 1"),
        showing_structure(),
        viewing(VIEWED_JSON),
        searching_viewer("日本"),
        completing("select * from "),
        recall::showing_history(),
        recall::showing_favorites(),
        recall::naming("select 1"),
        changes::changed(),
        changes::reviewing(),
        changes::editing_json(),
        changes::asked_to_open_another_table(),
    ];
    for app in &mut apps {
        for width in (0..40).chain([80, 300]) {
            for height in (0..16).chain([24, 100]) {
                draw(app, width, height);
            }
        }
    }
}

fn schema(name: &str, tables: &[&str]) -> Schema {
    Schema {
        name: name.into(),
        tables: tables.iter().map(|table| (*table).into()).collect(),
    }
}

fn sample_schemas() -> Vec<Schema> {
    vec![
        schema("archive", &["old_invoices"]),
        schema("public", &["Odd Name", "customers", "orders"]),
    ]
}

fn list_tables(app: &mut App, request: RequestId, schemas: Vec<Schema>) {
    let result = Ok(schemas);
    app.update(AppEvent::Db(DbEvent::TablesListed { request, result }));
}

fn sample_names() -> DatabaseNames {
    let table = |schema: &str, name: &str, columns: &[&str]| TableNames {
        table: TableRef::new(schema, name),
        is_in_search_path: schema == "public",
        columns: columns.iter().map(|column| (*column).into()).collect(),
    };
    DatabaseNames {
        schemas: vec!["archive".into(), "public".into()],
        tables: vec![
            table("archive", "old_invoices", &["id", "summary"]),
            table("public", "Odd Name", &["id", "Weird Column"]),
            table("public", "customers", &["id", "name", "credit"]),
            table("public", "orders", &["id", "customer_id", "status"]),
        ],
    }
}

fn load_names(app: &mut App, request: RequestId, result: Result<DatabaseNames, DbError>) {
    app.update(AppEvent::Db(DbEvent::NamesLoaded { request, result }));
}

/// The requests for the tree and for the suggested names, which a refresh sends together.
fn tree_requests(commands: &[DbCommand]) -> (RequestId, RequestId) {
    match commands {
        [
            DbCommand::Browse {
                request: tables,
                query: BrowseQuery::ListTables,
            },
            DbCommand::Browse {
                request: names,
                query: BrowseQuery::LoadNames,
            },
        ] => (*tables, *names),
        other => panic!("expected the two requests of a refresh, got {other:?}"),
    }
}

/// The only new request, after any cancelled ones.
fn request(commands: &[DbCommand]) -> (RequestId, BrowseQuery) {
    match commands {
        [
            cancelled @ ..,
            DbCommand::Browse {
                request: id, query, ..
            },
        ] if cancelled
            .iter()
            .all(|command| matches!(command, DbCommand::CancelRequest(_))) =>
        {
            (*id, query.clone())
        }
        other => panic!("expected one Browse command, got {other:?}"),
    }
}

fn page(number: u64, rows: Vec<Vec<Option<String>>>, has_next: bool) -> PreviewPage {
    let column = |name: &str| ColumnInfo {
        name: name.into(),
        type_name: "text".into(),
        nullable: true,
        has_default: false,
        is_primary_key: false,
        is_generated: false,
        is_identity_always: false,
        has_equality: true,
    };
    PreviewPage {
        number,
        columns: vec![column("id"), column("name"), column("note")],
        rows,
        has_next,
        estimated_total: Some(1_234_567),
    }
}

fn full_page(number: u64, has_next: bool) -> PreviewPage {
    let first = number * PAGE_SIZE + 1;
    let rows = (first..first + PAGE_SIZE)
        .map(|id| vec![Some(id.to_string()), Some(format!("Row {id}")), None])
        .collect();
    page(number, rows, has_next)
}

fn load(app: &mut App, request: RequestId, page: PreviewPage) {
    let result = Ok(page);
    app.update(AppEvent::Db(DbEvent::PageLoaded { request, result }));
}

/// Finds the table with the filter and opens it.
fn open_table(app: &mut App, name: &str) -> Vec<DbCommand> {
    type_text(app, "1/");
    press_with(app, KeyCode::Char('u'), KeyModifiers::CONTROL);
    type_text(app, name);
    press(app, KeyCode::Enter);
    let commands = press(app, KeyCode::Enter);
    type_text(app, "1");
    press(app, KeyCode::Esc);
    type_text(app, "3");
    commands
}

fn previewing() -> App {
    let (mut app, _) = connected();
    let (id, _) = request(&open_table(&mut app, "orders"));
    load(&mut app, id, full_page(0, true));
    app
}

#[test]
fn connecting_lists_the_tables() {
    let (mut app, attempt) = opened_from_url();
    let commands = app.update(AppEvent::Db(DbEvent::Connected {
        attempt,
        database: "app".into(),
    }));
    let (tables, names) = tree_requests(&commands.db);
    assert!(screen(&mut app).contains("loading tables"));
    list_tables(&mut app, tables, sample_schemas());
    assert!(screen(&mut app).contains("loading names for suggestions"));
    load_names(&mut app, names, Ok(sample_names()));
    assert!(screen(&mut app).contains("idle"));
}

#[test]
fn tree_moves_expands_and_collapses() {
    let (mut app, _) = connected();
    type_text(&mut app, "jl");
    assert!(screen(&mut app).contains("old_invoices"));
    type_text(&mut app, "h");
    assert!(!screen(&mut app).contains("old_invoices"));
    type_text(&mut app, "hh");
    assert!(!screen(&mut app).contains("public"));
    type_text(&mut app, "l");
    assert!(screen(&mut app).contains("public"));
}

#[test]
fn enter_opens_only_tables() {
    let (mut app, _) = connected();
    assert_eq!(press(&mut app, KeyCode::Enter), []);
    type_text(&mut app, "jjj");
    let (_, query) = request(&press(&mut app, KeyCode::Enter));
    let table = TableRef::new("public", "Odd Name");
    assert_eq!(
        query,
        BrowseQuery::LoadPage {
            table,
            options: PreviewOptions::default(),
            page: 0
        }
    );
    assert_eq!(focus(&app), Panel::Grid);
}

#[test]
fn refresh_keeps_the_selection_and_expanded_schemas() {
    let (mut app, _) = connected();
    type_text(&mut app, "jljjjj");
    let (id, names) = tree_requests(&press(&mut app, KeyCode::Char('r')));
    let schemas = vec![
        schema("added", &["new_table"]),
        schema("archive", &["old_invoices"]),
        schema("public", &["customers", "orders"]),
    ];
    list_tables(&mut app, id, schemas);
    load_names(&mut app, names, Ok(sample_names()));
    insta::assert_snapshot!(screen(&mut app));
    let (_, query) = request(&press(&mut app, KeyCode::Enter));
    let table = TableRef::new("public", "customers");
    assert_eq!(
        query,
        BrowseQuery::LoadPage {
            table,
            options: PreviewOptions::default(),
            page: 0
        }
    );
}

#[test]
fn refresh_moves_the_selection_of_a_dropped_table() {
    let (mut app, _) = connected();
    type_text(&mut app, "jjjjj");
    let (id, _) = tree_requests(&press(&mut app, KeyCode::Char('r')));
    list_tables(&mut app, id, vec![schema("public", &["customers"])]);
    let (_, query) = request(&press(&mut app, KeyCode::Enter));
    let table = TableRef::new("public", "customers");
    assert_eq!(
        query,
        BrowseQuery::LoadPage {
            table,
            options: PreviewOptions::default(),
            page: 0
        }
    );
}

#[test]
fn filter_matches_while_typing_and_takes_app_keys_as_text() {
    let (mut app, _) = connected();
    type_text(&mut app, "/ORD");
    insta::assert_snapshot!(screen(&mut app));
    type_text(&mut app, "q1");
    assert!(!app.should_quit());
    assert!(screen(&mut app).contains("No matching tables"));
    press(&mut app, KeyCode::Esc);
    let cleared = screen(&mut app);
    assert!(cleared.contains("customers") && !cleared.contains("/ORD"));
}

#[test]
fn filter_can_be_kept_and_matches_schema_names() {
    let (mut app, _) = connected();
    type_text(&mut app, "/ARCH");
    press(&mut app, KeyCode::Enter);
    let kept = screen(&mut app);
    assert!(kept.contains("old_invoices") && !kept.contains("customers"));
    type_text(&mut app, "hh");
    assert!(!screen(&mut app).contains("old_invoices"));
    type_text(&mut app, "lj");
    let (_, query) = request(&press(&mut app, KeyCode::Enter));
    let table = TableRef::new("archive", "old_invoices");
    assert_eq!(
        query,
        BrowseQuery::LoadPage {
            table,
            options: PreviewOptions::default(),
            page: 0
        }
    );
}

#[test]
fn preview_shows_rows_and_position() {
    insta::assert_snapshot!(screen(&mut previewing()));
}

#[test]
fn preview_shows_special_values() {
    let (mut app, _) = connected();
    let (id, _) = request(&open_table(&mut app, "orders"));
    let text = |value: &str| Some(value.to_owned());
    let rows = vec![
        vec![text("1"), None, text("null")],
        vec![text("2"), text(""), text("empty")],
        vec![text("3"), text("日本語 🎉"), text("wide")],
        vec![text("4"), text("a\r\nb\n\tc"), text("breaks")],
        vec![text("5"), text(&"long ".repeat(20)), text("cut")],
    ];
    load(&mut app, id, page(0, rows, false));
    insta::assert_snapshot!(screen(&mut app));
}

#[test]
fn pages_turn_only_where_there_are_rows() {
    let mut app = previewing();
    assert_eq!(press(&mut app, KeyCode::Char('p')), []);
    type_text(&mut app, "ljj");
    let (id, query) = request(&press(&mut app, KeyCode::Char('n')));
    let table = TableRef::new("public", "orders");
    assert_eq!(
        query,
        BrowseQuery::LoadPage {
            table,
            options: PreviewOptions::default(),
            page: 1
        }
    );
    assert_eq!(press(&mut app, KeyCode::Char('n')), [], "one at a time");
    assert!(screen(&mut app).contains("1–200 of"), "the old page stays");

    load(&mut app, id, full_page(1, false));
    assert!(screen(&mut app).contains("201–400 of ~1.2M"));
    assert_eq!(press(&mut app, KeyCode::Char('n')), []);
    let (_, query) = request(&press(&mut app, KeyCode::Char('p')));
    assert!(matches!(query, BrowseQuery::LoadPage { page: 0, .. }));
}

#[test]
fn next_page_whose_rows_were_deleted_changes_nothing() {
    let mut app = previewing();
    let (id, _) = request(&press(&mut app, KeyCode::Char('n')));
    load(&mut app, id, page(1, Vec::new(), false));
    assert!(screen(&mut app).contains("1–200 of ~1.2M"));
    assert_eq!(press(&mut app, KeyCode::Char('n')), []);
}

#[test]
fn exact_count_replaces_the_estimate_on_every_page() {
    let mut app = previewing();
    let (id, query) = request(&press(&mut app, KeyCode::Char('c')));
    assert_eq!(
        query,
        BrowseQuery::CountRows {
            table: TableRef::new("public", "orders"),
            filter: None
        }
    );
    assert!(screen(&mut app).contains("counting public.orders"));
    app.update(AppEvent::Db(DbEvent::RowsCounted {
        request: id,
        result: Ok(1_300_000),
    }));
    assert!(screen(&mut app).contains("1–200 of 1,300,000"));
    let (id, _) = request(&press(&mut app, KeyCode::Char('n')));
    load(&mut app, id, full_page(1, true));
    assert!(screen(&mut app).contains("201–400 of 1,300,000"));
}

#[test]
fn late_rows_of_another_table_never_appear() {
    let (mut app, _) = connected();
    let (first, _) = request(&open_table(&mut app, "customers"));
    let commands = open_table(&mut app, "orders");
    assert_eq!(commands[0], DbCommand::CancelRequest(first));
    load(&mut app, first, full_page(0, true));
    let screen = screen(&mut app);
    assert!(!screen.contains("Row 1"));
    assert!(screen.contains("public.orders") && screen.contains("Loading…"));
}

#[test]
fn ctrl_c_cancels_loading_and_counting() {
    let mut app = previewing();
    let (count, _) = request(&press(&mut app, KeyCode::Char('c')));
    let (next, _) = request(&press(&mut app, KeyCode::Char('n')));
    let cancelled = [count, next].map(DbCommand::CancelRequest);
    assert_eq!(ctrl_c(&mut app), cancelled);
    load(&mut app, next, full_page(1, true));
    let screen = screen(&mut app);
    assert!(screen.contains("was cancelled") && screen.contains("idle"));
    assert!(screen.contains("1–200 of ~1.2M"));
    assert_eq!(ctrl_c(&mut app), []);
}

#[test]
fn preview_error_keeps_the_rows() {
    let mut app = previewing();
    let (id, _) = request(&press(&mut app, KeyCode::Char('n')));
    let error = DbError {
        message: "relation \"public.orders\" does not exist".into(),
        sqlstate: Some("42P01".into()),
        ..DbError::default()
    };
    app.update(AppEvent::Db(DbEvent::PageLoaded {
        request: id,
        result: Err(error),
    }));
    insta::assert_snapshot!(screen(&mut app));
}

#[test]
fn empty_table_shows_its_columns() {
    let (mut app, _) = connected();
    let (id, _) = request(&open_table(&mut app, "orders"));
    load(&mut app, id, page(0, Vec::new(), false));
    type_text(&mut app, "jGl");
    let screen = screen(&mut app);
    assert!(screen.contains("id │ name │ note") && screen.contains("0 rows"));
}

#[test]
fn lost_connection_ends_loading_and_blocks_new_requests() {
    let (mut app, attempt) = connected();
    open_table(&mut app, "orders");
    app.update(lost(attempt));
    assert_eq!(press(&mut app, KeyCode::Char('c')), []);
    assert_eq!(press(&mut app, KeyCode::Char('1')), []);
    assert_eq!(press(&mut app, KeyCode::Char('r')), []);
    assert!(!screen(&mut app).contains("Loading…"));
}

/// Types the text in the editor and returns to normal mode.
fn write_sql(app: &mut App, text: &str) {
    type_text(app, "2i");
    for line in text.split_inclusive('\n') {
        type_text(app, line.trim_end_matches('\n'));
        if line.ends_with('\n') {
            press(app, KeyCode::Enter);
        }
    }
    press(app, KeyCode::Esc);
}

/// The request and the statements of the only command.
fn sent_query(commands: &[DbCommand]) -> (RequestId, Vec<String>) {
    match commands {
        [
            DbCommand::RunQuery {
                request,
                statements,
            },
        ] => (*request, statements.clone()),
        other => panic!("expected one RunQuery command, got {other:?}"),
    }
}

fn tell(app: &mut App, request: RequestId, event: QueryEvent) -> Vec<DbCommand> {
    app.update(AppEvent::Db(DbEvent::Query { request, event }))
        .db
}

fn start_result(app: &mut App, request: RequestId, row_count: usize) -> Vec<DbCommand> {
    let column = |name: &str| ResultColumn {
        name: name.into(),
        type_name: Some("text".into()),
    };
    let columns = vec![column("id"), column("note")];
    let rows = (1..=row_count)
        .map(|id| vec![Some(id.to_string()), None])
        .collect();
    let commands = tell(app, request, QueryEvent::ResultStarted(columns));
    tell(app, request, QueryEvent::RowsLoaded(rows));
    commands
}

fn pause(app: &mut App, request: RequestId) -> Vec<DbCommand> {
    let elapsed = Duration::from_millis(12);
    tell(app, request, QueryEvent::Paused { elapsed })
}

fn finish(app: &mut App, request: RequestId, outcome: Outcome, transaction: TransactionStatus) {
    let finished = QueryEvent::Finished {
        outcome,
        elapsed: Duration::from_millis(1234),
        transaction,
    };
    tell(app, request, finished);
}

/// The app with a paused query that loaded its first page.
fn paused() -> (App, RequestId) {
    let (mut app, _) = connected();
    write_sql(&mut app, "select * from big");
    let (request, _) = sent_query(&press(&mut app, KeyCode::Enter));
    start_result(&mut app, request, RESULT_PAGE_SIZE);
    pause(&mut app, request);
    (app, request)
}

fn failed_script() -> App {
    let (mut app, _) = connected();
    write_sql(
        &mut app,
        "begin;\nselect 1;\nselect '日本',\n  nothing from t;\nselect 2",
    );
    let (request, _) = sent_query(&press(&mut app, KeyCode::F(5)));
    start_result(&mut app, request, 1);
    tell(
        &mut app,
        request,
        QueryEvent::ResultEnded(ResultEnd::Complete),
    );
    let transaction = TransactionStatus::Open;
    let index = 2;
    tell(
        &mut app,
        request,
        QueryEvent::StatementStarted { index, transaction },
    );
    let notice = ServerNotice {
        severity: "WARNING".into(),
        message: "something is odd".into(),
    };
    app.update(AppEvent::Db(DbEvent::Notice(notice)));
    let error = DbError {
        message: "column \"nothing\" does not exist".into(),
        detail: Some("There is a column named \"something\".".into()),
        hint: Some("Perhaps you meant \"t.something\".".into()),
        sqlstate: Some("42703".into()),
        position: Some(16),
    };
    finish(
        &mut app,
        request,
        Outcome::Failed(error),
        TransactionStatus::Failed,
    );
    app
}

fn asking_to_quit() -> App {
    let mut app = failed_script();
    press(&mut app, KeyCode::Char('q'));
    app
}

fn editor(app: &App) -> &Editor {
    match &app.screen {
        Screen::Connection(Connection {
            workspace: Some(workspace),
            ..
        }) => &workspace.editor,
        _ => panic!("no workspace"),
    }
}

#[test]
fn app_keys_are_text_while_the_editor_is_not_in_normal_mode() {
    let (mut app, _) = connected();
    write_sql(&mut app, "q123?R");
    assert_eq!(editor(&app).text(), "q123?R");
    type_text(&mut app, "v1q");
    assert_eq!(focus(&app), Panel::Editor);
    assert!(screen(&mut app).contains("VISUAL"));
    press(&mut app, KeyCode::Esc);
    type_text(&mut app, "0f3x");
    assert_eq!(editor(&app).text(), "q12?R", "`f3` moves to the character");
    assert!(!app.should_quit());
    type_text(&mut app, "1");
    assert_eq!(focus(&app), Panel::Tree);
}

#[test]
fn each_run_key_sends_its_statements() {
    let (mut app, _) = connected();
    write_sql(&mut app, "select 1;\nselect 2;\nselect 3");
    type_text(&mut app, "k");
    let (request, statements) = sent_query(&press(&mut app, KeyCode::Enter));
    assert_eq!(statements, ["select 2"]);
    let done = Outcome::Done { affected: None };
    finish(&mut app, request, done.clone(), TransactionStatus::None);

    press_with(&mut app, KeyCode::Char('V'), KeyModifiers::SHIFT);
    type_text(&mut app, "k");
    let (request, statements) = sent_query(&press(&mut app, KeyCode::Enter));
    assert_eq!(statements.len(), 2);
    finish(&mut app, request, done, TransactionStatus::None);

    type_text(&mut app, "i");
    let (_, statements) = sent_query(&press(&mut app, KeyCode::F(5)));
    assert_eq!(statements, ["select 1", "select 2", "select 3"]);
    assert_eq!(editor(&app).text(), "select 1;\nselect 2;\nselect 3");
}

#[test]
fn text_without_statements_sends_nothing() {
    let (mut app, _) = connected();
    for text in ["", "-- only a comment; really"] {
        write_sql(&mut app, text);
        assert_eq!(press(&mut app, KeyCode::Enter), []);
        assert_eq!(press(&mut app, KeyCode::F(5)), []);
        assert!(screen(&mut app).contains("There is no SQL to run."));
    }
    press(&mut app, KeyCode::Char('j'));
    assert!(!screen(&mut app).contains("There is no SQL to run."));
}

#[test]
fn only_one_query_runs_and_ctrl_c_cancels_it_first() {
    let (mut app, _) = connected();
    write_sql(&mut app, "select 1");
    let (request, _) = sent_query(&press(&mut app, KeyCode::Enter));
    assert!(app.is_animating());
    app.update(AppEvent::Tick);
    assert!(screen(&mut app).contains("running, 100 ms"));
    assert_eq!(press(&mut app, KeyCode::Enter), []);
    assert!(screen(&mut app).contains("A query is already running."));

    let (preview, _) = self::request(&open_table(&mut app, "orders"));
    type_text(&mut app, "2");
    press(&mut app, KeyCode::Enter);
    assert_eq!(ctrl_c(&mut app), [DbCommand::CancelRequest(request)]);
    assert!(!screen(&mut app).contains("A query is already running."));
    finish(
        &mut app,
        request,
        Outcome::Cancelled,
        TransactionStatus::None,
    );
    assert!(screen(&mut app).contains("cancelled, 1.2 s"));
    assert_eq!(ctrl_c(&mut app), [DbCommand::CancelRequest(preview)]);
}

#[test]
fn paused_result_loads_more_near_the_end() {
    let (mut app, request) = paused();
    insta::assert_snapshot!(screen(&mut app));
    type_text(&mut app, "3");
    assert_eq!(press(&mut app, KeyCode::Char('j')), []);
    let commands = press(&mut app, KeyCode::Char('G'));
    assert_eq!(commands, [DbCommand::LoadMoreRows(request)]);
    assert_eq!(press(&mut app, KeyCode::Char('k')), [], "one at a time");

    tell(
        &mut app,
        request,
        QueryEvent::RowsLoaded(vec![vec![Some("last".into()), None]]),
    );
    tell(
        &mut app,
        request,
        QueryEvent::ResultEnded(ResultEnd::Complete),
    );
    let done = Outcome::Done { affected: None };
    finish(&mut app, request, done, TransactionStatus::None);
    assert!(screen(&mut app).contains("done, 501 rows loaded, 1.2 s"));
    assert_eq!(press(&mut app, KeyCode::Char('G')), []);
}

#[test]
fn closed_result_keeps_its_rows_and_says_so() {
    let notice = "The query is closed. Run it again";
    let (mut app, old) = paused();
    assert_eq!(ctrl_c(&mut app), [DbCommand::CloseQuery(old)]);
    let done = Outcome::Done { affected: None };
    finish(&mut app, old, done, TransactionStatus::None);
    let shown = screen(&mut app);
    assert!(shown.contains("500 rows loaded") && shown.contains(notice));

    let (mut app, old) = paused();
    let (new, _) = sent_query(&press(&mut app, KeyCode::Enter));
    assert_ne!(old, new);
    let late = vec![vec![Some("late row".into()), None]];
    tell(&mut app, old, QueryEvent::RowsLoaded(late));
    let shown = screen(&mut app);
    assert!(shown.contains("500 rows loaded") && shown.contains(notice));

    let (mut app, _) = paused();
    app.update(lost(AttemptId::default().next()));
    assert!(screen(&mut app).contains(notice));
}

#[test]
fn preview_and_result_replace_each_other() {
    let (mut app, old) = paused();
    let commands = open_table(&mut app, "orders");
    assert_eq!(commands[0], DbCommand::CloseQuery(old));

    let (mut app, _) = connected();
    write_sql(&mut app, "select 1");
    let (query, _) = sent_query(&press(&mut app, KeyCode::Enter));
    let (preview, _) = request(&open_table(&mut app, "orders"));
    let commands = start_result(&mut app, query, 3);
    assert_eq!(commands, [DbCommand::CancelRequest(preview)]);
    load(&mut app, preview, full_page(0, true));
    assert!(screen(&mut app).contains("Result"));

    open_table(&mut app, "orders");
    let commands = pause(&mut app, query);
    assert_eq!(commands, [DbCommand::CloseQuery(query)], "nobody sees it");
}

#[test]
fn error_shows_every_field_and_moves_the_cursor() {
    let mut app = failed_script();
    insta::assert_snapshot!(screen(&mut app));
    let cursor = editor(&app).state.cursor;
    assert_eq!((cursor.row, cursor.col), (3, 2));
}

#[test]
fn cursor_stays_when_the_text_changed_since_the_run() {
    let (mut app, _) = connected();
    write_sql(&mut app, "select nothing");
    let (request, _) = sent_query(&press(&mut app, KeyCode::Enter));
    type_text(&mut app, "A, more");
    let before = editor(&app).state.cursor;
    let error = DbError {
        position: Some(8),
        ..DbError::new("no")
    };
    finish(
        &mut app,
        request,
        Outcome::Failed(error),
        TransactionStatus::None,
    );
    assert_eq!(editor(&app).state.cursor, before);
}

#[test]
fn quitting_with_an_open_transaction_asks_first() {
    insta::assert_snapshot!(screen(&mut asking_to_quit()));
    for refusal in [KeyCode::Enter, KeyCode::Esc, KeyCode::Char('n')] {
        let mut app = asking_to_quit();
        press(&mut app, KeyCode::Char('x'));
        assert!(app.question.is_some(), "other keys do nothing");
        press(&mut app, refusal);
        assert!(app.question.is_none() && !app.should_quit());
    }
    let mut app = asking_to_quit();
    press(&mut app, KeyCode::Char('y'));
    assert!(app.should_quit());
}

#[test]
fn reconnecting_after_a_lost_transaction_asks_first_and_keeps_the_text() {
    let mut app = failed_script();
    let text = editor(&app).text();
    app.update(lost(AttemptId::default().next()));
    assert_eq!(press(&mut app, KeyCode::Char('R')), []);
    assert_eq!(press(&mut app, KeyCode::Enter), []);
    assert_eq!(press(&mut app, KeyCode::Char('R')), []);
    let attempt = attempt(&press(&mut app, KeyCode::Char('y')));
    connect(&mut app, attempt);
    assert!(!screen(&mut app).contains("TRANSACTION"));
    assert_eq!(editor(&app).text(), text);
}

#[test]
fn lost_connection_ends_the_running_query() {
    let (mut app, attempt) = connected();
    write_sql(&mut app, "select 1");
    press(&mut app, KeyCode::Enter);
    app.update(lost(attempt));
    assert!(!app.is_animating());
}

#[test]
fn only_the_newest_server_messages_are_shown() {
    let (mut app, _) = connected();
    for number in 1..=5 {
        let notice = ServerNotice {
            severity: "NOTICE".into(),
            message: format!("message {number}"),
        };
        app.update(AppEvent::Db(DbEvent::Notice(notice)));
    }
    let shown = screen(&mut app);
    assert!(shown.contains("2 earlier messages") && shown.contains("NOTICE: message 5"));
    assert!(!shown.contains("message 2"));
}

#[test]
fn pasted_text_goes_where_the_user_types() {
    let paste = |app: &mut App| app.update(AppEvent::Terminal(Event::Paste("q1\r".into())));
    let (mut app, _) = connected();
    paste(&mut app);
    assert!(!app.should_quit() && focus(&app) == Panel::Tree);
    type_text(&mut app, "/");
    paste(&mut app);
    assert!(screen(&mut app).contains("/q1"));

    let (mut app, attempt) = opened_from_url();
    app.update(AppEvent::Db(DbEvent::PasswordRequired { attempt }));
    paste(&mut app);
    let commands = press(&mut app, KeyCode::Enter);
    assert_eq!(typed_password(&commands), Some(Password::new("q1")));
}

/// A connection that is read-only.
fn connected_read_only() -> App {
    let mut app = picker();
    press(&mut app, KeyCode::Char('j'));
    let attempt = attempt(&press(&mut app, KeyCode::Enter));
    connect(&mut app, attempt);
    app
}

/// The app after `F5`, which must not have sent anything.
fn asking_to_run(script: &str) -> App {
    let (mut app, _) = connected();
    write_sql(&mut app, script);
    assert_eq!(press(&mut app, KeyCode::F(5)), []);
    assert!(app.question.is_some());
    app
}

#[test]
fn read_only_mode_is_always_visible() {
    let mut app = connected_read_only();
    assert!(screen(&mut app).contains(" READ-ONLY   ● prod   app"));
    app.update(lost(AttemptId::default().next()));
    assert!(screen(&mut app).contains(" READ-ONLY   ○ prod   app"));
    press(&mut app, KeyCode::Char('R'));
    assert!(screen(&mut app).contains(" READ-ONLY   ○ prod   app"));

    let (mut app, _) = connected();
    assert!(!screen(&mut app).contains("READ-ONLY"));
}

#[test]
fn read_only_mode_runs_none_of_a_script_with_a_write() {
    let mut app = connected_read_only();
    write_sql(&mut app, "select 1;\ninsert into t\nvalues (1);\nselect 2");
    assert_eq!(press(&mut app, KeyCode::F(5)), []);
    assert!(app.question.is_none());
    insta::assert_snapshot!(screen(&mut app));
}

#[test]
fn read_only_mode_shows_the_error_of_the_parser() {
    let mut app = connected_read_only();
    write_sql(&mut app, "selec 1");
    assert_eq!(press(&mut app, KeyCode::Enter), []);
    let shown = screen(&mut app);
    assert!(shown.contains("nothing ran: selec 1"));
    assert!(shown.contains("cannot parse this SQL: syntax error at or near"));
}

#[test]
fn a_blocked_statement_hides_the_error_of_the_previous_run() {
    let mut app = connected_read_only();
    write_sql(&mut app, "select 1; drop table t");
    type_text(&mut app, "0");
    let (request, _) = sent_query(&press(&mut app, KeyCode::Enter));
    let error = Outcome::Failed(DbError::new("old error"));
    finish(&mut app, request, error, TransactionStatus::None);
    press(&mut app, KeyCode::F(5));
    let shown = screen(&mut app);
    assert!(shown.contains("nothing ran: drop table t") && !shown.contains("old error"));
    press(&mut app, KeyCode::Char('j'));
    assert!(screen(&mut app).contains("old error"));
}

#[test]
fn read_only_mode_runs_reads() {
    let mut app = connected_read_only();
    write_sql(&mut app, "select 1; show all");
    let (_, statements) = sent_query(&press(&mut app, KeyCode::F(5)));
    assert_eq!(statements, ["select 1", "show all"]);
}

#[test]
fn a_script_asks_once_and_lists_every_dangerous_statement() {
    let script = "select 1;\ndelete from a\nwhere b = 1;\ninsert into c values (1);\ndrop table d";
    insta::assert_snapshot!(screen(&mut asking_to_run(script)));
    let refusals = [
        (KeyCode::Enter, KeyModifiers::NONE),
        (KeyCode::Esc, KeyModifiers::NONE),
        (KeyCode::Char('n'), KeyModifiers::NONE),
        (KeyCode::Char('c'), KeyModifiers::CONTROL),
    ];
    for (code, modifiers) in refusals {
        let mut app = asking_to_run(script);
        assert_eq!(press(&mut app, KeyCode::Char('x')), []);
        assert!(app.question.is_some(), "other keys do nothing");
        assert_eq!(press_with(&mut app, code, modifiers), []);
        assert!(app.question.is_none() && !app.is_animating());
        assert_eq!(press(&mut app, KeyCode::Char('y')), []);
    }
    let mut app = asking_to_run(script);
    let (_, statements) = sent_query(&press(&mut app, KeyCode::Char('y')));
    assert_eq!(statements.len(), 4);
    assert!(app.question.is_none());
}

#[test]
fn unparsable_sql_asks_with_the_error_of_the_parser() {
    let shown = screen(&mut asking_to_run("selec 1"));
    assert!(shown.contains("cannot parse this SQL: syntax error at or near \"selec\""));
}

#[test]
fn a_long_prompt_scrolls_and_keeps_the_answers_visible() {
    let mut app = asking_to_run(&"delete from t; ".repeat(30));
    assert!(screen(&mut app).contains("Run 30 dangerous statements?"));
    let first = screen(&mut app);
    for _ in 0..500 {
        press(&mut app, KeyCode::Char('j'));
    }
    let last = screen(&mut app);
    assert_ne!(first, last);
    press(&mut app, KeyCode::Char('k'));
    assert_ne!(screen(&mut app), last, "scrolling stops at the end");
    for shown in [first, last] {
        assert!(shown.contains("y yes   n no (default)   j/k scroll"));
    }
}

#[test]
fn a_lost_connection_ends_the_prompt() {
    let mut app = asking_to_run("drop table a");
    app.update(lost(AttemptId::default().next()));
    assert!(app.question.is_none());
}

const VIEWED_JSON: &str = r#"{"b": 12345678901234567890.10, "a": [true, null], "a": "日本 {x}"}"#;

fn typing_filter(text: &str) -> App {
    let mut app = previewing();
    type_text(&mut app, "f");
    type_text(&mut app, text);
    app
}

fn searching(text: &str) -> App {
    let mut app = previewing();
    type_text(&mut app, "/");
    type_text(&mut app, text);
    press(&mut app, KeyCode::Enter);
    app
}

fn showing_structure() -> App {
    let mut app = previewing();
    let (id, query) = request(&press(&mut app, KeyCode::Char('t')));
    let table = TableRef::new("public", "orders");
    assert_eq!(query, BrowseQuery::LoadStructure(table));
    load_structure(&mut app, id);
    app
}

fn load_structure(app: &mut App, request: RequestId) {
    let listing = |header: &str, count: usize| Listing {
        columns: vec!["name".into(), header.into()],
        rows: (1..=count)
            .map(|n| vec![Some(format!("{header} {n}")), Some("x".into())])
            .collect(),
    };
    let result = Ok(TableStructure {
        columns: listing("type", 30),
        constraints: listing("kind", 2),
        foreign_keys: listing("target", 1),
        indexes: listing("unique", 0),
    });
    app.update(AppEvent::Db(DbEvent::StructureLoaded { request, result }));
}

/// The viewer on a `jsonb` cell of a query result.
fn viewing(value: &str) -> App {
    viewing_type("jsonb", Some(value))
}

fn searching_viewer(text: &str) -> App {
    let mut app = viewing(VIEWED_JSON);
    screen(&mut app);
    type_text(&mut app, "/");
    type_text(&mut app, text);
    press(&mut app, KeyCode::Enter);
    app
}

fn viewing_type(type_name: &str, value: Option<&str>) -> App {
    let (mut app, _) = connected();
    write_sql(&mut app, "select 1");
    let (request, _) = sent_query(&press(&mut app, KeyCode::Enter));
    let column = ResultColumn {
        name: "body".into(),
        type_name: Some(type_name.into()),
    };
    tell(&mut app, request, QueryEvent::ResultStarted(vec![column]));
    let rows = vec![vec![value.map(str::to_owned)]];
    tell(&mut app, request, QueryEvent::RowsLoaded(rows));
    type_text(&mut app, "3");
    assert_eq!(press(&mut app, KeyCode::Enter), []);
    app
}

fn loaded_options(commands: &[DbCommand]) -> (RequestId, PreviewOptions) {
    match request(commands) {
        (
            id,
            BrowseQuery::LoadPage {
                options, page: 0, ..
            },
        ) => (id, options),
        other => panic!("expected the first page, got {other:?}"),
    }
}

fn fail_page(app: &mut App, request: RequestId, message: &str) {
    let result = Err(DbError::new(message));
    app.update(AppEvent::Db(DbEvent::PageLoaded { request, result }));
}

fn filter(text: &str) -> Option<Filter> {
    Filter::parse(text).unwrap()
}

/// As the database answers with a filter.
fn filtered_page(row_count: u64) -> PreviewPage {
    let rows = (1..=row_count)
        .map(|id| vec![Some(id.to_string()), Some("paid".into()), None])
        .collect();
    PreviewPage {
        estimated_total: None,
        ..page(0, rows, false)
    }
}

#[test]
fn s_sorts_up_then_down_then_not_at_all() {
    let mut app = previewing();
    let (id, _) = request(&press(&mut app, KeyCode::Char('n')));
    load(&mut app, id, full_page(1, true));
    type_text(&mut app, "lj");
    let sorted = |direction| {
        Some(Sort {
            column: "name".into(),
            direction,
        })
    };
    let steps = [
        (sorted(SortDirection::Ascending), "│ ▲ name"),
        (sorted(SortDirection::Descending), "│ ▼ name"),
        (None, "│ name"),
    ];
    for (sort, header) in steps {
        let (id, options) = loaded_options(&press(&mut app, KeyCode::Char('s')));
        assert_eq!(options, PreviewOptions { filter: None, sort });
        load(&mut app, id, full_page(0, true));
        let shown = screen(&mut app);
        assert!(
            shown.contains(header) && shown.contains("1–200 of ~1.2M"),
            "{shown}"
        );
    }
}

#[test]
fn sorting_twice_quickly_abandons_the_first_order() {
    let mut app = previewing();
    let (first, _) = loaded_options(&press(&mut app, KeyCode::Char('s')));
    let commands = press(&mut app, KeyCode::Char('s'));
    assert_eq!(commands[0], DbCommand::CancelRequest(first));
    let (_, options) = loaded_options(&commands);
    assert_eq!(options.sort.unwrap().direction, SortDirection::Descending);
}

#[test]
fn a_failed_sort_keeps_the_rows_and_their_order() {
    let mut app = previewing();
    let (id, _) = loaded_options(&press(&mut app, KeyCode::Char('s')));
    fail_page(&mut app, id, "could not identify an ordering operator");
    let shown = screen(&mut app);
    assert!(shown.contains("ordering operator") && shown.contains("Row 1"));
    assert!(!shown.contains('▲'));
}

#[test]
fn filtered_and_sorted_rows_show_how() {
    let mut app = typing_filter("note = 'q1n'");
    let (id, options) = loaded_options(&press(&mut app, KeyCode::Enter));
    assert_eq!(options.filter, filter("note = 'q1n'"));
    load(&mut app, id, filtered_page(3));
    let shown = screen(&mut app);
    assert!(shown.contains("1–3 of ?"), "not the estimate of the table");

    let (id, options) = loaded_options(&press(&mut app, KeyCode::Char('s')));
    assert_eq!(options.filter, filter("note = 'q1n'"));
    load(&mut app, id, filtered_page(3));
    let (id, query) = request(&press(&mut app, KeyCode::Char('c')));
    let table = TableRef::new("public", "orders");
    let expected = BrowseQuery::CountRows {
        table,
        filter: filter("note = 'q1n'"),
    };
    assert_eq!(query, expected);
    let result = Ok(3);
    app.update(AppEvent::Db(DbEvent::RowsCounted {
        request: id,
        result,
    }));
    insta::assert_snapshot!(screen(&mut app));

    type_text(&mut app, "f");
    press_with(&mut app, KeyCode::Char('u'), KeyModifiers::CONTROL);
    let (id, options) = loaded_options(&press(&mut app, KeyCode::Enter));
    assert_eq!(options.filter, None);
    assert!(options.sort.is_some(), "the order stays");
    load(&mut app, id, full_page(0, true));
    let shown = screen(&mut app);
    assert!(!shown.contains("Filter") && shown.contains("1–200 of ~1.2M"));
}

#[test]
fn a_new_filter_abandons_the_old_count() {
    let mut app = previewing();
    let (count, _) = request(&press(&mut app, KeyCode::Char('c')));
    let commands = press(&mut app, KeyCode::Char('s'));
    assert_eq!(commands.len(), 1, "the order does not change the count");
    type_text(&mut app, "ftrue");
    let commands = press(&mut app, KeyCode::Enter);
    assert_eq!(commands[0], DbCommand::CancelRequest(count));
}

#[test]
fn a_rejected_filter_sends_nothing_and_can_be_corrected() {
    let mut app = typing_filter("true; DROP TABLE x");
    assert_eq!(press(&mut app, KeyCode::Enter), []);
    insta::assert_snapshot!(screen(&mut app));
    for _ in 0.."; DROP TABLE x".len() {
        press(&mut app, KeyCode::Backspace);
    }
    let (_, options) = loaded_options(&press(&mut app, KeyCode::Enter));
    assert_eq!(options.filter, filter("true"));
}

#[test]
fn a_filter_error_of_the_server_keeps_the_text_and_the_rows() {
    let mut app = typing_filter("nme = 'x'");
    let (id, _) = loaded_options(&press(&mut app, KeyCode::Enter));
    fail_page(&mut app, id, "column \"nme\" does not exist");
    let shown = screen(&mut app);
    for text in ["Filter: nme = 'x'", "column \"nme\"", "Row 1", "of ~1.2M"] {
        assert!(shown.contains(text), "{text}");
    }
    press(&mut app, KeyCode::Home);
    type_text(&mut app, "na");
    press(&mut app, KeyCode::Delete);
    let (_, options) = loaded_options(&press(&mut app, KeyCode::Enter));
    assert_eq!(options.filter, filter("name = 'x'"));
}

#[test]
fn a_cancelled_filter_changes_nothing() {
    let mut app = typing_filter("q1");
    assert!(!app.should_quit());
    assert_eq!(press(&mut app, KeyCode::Esc), []);
    assert!(!screen(&mut app).contains("Filter"));
    type_text(&mut app, "f");
    assert_eq!(
        press(&mut app, KeyCode::Enter),
        [],
        "it was and stays empty"
    );
    assert!(app.key_context().is_panel());
}

#[test]
fn a_lost_connection_frees_the_keys_and_keeps_the_filter_text() {
    let mut app = typing_filter("true");
    press(&mut app, KeyCode::Enter);
    app.update(lost(AttemptId::default().next()));
    assert!(screen(&mut app).contains("Filter: true"));
    let attempt = attempt(&press(&mut app, KeyCode::Char('R')));
    connect(&mut app, attempt);
    type_text(&mut app, "f");
    let (_, options) = loaded_options(&press(&mut app, KeyCode::Enter));
    assert_eq!(options.filter, filter("true"));
}

#[test]
fn search_moves_between_matches_until_escape() {
    let mut app = searching("ROW 2");
    let selected = |app: &mut App| match &app.screen {
        Screen::Connection(Connection {
            workspace: Some(workspace),
            ..
        }) => match &workspace.grid {
            GridContent::Preview(preview) => preview
                .page
                .as_ref()
                .map(|page| page.grid.selected_row() + 1),
            _ => None,
        },
        _ => None,
    };
    assert_eq!(selected(&mut app), Some(2));
    insta::assert_snapshot!(screen(&mut app));
    assert_eq!(press(&mut app, KeyCode::Char('n')), []);
    assert_eq!(selected(&mut app), Some(20));
    for expected in [2, 200] {
        let shift = KeyModifiers::SHIFT;
        press_with(&mut app, KeyCode::Char('N'), shift);
        assert_eq!(selected(&mut app), Some(expected));
    }
    assert_eq!(press(&mut app, KeyCode::Char('p')), []);
    press(&mut app, KeyCode::Esc);
    let (_, query) = request(&press(&mut app, KeyCode::Char('n')));
    assert!(matches!(query, BrowseQuery::LoadPage { page: 1, .. }));
}

#[test]
fn search_without_a_match_says_so() {
    let mut app = searching("nowhere");
    let notice = "No loaded row contains \"nowhere\".";
    assert!(screen(&mut app).contains(notice));
    type_text(&mut app, "j");
    assert!(!screen(&mut app).contains(notice));
    type_text(&mut app, "n");
    assert!(screen(&mut app).contains(notice));
}

#[test]
fn search_in_a_paused_result_loads_more_near_the_end() {
    let (mut app, request) = paused();
    type_text(&mut app, "3/450");
    let commands = press(&mut app, KeyCode::Enter);
    assert_eq!(commands, [DbCommand::LoadMoreRows(request)]);
}

#[test]
fn t_shows_each_part_of_the_structure_and_returns_to_the_same_row() {
    let mut app = previewing();
    type_text(&mut app, "ljjjjjjjjjjjj");
    let rows = screen(&mut app);
    let (id, _) = request(&press(&mut app, KeyCode::Char('t')));
    assert!(screen(&mut app).contains("Loading…"));
    load_structure(&mut app, id);
    insta::assert_snapshot!(screen(&mut app));
    type_text(&mut app, "G");
    assert!(screen(&mut app).contains("type 30"), "it scrolls");
    for (title, content) in [
        ("orders: constraints", "kind 2"),
        ("orders: foreign keys", "target 1"),
        ("orders: indexes", "name │ unique"),
    ] {
        assert_eq!(press(&mut app, KeyCode::Char('t')), []);
        let shown = screen(&mut app);
        assert!(shown.contains(title) && shown.contains(content), "{shown}");
    }
    press(&mut app, KeyCode::Char('t'));
    assert_eq!(screen(&mut app), rows);
}

#[test]
fn enter_shows_formatted_json_until_escape() {
    let mut app = viewing(VIEWED_JSON);
    insta::assert_snapshot!(screen(&mut app));
    let buffer = draw(&mut app, 100, 20).backend().buffer().clone();
    let color_of = |symbol: &str| {
        let cell = buffer.content.iter().find(|cell| cell.symbol() == symbol);
        cell.unwrap().fg
    };
    use ratatui::style::Color;
    assert_eq!(color_of("b"), Color::Cyan);
    assert_eq!(color_of("9"), Color::Yellow);
    assert_eq!(color_of("日"), Color::Green);
    type_text(&mut app, "1");
    assert_eq!(focus(&app), Panel::Grid);
    press(&mut app, KeyCode::Esc);
    assert!(screen(&mut app).contains("1 Tree"));
}

#[test]
fn ctrl_d_and_ctrl_u_scroll_the_json() {
    let mut app = viewing(&format!("[{}]", vec!["1"; 100].join(",")));
    let first = screen(&mut app);
    ctrl(&mut app, 'd');
    assert_ne!(screen(&mut app), first);
    ctrl(&mut app, 'u');
    assert_eq!(screen(&mut app), first);
}

#[test]
fn slash_searches_the_viewer_until_escape() {
    use ratatui::style::Color;

    let mut app = searching_viewer("A");
    insta::assert_snapshot!(screen(&mut app));
    let backgrounds = |app: &mut App| -> Vec<Color> {
        let buffer = draw(app, 100, 20).backend().buffer().clone();
        let keys = buffer.content.iter().filter(|cell| cell.symbol() == "a");
        keys.map(|cell| cell.bg)
            .filter(|color| *color != Color::Reset)
            .collect()
    };
    assert_eq!(backgrounds(&mut app), [Color::Cyan, Color::Yellow]);
    type_text(&mut app, "n");
    assert_eq!(backgrounds(&mut app), [Color::Yellow, Color::Cyan]);
    press_with(&mut app, KeyCode::Char('N'), KeyModifiers::SHIFT);
    assert_eq!(backgrounds(&mut app), [Color::Cyan, Color::Yellow]);
    press(&mut app, KeyCode::Esc);
    assert_eq!(backgrounds(&mut app), []);
    assert_eq!(screen(&mut app), screen(&mut viewing(VIEWED_JSON)));
    press(&mut app, KeyCode::Esc);
    assert!(screen(&mut app).contains("1 Tree"));
}

#[test]
fn viewer_search_takes_app_keys_as_text_and_says_when_nothing_matches() {
    let mut app = searching_viewer("q?e");
    assert!(!app.should_quit() && app.help.is_none());
    let notice = "The value does not contain \"q?e\".";
    assert!(screen(&mut app).contains(notice));
    type_text(&mut app, "j");
    assert!(!screen(&mut app).contains(notice));
    type_text(&mut app, "n");
    assert!(screen(&mut app).contains(notice));

    let mut empty = searching_viewer("");
    assert_eq!(screen(&mut empty), screen(&mut viewing(VIEWED_JSON)));
}

#[test]
fn other_values_show_as_plain_text() {
    let shown = screen(&mut viewing_type("text", Some(r#"{"a": 1}"#)));
    assert!(shown.contains(r#"{"a": 1}"#));
    for type_name in ["text", "json"] {
        let mut app = viewing_type(type_name, None);
        assert!(screen(&mut app).contains("│NULL "));
    }
    let long = "word ".repeat(1000);
    let mut app = viewing_type("text", Some(&long));
    let first = screen(&mut app);
    press(&mut app, KeyCode::PageDown);
    assert_ne!(screen(&mut app), first);
    type_text(&mut app, "g");
    assert_eq!(screen(&mut app), first);
}

#[test]
fn preview_cells_know_their_type() {
    let (mut app, _) = connected();
    let (id, _) = request(&open_table(&mut app, "orders"));
    let mut json = page(0, vec![vec![Some("[1]".into()), None, None]], false);
    json.columns[0].type_name = "json".into();
    load(&mut app, id, json);
    press(&mut app, KeyCode::Enter);
    let shown = screen(&mut app);
    assert!(shown.contains("public.orders.id (json)") && shown.contains("│  1 "));
}

/// Generous, because this also runs in debug builds on busy machines.
#[test]
fn five_megabytes_of_json_open_and_scroll_quickly() {
    use std::time::Instant;

    let many_values = format!(
        "[{}]",
        vec![r#"{"id":1,"name":"日本 x"}"#; 180_000].join(",")
    );
    let one_string = format!("[\"{}\"]", "word ".repeat(1_000_000));
    for value in [many_values, one_string] {
        let start = Instant::now();
        let mut app = viewing(&value);
        screen(&mut app);
        let opened = start.elapsed();
        let start = Instant::now();
        for code in ["G", "k", "g", "j"] {
            type_text(&mut app, code);
            screen(&mut app);
        }
        let scrolled = start.elapsed() / 4;
        println!(
            "{} bytes: opened in {opened:?}, scrolled in {scrolled:?}",
            value.len()
        );
        assert!(opened < Duration::from_secs(10), "{opened:?}");
        assert!(scrolled < Duration::from_secs(1), "{scrolled:?}");
        let start = Instant::now();
        type_text(&mut app, "/nowhere");
        press(&mut app, KeyCode::Enter);
        assert!(screen(&mut app).contains("does not contain"));
        let searched = start.elapsed();
        println!("searched in {searched:?}");
        assert!(searched < Duration::from_secs(5), "{searched:?}");
    }
}

fn ctrl(app: &mut App, character: char) -> Vec<DbCommand> {
    press_with(app, KeyCode::Char(character), KeyModifiers::CONTROL)
}

/// Types the text in insert mode and asks for suggestions.
fn completing(text: &str) -> App {
    let (mut app, _) = connected();
    type_text(&mut app, "2i");
    type_text(&mut app, text);
    ctrl(&mut app, ' ');
    app
}

fn workspace(app: &App) -> &Workspace {
    match &app.screen {
        Screen::Connection(Connection {
            workspace: Some(workspace),
            ..
        }) => workspace,
        _ => panic!("no workspace"),
    }
}

/// Empty if the popup is closed.
fn suggested(app: &App) -> Vec<&str> {
    let popup = workspace(app).completion.iter();
    popup
        .flat_map(|popup| &popup.suggestions)
        .map(|suggestion| suggestion.text.as_str())
        .collect()
}

#[test]
fn ctrl_space_opens_suggestions_at_the_cursor() {
    let mut app = completing("select * from ");
    insta::assert_snapshot!(screen(&mut app));

    let mut app = completing(&format!("select {}, i", "x".repeat(50)));
    let screen = screen(&mut app);
    assert!(screen.contains("identity"), "{screen}");
}

#[test]
fn suggestions_open_only_on_request_in_insert_mode() {
    let (mut app, _) = connected();
    type_text(&mut app, "2iselect * from o");
    assert_eq!(suggested(&app), [""; 0]);
    press(&mut app, KeyCode::Esc);
    ctrl(&mut app, ' ');
    assert_eq!(suggested(&app), [""; 0]);
    assert_eq!(suggested(&completing("select 'fro")), [""; 0]);
    assert_eq!(suggested(&completing("select zzz")), [""; 0]);
}

#[test]
fn typing_narrows_the_suggestions_and_accepting_writes_one() {
    for accept in [KeyCode::Tab, KeyCode::Enter] {
        let mut app = completing("select * from ");
        type_text(&mut app, "OR");
        assert_eq!(suggested(&app), ["orders", "OR", "ORDER", "ORDINALITY"]);
        press(&mut app, accept);
        assert_eq!(suggested(&app), [""; 0]);
        type_text(&mut app, " o where o.");
        ctrl(&mut app, ' ');
        assert_eq!(suggested(&app), ["id", "customer_id", "status"]);
        press(&mut app, KeyCode::Down);
        ctrl(&mut app, 'n');
        ctrl(&mut app, 'n');
        press(&mut app, KeyCode::Up);
        ctrl(&mut app, 'p');
        ctrl(&mut app, 'n');
        press(&mut app, accept);
        type_text(&mut app, "!");
        assert_eq!(
            editor(&app).text(),
            "select * from orders o where o.customer_id!"
        );
        assert_eq!(editor(&app).mode(), edtui::EditorMode::Insert);
    }
}

#[test]
fn accepting_adds_the_quotes_that_a_name_needs() {
    for typed in ["odd", "\"Odd N"] {
        let mut app = completing(&format!("select * from {typed}"));
        press(&mut app, KeyCode::Tab);
        assert_eq!(editor(&app).text(), "select * from \"Odd Name\"");
    }
}

#[test]
fn escape_closes_the_suggestions_and_stays_in_insert_mode() {
    let mut app = completing("select * from cus");
    press(&mut app, KeyCode::Esc);
    assert_eq!(suggested(&app), [""; 0]);
    type_text(&mut app, "q1");
    assert_eq!(editor(&app).text(), "select * from cusq1");
    press(&mut app, KeyCode::Esc);
    assert_eq!(editor(&app).mode(), edtui::EditorMode::Normal);
}

#[test]
fn suggestions_follow_the_word_and_close_after_it() {
    let mut app = completing("select * from arch");
    type_text(&mut app, "ive.");
    assert_eq!(suggested(&app), ["old_invoices"]);
    type_text(&mut app, "x");
    assert_eq!(suggested(&app), [""; 0], "nothing matches");

    let mut app = completing("select * from cus");
    press(&mut app, KeyCode::Backspace);
    assert_eq!(suggested(&app)[..1], ["customers"]);
    type_text(&mut app, " ");
    assert_eq!(suggested(&app), [""; 0]);

    let mut app = completing("select * from cus");
    app.update(AppEvent::Terminal(Event::Paste("tomers".into())));
    assert_eq!(suggested(&app), [""; 0]);

    let mut app = completing("select * from cus");
    sent_query(&press(&mut app, KeyCode::F(5)));
    assert_eq!(suggested(&app), [""; 0]);
}

#[test]
fn keywords_work_while_names_load_and_when_loading_fails() {
    let (mut app, attempt) = opened_from_url();
    let database = "app".into();
    let commands = app.update(AppEvent::Db(DbEvent::Connected { attempt, database }));
    let (tables, names) = tree_requests(&commands.db);
    list_tables(&mut app, tables, sample_schemas());
    type_text(&mut app, "2isel");
    ctrl(&mut app, ' ');
    assert_eq!(suggested(&app), ["select"]);
    assert!(screen(&mut app).contains("are still loading"));

    load_names(&mut app, names, Err(DbError::new("out of memory")));
    ctrl(&mut app, ' ');
    assert_eq!(suggested(&app), ["select"]);
    assert!(screen(&mut app).contains("did not load: out of memory"));
}

#[test]
fn a_refresh_replaces_the_names_and_a_failed_one_keeps_them() {
    let (mut app, _) = connected();
    let (tables, names) = tree_requests(&press(&mut app, KeyCode::Char('r')));
    list_tables(&mut app, tables, sample_schemas());
    load_names(&mut app, names, Err(DbError::new("timeout")));
    type_text(&mut app, "2iselect * from ord");
    ctrl(&mut app, ' ');
    assert_eq!(suggested(&app)[0], "orders");
    press(&mut app, KeyCode::Esc);
    press(&mut app, KeyCode::Esc);

    type_text(&mut app, "1");
    let (tables, old) = tree_requests(&press(&mut app, KeyCode::Char('r')));
    list_tables(&mut app, tables, sample_schemas());
    let commands = press(&mut app, KeyCode::Char('r'));
    assert_eq!(commands[0], DbCommand::CancelRequest(old));
    let (_, new) = tree_requests(&commands[1..]);
    let mut added = sample_names();
    added.tables[0].table = TableRef::new("public", "ordinary");
    added.tables[0].is_in_search_path = true;
    load_names(&mut app, new, Ok(added));
    load_names(&mut app, old, Ok(sample_names()));
    type_text(&mut app, "2a");
    ctrl(&mut app, ' ');
    assert_eq!(suggested(&app)[..2], ["ordinary", "orders"]);
}

/// Typing with an open popup does the most work. `cargo test --release --lib thousand_lines --
/// --nocapture` shows the real times.
#[test]
fn typing_in_five_thousand_lines_is_quick() {
    use std::time::Instant;

    let line = "select o.id, 'text 日本' as label from orders o where o.total >= 10.5; -- note\n";
    let one_long_line = line.trim_end().replace("-- note", "").repeat(1500);
    for text in [line.repeat(5000), one_long_line] {
        let (mut app, _) = connected();
        type_text(&mut app, "2");
        app.update(AppEvent::Terminal(Event::Paste(text)));
        type_text(&mut app, "Go");
        type_text(&mut app, "select o.");
        ctrl(&mut app, ' ');
        let start = Instant::now();
        let typed = "stat";
        for character in typed.chars() {
            type_text(&mut app, &character.to_string());
            draw(&mut app, 200, 60);
        }
        let elapsed = start.elapsed() / typed.len() as u32;
        println!("one key and one frame: {elapsed:?}");
        assert!(elapsed < Duration::from_secs(1), "{elapsed:?}");
    }
}

#[test]
fn only_the_whole_border_of_the_focused_panel_has_its_color() {
    use ratatui::style::Color;
    let (mut app, _) = connected();
    // The corners of the panels: tree, editor and grid, which share the lines between them.
    for (key, panel) in [("1", Panel::Tree), ("2", Panel::Editor), ("3", Panel::Grid)] {
        type_text(&mut app, key);
        let buffer = draw(&mut app, 100, 20).backend().buffer().clone();
        let focused = workspace(&app).areas.of(panel);
        for area in [Panel::Tree, Panel::Editor, Panel::Grid].map(|p| workspace(&app).areas.of(p)) {
            for corner in [
                (area.left(), area.top()),
                (area.right() - 1, area.top()),
                (area.left(), area.bottom() - 1),
                (area.right() - 1, area.bottom() - 1),
            ] {
                let is_on_border = focused.contains(corner.into());
                assert_eq!(
                    buffer[corner].fg == Color::Cyan,
                    is_on_border,
                    "{panel:?} {corner:?}"
                );
            }
        }
    }
}
