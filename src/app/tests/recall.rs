use std::io;

use super::*;
use crate::store::{
    Favorite, HistoryEntry, IfExists, RunStatus, SaveOutcome, StatementRun, StoreCommand,
    StoreError, StoreEvent,
};

fn store_commands(app: &mut App, code: KeyCode) -> Vec<StoreCommand> {
    store_commands_with(app, code, KeyModifiers::NONE)
}

fn store_commands_with(app: &mut App, code: KeyCode, modifiers: KeyModifiers) -> Vec<StoreCommand> {
    let key = KeyEvent::new(code, modifiers);
    let commands = app.update(AppEvent::Terminal(Event::Key(key)));
    assert_eq!(commands.db, [], "nothing may run");
    commands.store
}

fn ctrl(app: &mut App, character: char) -> Vec<StoreCommand> {
    store_commands_with(app, KeyCode::Char(character), KeyModifiers::CONTROL)
}

fn answer(app: &mut App, event: StoreEvent) {
    let commands = app.update(AppEvent::Store(event));
    assert_eq!(commands, Commands::default());
}

fn denied() -> StoreError {
    StoreError::Write {
        path: "/home/me/file".into(),
        source: io::Error::from(io::ErrorKind::PermissionDenied),
    }
}

fn entry(minute: u32, sql: &str, status: RunStatus, rows: u64) -> HistoryEntry {
    HistoryEntry {
        at: format!("2026-12-28T16:{minute}:00Z"),
        run: StatementRun {
            connection: "db.example.com:5432".into(),
            database: "app".into(),
            sql: sql.into(),
            status,
            rows,
            ms: 18,
        },
    }
}

fn favorite(name: &str, sql: &str) -> Favorite {
    Favorite {
        name: name.into(),
        sql: sql.into(),
    }
}

pub fn showing_history() -> App {
    let (mut app, _) = connected();
    assert_eq!(ctrl(&mut app, 'o'), [StoreCommand::LoadHistory]);
    let entries = vec![
        entry(43, "select *\nfrom users", RunStatus::Ok, 1_500),
        entry(42, "delete from orders where id = 1", RunStatus::Error, 0),
        entry(41, "select pg_sleep(60)", RunStatus::Cancelled, 0),
    ];
    answer(&mut app, StoreEvent::HistoryLoaded(Ok(entries)));
    app
}

pub fn showing_favorites() -> App {
    let (mut app, _) = connected();
    assert_eq!(ctrl(&mut app, 'f'), [StoreCommand::LoadFavorites]);
    let favorites = vec![
        favorite("active users", "SELECT * FROM users WHERE active"),
        favorite("日本", "select 2"),
        favorite("orders", "select * from orders"),
    ];
    answer(&mut app, StoreEvent::FavoritesLoaded(Ok(favorites)));
    app
}

pub fn naming(sql: &str) -> App {
    let (mut app, _) = connected();
    write_sql(&mut app, sql);
    assert_eq!(ctrl(&mut app, 's'), []);
    app
}

fn save(name: &str, sql: &str, if_exists: IfExists) -> StoreCommand {
    StoreCommand::SaveFavorite {
        favorite: favorite(name, sql),
        if_exists,
    }
}

fn saved(name: &str, result: Result<SaveOutcome, StoreError>) -> StoreEvent {
    StoreEvent::FavoriteSaved {
        name: name.into(),
        result,
    }
}

#[test]
fn both_lists_and_the_name_prompt_look_right() {
    insta::assert_snapshot!("history", screen(&mut showing_history()));
    insta::assert_snapshot!("favorites", screen(&mut showing_favorites()));
    insta::assert_snapshot!("name", screen(&mut naming("select 1")));
}

#[test]
fn an_entry_replaces_the_text_without_running_and_undo_brings_it_back() {
    for keys in ["", "i"] {
        let (mut app, _) = connected();
        write_sql(&mut app, "old\ntext");
        type_text(&mut app, keys);
        ctrl(&mut app, 'o');
        let entries = vec![
            entry(43, "newest", RunStatus::Ok, 1),
            entry(42, "select 1", RunStatus::Ok, 1),
        ];
        answer(&mut app, StoreEvent::HistoryLoaded(Ok(entries)));
        assert_eq!(store_commands(&mut app, KeyCode::Char('j')), []);
        assert_eq!(store_commands(&mut app, KeyCode::Enter), []);
        assert!(app.recall.is_none());
        assert_eq!(editor(&app).text(), "select 1");
        type_text(&mut app, "u");
        assert_eq!(editor(&app).text(), "old\ntext", "{keys:?}");
    }
}

#[test]
fn a_loaded_entry_moves_the_focus_to_the_editor() {
    let mut app = showing_favorites();
    assert_eq!(focus(&app), Panel::Tree);
    store_commands(&mut app, KeyCode::Enter);
    assert_eq!(focus(&app), Panel::Editor);
    assert_eq!(editor(&app).text(), "SELECT * FROM users WHERE active");
}

#[test]
fn search_takes_app_keys_as_text_and_ignores_case() {
    let mut app = showing_favorites();
    type_text(&mut app, "/dq");
    assert!(!app.should_quit() && app.question.is_none());
    assert!(screen(&mut app).contains("Nothing matches."));
    press_with(&mut app, KeyCode::Char('u'), KeyModifiers::CONTROL);
    app.update(AppEvent::Terminal(Event::Paste("FROM ORD".into())));
    let shown = screen(&mut app);
    assert!(shown.contains("select * from orders") && !shown.contains("active users"));
    press(&mut app, KeyCode::Enter);
    press(&mut app, KeyCode::Enter);
    assert_eq!(editor(&app).text(), "select * from orders");

    let mut app = showing_history();
    type_text(&mut app, "/SLEEP");
    press(&mut app, KeyCode::Esc);
    assert!(screen(&mut app).contains("delete from orders"));
    press(&mut app, KeyCode::Esc);
    assert!(app.recall.is_none());
}

#[test]
fn deleting_a_favorite_needs_a_confirmation() {
    let mut app = showing_favorites();
    type_text(&mut app, "j");
    assert_eq!(store_commands(&mut app, KeyCode::Char('d')), []);
    assert!(screen(&mut app).contains("will be deleted."));
    assert_eq!(
        store_commands(&mut app, KeyCode::Enter),
        [],
        "No is default"
    );
    type_text(&mut app, "d");
    let name = "日本".to_owned();
    let expected = StoreCommand::DeleteFavorite { name: name.clone() };
    assert_eq!(store_commands(&mut app, KeyCode::Char('y')), [expected]);

    let failed = StoreEvent::FavoriteDeleted {
        name: name.clone(),
        result: Err(denied()),
    };
    answer(&mut app, failed);
    let shown = screen(&mut app);
    assert!(shown.contains("cannot write /home/me/file") && shown.contains("select 2"));
    let result = Ok(());
    answer(&mut app, StoreEvent::FavoriteDeleted { name, result });
    assert!(!screen(&mut app).contains("select 2"));
    press(&mut app, KeyCode::Enter);
    assert_eq!(editor(&app).text(), "select * from orders");
}

#[test]
fn d_does_nothing_in_the_history() {
    let mut app = showing_history();
    assert_eq!(store_commands(&mut app, KeyCode::Char('d')), []);
    assert!(app.question.is_none());
}

#[test]
fn ctrl_s_saves_the_selection_or_else_the_whole_text() {
    let mut app = naming("select 1;\nselect 2");
    type_text(&mut app, " my q1 ");
    let expected = save("my q1", "select 1;\nselect 2", IfExists::Refuse);
    assert_eq!(store_commands(&mut app, KeyCode::Enter), [expected]);
    assert_eq!(store_commands(&mut app, KeyCode::Enter), [], "only once");
    answer(&mut app, saved("my q1", Ok(SaveOutcome::Saved)));
    assert!(app.recall.is_none());
    assert!(screen(&mut app).contains("Saved the favorite \"my q1\"."));

    press_with(&mut app, KeyCode::Char('V'), KeyModifiers::SHIFT);
    ctrl(&mut app, 's');
    type_text(&mut app, "b");
    let expected = save("b", "select 2", IfExists::Refuse);
    assert_eq!(store_commands(&mut app, KeyCode::Enter), [expected]);
}

#[test]
fn ctrl_s_works_only_in_the_editor() {
    let mut app = naming("select 1");
    press(&mut app, KeyCode::Esc);
    type_text(&mut app, "1");
    ctrl(&mut app, 's');
    assert!(app.recall.is_none());
}

#[test]
fn empty_queries_and_names_are_refused() {
    let mut app = naming(" \n ");
    assert!(app.recall.is_none());
    assert!(screen(&mut app).contains("There is no SQL to save."));

    let mut app = naming("select 1");
    for name in ["", "  "] {
        type_text(&mut app, name);
        assert_eq!(store_commands(&mut app, KeyCode::Enter), []);
        assert!(screen(&mut app).contains("A favorite needs a name."));
    }
}

#[test]
fn overwriting_a_favorite_needs_a_confirmation() {
    let mut app = naming("select 1");
    type_text(&mut app, "a");
    store_commands(&mut app, KeyCode::Enter);
    answer(&mut app, saved("a", Ok(SaveOutcome::NameTaken)));
    assert!(screen(&mut app).contains("A favorite named \"a\" already exists."));
    assert_eq!(
        store_commands(&mut app, KeyCode::Enter),
        [],
        "No is default"
    );

    type_text(&mut app, "b");
    let expected = save("ab", "select 1", IfExists::Refuse);
    assert_eq!(store_commands(&mut app, KeyCode::Enter), [expected]);
    answer(&mut app, saved("ab", Ok(SaveOutcome::NameTaken)));
    let expected = save("ab", "select 1", IfExists::Replace);
    assert_eq!(store_commands(&mut app, KeyCode::Char('y')), [expected]);
}

#[test]
fn failures_are_shown_and_queries_still_work() {
    let mut app = naming("select 1");
    type_text(&mut app, "a");
    press(&mut app, KeyCode::Enter);
    answer(&mut app, saved("a", Err(denied())));
    assert!(screen(&mut app).contains("cannot write /home/me/file"));
    press(&mut app, KeyCode::Esc);

    for (key, failed) in [
        ('o', StoreEvent::HistoryLoaded(Err(denied()))),
        ('f', StoreEvent::FavoritesLoaded(Err(denied()))),
    ] {
        ctrl(&mut app, key);
        answer(&mut app, failed);
        assert!(screen(&mut app).contains("cannot write /home/me/file"));
        press(&mut app, KeyCode::Esc);
    }
    answer(&mut app, StoreEvent::HistoryNotSaved(denied()));
    assert!(screen(&mut app).contains("The history was not saved: cannot write"));
    sent_query(&press(&mut app, KeyCode::Enter));
}

/// Runs the script and starts its first statement.
fn running(script: &str) -> (App, RequestId) {
    let (mut app, _) = connected();
    write_sql(&mut app, script);
    let (request, _) = sent_query(&press(&mut app, KeyCode::F(5)));
    start_statement(&mut app, request, 0);
    (app, request)
}

fn start_statement(app: &mut App, request: RequestId, index: usize) {
    let transaction = TransactionStatus::None;
    let started = QueryEvent::StatementStarted { index, transaction };
    tell(app, request, started);
}

fn ran(app: &mut App, request: RequestId, outcome: Outcome, ms: u64) -> Vec<StoreCommand> {
    let ran = DbEvent::StatementRan {
        request,
        outcome,
        elapsed: Duration::from_millis(ms),
    };
    app.update(AppEvent::Db(ran)).store
}

fn record(sql: &str, status: RunStatus, rows: u64, ms: u64) -> StoreCommand {
    StoreCommand::Record(StatementRun {
        connection: "localhost:6000".into(),
        database: "app".into(),
        sql: sql.into(),
        status,
        rows,
        ms,
    })
}

#[test]
fn every_statement_is_recorded_once_with_its_own_numbers() {
    let (mut app, request) = running("select 1; update t set a = 1 where b; select 1/0");
    start_result(&mut app, request, 3);
    let done = |affected| Outcome::Done { affected };
    let recorded = ran(&mut app, request, done(None), 5);
    assert_eq!(recorded, [record("select 1", RunStatus::Ok, 3, 5)]);
    assert_eq!(ran(&mut app, request, done(None), 5), []);

    start_statement(&mut app, request, 1);
    let recorded = ran(&mut app, request, done(Some(7)), 6);
    let update = "update t set a = 1 where b";
    assert_eq!(recorded, [record(update, RunStatus::Ok, 7, 6)]);

    start_statement(&mut app, request, 2);
    let failed = Outcome::Failed(DbError::new("division by zero"));
    let recorded = ran(&mut app, request, failed, 7);
    assert_eq!(recorded, [record("select 1/0", RunStatus::Error, 0, 7)]);
}

#[test]
fn an_interrupted_statement_is_recorded() {
    let (mut app, _) = running("select 1");
    app.update(AppEvent::Tick);
    let recorded = store_commands(&mut app, KeyCode::Char('q'));
    assert_eq!(recorded, [record("select 1", RunStatus::Cancelled, 0, 100)]);
    assert!(app.should_quit());

    let (mut app, request) = running("select 1");
    let recorded = app.update(lost(AttemptId::default().next())).store;
    assert_eq!(recorded, [record("select 1", RunStatus::Error, 0, 0)]);
    assert_eq!(ran(&mut app, request, Outcome::Cancelled, 1), []);
    assert_eq!(store_commands(&mut app, KeyCode::Char('q')), []);
}

#[test]
fn declined_and_blocked_statements_are_not_recorded() {
    let mut app = asking_to_run("drop table t");
    assert_eq!(store_commands(&mut app, KeyCode::Char('n')), []);
    let mut app = connected_read_only();
    write_sql(&mut app, "delete from t where a");
    assert_eq!(store_commands(&mut app, KeyCode::Enter), []);
    assert_eq!(store_commands(&mut app, KeyCode::Char('q')), []);
}
