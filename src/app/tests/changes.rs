use super::*;
use crate::clipboard::CopyRoute;
use crate::db::CommitError;

/// The columns `id` (key), `name` (not null), `note`, `body` (jsonb) and `total` (generated).
fn users(number: u64, rows: &[[&str; 3]], id_has_default: bool) -> PreviewPage {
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
    let columns = vec![
        ColumnInfo {
            nullable: false,
            has_default: id_has_default,
            is_primary_key: true,
            ..column("id")
        },
        ColumnInfo {
            nullable: false,
            ..column("name")
        },
        column("note"),
        ColumnInfo {
            type_name: "jsonb".into(),
            ..column("body")
        },
        ColumnInfo {
            is_generated: true,
            ..column("total")
        },
    ];
    let rows = rows
        .iter()
        .map(|[id, name, body]| {
            let text = |value: &str| Some(value.to_owned());
            vec![text(id), text(name), None, text(body), text("9")]
        })
        .collect();
    PreviewPage {
        columns,
        ..page(number, rows, true)
    }
}

const ROWS: [[&str; 3]; 3] = [
    ["1", "Ann", "{\"a\":1}"],
    ["2", "Bob", "null"],
    ["3", "Cid", "[]"],
];

fn previewing_users_with(id_has_default: bool) -> App {
    let (mut app, _) = connected();
    let (id, _) = request(&open_table(&mut app, "customers"));
    load(&mut app, id, users(0, &ROWS, id_has_default));
    app
}

fn previewing_users() -> App {
    previewing_users_with(true)
}

fn save(app: &mut App) {
    press_with(app, KeyCode::Char('s'), KeyModifiers::CONTROL);
}

/// Replaces the first line of the selected cell.
fn edit_cell(app: &mut App, text: &str) {
    type_text(app, "e");
    press_with(app, KeyCode::Char('D'), KeyModifiers::SHIFT);
    type_text(app, "i");
    type_text(app, text);
    save(app);
    assert!(workspace(app).cell_editor.is_none(), "{}", screen(app));
}

fn notice(app: &App) -> &str {
    workspace(app).notice.as_deref().unwrap_or_default()
}

fn pending_count(app: &App) -> usize {
    workspace(app)
        .pending_changes()
        .map_or(0, |changes| changes.len())
}

fn sql(app: &App) -> String {
    let changes = workspace(app).pending_changes().expect("pending changes");
    changes.script().text()
}

/// The statements between `BEGIN` and `COMMIT`.
fn row_statements(app: &App) -> Vec<String> {
    let changes = workspace(app).pending_changes().expect("pending changes");
    changes.script().row_statements().to_vec()
}

/// An edited, a deleted and a new row.
pub fn changed() -> App {
    let mut app = previewing_users();
    type_text(&mut app, "l");
    edit_cell(&mut app, "it's");
    type_text(&mut app, "jd");
    type_text(&mut app, "o");
    app
}

pub fn reviewing() -> App {
    let mut app = changed();
    assert_eq!(press(&mut app, KeyCode::Char('w')), []);
    assert!(matches!(app.question, Some(Question::ReviewChanges(_))));
    app
}

pub fn editing_json() -> App {
    let mut app = previewing_users();
    type_text(&mut app, "llleji");
    app
}

pub fn asked_to_open_another_table() -> App {
    let mut app = changed();
    ask_for_orders(&mut app);
    app
}

fn ask_for_orders(app: &mut App) {
    type_text(app, "1/");
    press_with(app, KeyCode::Char('u'), KeyModifiers::CONTROL);
    type_text(app, "orders");
    press(app, KeyCode::Enter);
    assert_eq!(press(app, KeyCode::Enter), []);
    assert!(matches!(app.question, Some(Question::LeaveChanges(_))));
}

fn finish_commit(
    app: &mut App,
    request: RequestId,
    result: Result<u64, CommitError>,
) -> Vec<DbCommand> {
    app.update(AppEvent::Db(DbEvent::Committed { request, result }))
        .db
}

/// Approves the review, and returns the request of the commit.
fn approve(app: &mut App) -> RequestId {
    let (id, query) = request(&press(app, KeyCode::Char('y')));
    assert!(matches!(query, BrowseQuery::Commit(_)));
    id
}

#[test]
fn changed_rows_are_marked_and_counted() {
    let mut app = changed();
    assert_eq!(pending_count(&app), 3);
    insta::assert_snapshot!(screen(&mut app));
}

#[test]
fn the_review_shows_the_sql_that_runs() {
    let mut app = reviewing();
    insta::assert_snapshot!(screen(&mut app));
    let expected = sql(&app);
    let (_, query) = request(&press(&mut app, KeyCode::Char('y')));
    let BrowseQuery::Commit(script) = query else {
        panic!("expected a commit, got {query:?}");
    };
    assert_eq!(script.text(), expected);
}

#[test]
fn escape_leaves_the_review_with_nothing_sent() {
    let mut app = reviewing();
    for code in [KeyCode::Char('n'), KeyCode::Enter, KeyCode::Char('j')] {
        assert_eq!(press(&mut app, code), []);
        assert!(app.question.is_some(), "{code:?} is no answer");
    }
    assert_eq!(press(&mut app, KeyCode::Esc), []);
    assert!(app.question.is_none());
    assert_eq!(pending_count(&app), 3);
}

#[test]
fn statements_follow_the_order_of_the_first_change_of_each_row() {
    let mut app = previewing_users();
    type_text(&mut app, "jjl");
    edit_cell(&mut app, "C");
    type_text(&mut app, "k");
    edit_cell(&mut app, "B");
    type_text(&mut app, "jl");
    edit_cell(&mut app, "note");
    assert_eq!(
        row_statements(&app),
        [
            r#"UPDATE "public"."customers" SET "name" = 'C', "note" = 'note' WHERE "id" = '3' AND "name" = 'Cid' AND "note" IS NULL;"#,
            r#"UPDATE "public"."customers" SET "name" = 'B' WHERE "id" = '2' AND "name" = 'Bob';"#,
        ]
    );
    type_text(&mut app, "d");
    assert_eq!(
        row_statements(&app)[0],
        r#"DELETE FROM "public"."customers" WHERE "id" = '3';"#
    );
}

#[test]
fn an_edited_key_still_finds_the_row_by_the_old_one() {
    let mut app = previewing_users();
    edit_cell(&mut app, "10");
    type_text(&mut app, "l");
    edit_cell(&mut app, "A");
    assert_eq!(
        row_statements(&app),
        [
            r#"UPDATE "public"."customers" SET "id" = '10', "name" = 'A' WHERE "id" = '1' AND "name" = 'Ann';"#
        ]
    );
}

#[test]
fn undo_takes_back_one_change_at_a_time() {
    let mut app = previewing_users();
    type_text(&mut app, "l");
    edit_cell(&mut app, "A");
    edit_cell(&mut app, "AA");
    type_text(&mut app, "d");
    assert!(sql(&app).contains("DELETE"));
    type_text(&mut app, "u");
    assert!(sql(&app).contains("'AA'"));
    type_text(&mut app, "u");
    assert!(sql(&app).contains("= 'A'"));
    type_text(&mut app, "u");
    assert_eq!(pending_count(&app), 0);
    assert!(screen(&mut app).contains("Ann"));
    type_text(&mut app, "u");
    assert_eq!(notice(&app), "There is no change to undo.");
}

#[test]
fn restoring_the_old_value_removes_the_change() {
    let mut app = previewing_users();
    type_text(&mut app, "l");
    edit_cell(&mut app, "A");
    edit_cell(&mut app, "Ann");
    assert_eq!(pending_count(&app), 0);

    type_text(&mut app, "ll");
    type_text(&mut app, "ejjo");
    type_text(&mut app, "[]");
    press(&mut app, KeyCode::Esc);
    save(&mut app);
    assert!(workspace(&app).cell_editor.is_some(), "invalid JSON");
    type_text(&mut app, "ddkA");
    press_with(&mut app, KeyCode::Char(' '), KeyModifiers::NONE);
    save(&mut app);
    assert_eq!(pending_count(&app), 0, "only the layout differs");
}

#[test]
fn deleting_a_new_row_removes_it() {
    let mut app = previewing_users();
    type_text(&mut app, "ood");
    assert_eq!(pending_count(&app), 1);
    type_text(&mut app, "gd");
    assert_eq!(pending_count(&app), 0);
    type_text(&mut app, "u");
    assert_eq!(pending_count(&app), 1);
}

#[test]
fn unset_null_and_empty_cells_of_a_new_row_differ() {
    let mut app = previewing_users();
    type_text(&mut app, "o");
    type_text(&mut app, "lex");
    type_text(&mut app, "i");
    type_text(&mut app, "x");
    press(&mut app, KeyCode::Backspace);
    save(&mut app);
    type_text(&mut app, "lx");
    assert_eq!(
        row_statements(&app),
        [r#"INSERT INTO "public"."customers" ("name", "note") VALUES ('', NULL);"#]
    );
    insta::assert_snapshot!(screen(&mut app));
}

#[test]
fn a_new_row_without_values_uses_the_defaults() {
    let mut app = previewing_users();
    type_text(&mut app, "o");
    assert_eq!(
        row_statements(&app),
        [r#"INSERT INTO "public"."customers" DEFAULT VALUES;"#]
    );
}

#[test]
fn a_duplicate_has_no_key_and_must_get_one_if_there_is_no_default() {
    let mut app = previewing_users_with(false);
    type_text(&mut app, "jD");
    assert_eq!(
        row_statements(&app),
        [
            r#"INSERT INTO "public"."customers" ("name", "note", "body") VALUES ('Bob', NULL, 'null');"#
        ]
    );
    type_text(&mut app, "l");
    assert_eq!(press(&mut app, KeyCode::Char('w')), []);
    assert!(app.question.is_none());
    assert!(
        notice(&app).contains("needs a value for \"id\""),
        "{}",
        notice(&app)
    );
    // The missing cell is selected now.
    edit_cell(&mut app, "7");
    press(&mut app, KeyCode::Char('w'));
    assert!(app.question.is_some());

    let mut app = previewing_users_with(true);
    type_text(&mut app, "Dw");
    assert!(app.question.is_some());
}

#[test]
fn cells_that_cannot_change_say_why() {
    let mut app = previewing_users();
    type_text(&mut app, "lx");
    assert_eq!(notice(&app), "\"name\" does not allow NULL.");
    type_text(&mut app, "llle");
    assert_eq!(
        notice(&app),
        "PostgreSQL generates the values of \"total\"."
    );
    type_text(&mut app, "x");
    assert!(notice(&app).contains("generates"));
    type_text(&mut app, "dhhx");
    assert!(notice(&app).contains("will be deleted"));
    assert_eq!(pending_count(&app), 1);
}

#[test]
fn without_a_primary_key_only_new_rows_can_change() {
    let mut app = previewing();
    for key in ["e", "d", "D", "x"] {
        type_text(&mut app, key);
        assert!(
            notice(&app).contains("public.orders has no primary key"),
            "{key}"
        );
    }
    type_text(&mut app, "o");
    edit_cell(&mut app, "5");
    type_text(&mut app, "D");
    assert!(notice(&app).contains("no primary key"));
    assert_eq!(
        row_statements(&app),
        [r#"INSERT INTO "public"."orders" ("id") VALUES ('5');"#]
    );
    type_text(&mut app, "d");
    assert_eq!(pending_count(&app), 0);
}

#[test]
fn results_and_read_only_previews_say_why_they_cannot_change() {
    let (mut app, _) = paused();
    type_text(&mut app, "3");
    for key in ["e", "o", "D", "d", "x", "u"] {
        type_text(&mut app, key);
        assert!(
            notice(&app).contains("result of a query cannot be changed"),
            "{key}"
        );
    }
    press(&mut app, KeyCode::Enter);
    type_text(&mut app, "e");
    assert!(notice(&app).contains("result of a query"));

    let mut app = connected_read_only();
    let (id, _) = request(&open_table(&mut app, "customers"));
    load(&mut app, id, users(0, &ROWS, true));
    for key in ["e", "o", "D", "d", "x", "u", "w"] {
        type_text(&mut app, key);
        assert!(notice(&app).contains("read-only"), "{key}");
    }
}

#[test]
fn changes_survive_paging_sorting_filtering_and_results() {
    let mut app = changed();
    let expected = sql(&app);
    let (id, _) = request(&press(&mut app, KeyCode::Char('n')));
    load(&mut app, id, users(1, &[["4", "Dan", "1"]], true));
    let shown = screen(&mut app);
    assert!(
        shown.contains("+ <default>") && !shown.contains("~ "),
        "{shown}"
    );
    assert!(shown.contains("201–201 of"), "new rows have no position");
    assert_eq!(sql(&app), expected);

    // On the page of a filter, only one of the changed rows is there.
    type_text(&mut app, "fid > 1");
    let (id, _) = request(&press(&mut app, KeyCode::Enter));
    load(&mut app, id, users(0, &ROWS[1..], true));
    let shown = screen(&mut app);
    assert!(shown.contains("- 2") && !shown.contains("it's"), "{shown}");

    write_sql(&mut app, "select 1");
    let (query, _) = sent_query(&press(&mut app, KeyCode::Enter));
    start_result(&mut app, query, 1);
    assert_eq!(sql(&app), expected);
    let (id, _) = request(&open_table(&mut app, "customers"));
    load(&mut app, id, users(0, &ROWS, true));
    let shown = screen(&mut app);
    assert!(
        shown.contains("~ 1") && shown.contains("- 2") && shown.contains("it's"),
        "{shown}"
    );
}

#[test]
fn changed_columns_stop_further_edits() {
    let mut app = changed();
    let expected = sql(&app);
    let (id, _) = request(&press(&mut app, KeyCode::Char('n')));
    let mut other = users(1, &ROWS, true);
    other.columns.swap(1, 2);
    load(&mut app, id, other);
    type_text(&mut app, "o");
    assert!(notice(&app).contains("columns of this table changed"));
    assert_eq!(sql(&app), expected);
    screen(&mut app);
}

#[test]
fn opening_another_table_asks_first() {
    let mut app = asked_to_open_another_table();
    insta::assert_snapshot!(screen(&mut app));
    press(&mut app, KeyCode::Esc);
    assert!(app.question.is_none());
    assert_eq!(pending_count(&app), 3);

    ask_for_orders(&mut app);
    let (_, query) = request(&press(&mut app, KeyCode::Char('d')));
    assert!(
        matches!(query, BrowseQuery::LoadPage { table, .. } if table == TableRef::new("public", "orders"))
    );
    assert_eq!(pending_count(&app), 0);
}

#[test]
fn committing_before_opening_another_table_opens_it_after_a_success() {
    let mut app = asked_to_open_another_table();
    press(&mut app, KeyCode::Char('c'));
    let commit = approve(&mut app);
    let commands = finish_commit(&mut app, commit, Ok(3));
    let (_, query) = request(&commands[1..]);
    assert!(
        matches!(query, BrowseQuery::LoadPage { table, .. } if table == TableRef::new("public", "orders"))
    );

    let mut app = asked_to_open_another_table();
    press(&mut app, KeyCode::Char('c'));
    let commit = approve(&mut app);
    assert_eq!(
        finish_commit(&mut app, commit, Err(CommitError::Cancelled)),
        []
    );
    assert_eq!(pending_count(&app), 3);
}

#[test]
fn quitting_asks_first() {
    let mut app = changed();
    type_text(&mut app, "q");
    assert!(!app.should_quit());
    press(&mut app, KeyCode::Enter);
    assert!(!app.should_quit() && app.question.is_none());

    type_text(&mut app, "qc");
    let commit = approve(&mut app);
    type_text(&mut app, "q");
    assert!(screen(&mut app).contains("The changes are being committed."));
    press(&mut app, KeyCode::Esc);
    finish_commit(&mut app, commit, Ok(3));
    assert!(app.should_quit());

    let mut app = changed();
    type_text(&mut app, "qd");
    assert!(app.should_quit());
}

#[test]
fn changes_survive_a_lost_connection_and_can_be_committed_after_it() {
    let attempt = AttemptId::default().next();
    let mut app = changed();
    let expected = sql(&app);
    app.update(lost(attempt));
    type_text(&mut app, "q");
    let shown = screen(&mut app);
    assert!(shown.contains("Reconnect with R"), "{shown}");
    type_text(&mut app, "c");
    press(&mut app, KeyCode::Esc);
    assert!(!app.should_quit());

    assert_eq!(press(&mut app, KeyCode::Char('R')), []);
    press(&mut app, KeyCode::Esc);
    assert!(app.is_disconnected());
    press(&mut app, KeyCode::Char('R'));
    let commands = press(&mut app, KeyCode::Char('c'));
    let second = super::attempt(&commands);
    connect(&mut app, second);
    assert!(matches!(app.question, Some(Question::ReviewChanges(_))));
    assert_eq!(sql(&app), expected);
    press(&mut app, KeyCode::Esc);

    app.update(lost(second));
    press(&mut app, KeyCode::Char('R'));
    let commands = press(&mut app, KeyCode::Char('d'));
    super::attempt(&commands);
    assert_eq!(pending_count(&app), 0);
}

#[test]
fn a_commit_clears_the_changes_and_loads_the_page_again() {
    let mut app = reviewing();
    let commit = approve(&mut app);
    assert!(screen(&mut app).contains("committing 3 changes"));
    type_text(&mut app, "d");
    assert!(notice(&app).contains("being committed"));

    let (id, query) = request(&finish_commit(&mut app, commit, Ok(3)));
    assert!(matches!(query, BrowseQuery::LoadPage { page: 0, .. }));
    let shown = screen(&mut app);
    assert!(shown.contains("committed, 3 rows affected"), "{shown}");
    assert!(shown.contains("it's"), "no old value may show: {shown}");
    type_text(&mut app, "d");
    assert!(notice(&app).contains("older than the last commit"));
    load(&mut app, id, users(0, &[["1", "it's", "{}"]], true));
    let shown = screen(&mut app);
    assert!(!shown.contains("~ 1"), "{shown}");
    type_text(&mut app, "d");
    assert_eq!(pending_count(&app), 1);
}

#[test]
fn a_failed_commit_keeps_the_changes_and_shows_the_statement() {
    let mut app = reviewing();
    let statement = r#"UPDATE "public"."customers" SET "name" = 'x' WHERE "id" = '1';"#;
    let commit = approve(&mut app);
    let conflict = CommitError::WrongRowCount {
        statement: statement.into(),
        rows: 0,
    };
    assert_eq!(finish_commit(&mut app, commit, Err(conflict)), []);
    insta::assert_snapshot!(screen(&mut app));
    assert_eq!(pending_count(&app), 3);

    press(&mut app, KeyCode::Char('w'));
    let commit = approve(&mut app);
    let error = Box::new(DbError {
        sqlstate: Some("23505".into()),
        ..DbError::new("duplicate key value")
    });
    let failed = CommitError::Statement {
        statement: "COMMIT;".into(),
        error,
    };
    finish_commit(&mut app, commit, Err(failed));
    let shown = screen(&mut app);
    assert!(
        shown.contains("duplicate key value (23505)") && shown.contains("Statement: COMMIT;"),
        "{shown}"
    );
}

#[test]
fn ctrl_c_cancels_a_commit_and_waits_for_its_answer() {
    let mut app = reviewing();
    let commit = approve(&mut app);
    assert_eq!(ctrl_c(&mut app), [DbCommand::CancelRequest(commit)]);
    assert!(workspace(&app).is_committing());
    finish_commit(&mut app, commit, Err(CommitError::Cancelled));
    let shown = screen(&mut app);
    assert!(shown.contains("The commit was cancelled"), "{shown}");
    assert_eq!(pending_count(&app), 3);
}

#[test]
fn an_unknown_outcome_stays_visible_while_the_connection_is_down() {
    let mut app = reviewing();
    let commit = approve(&mut app);
    let error = CommitError::OutcomeUnknown(DbError::new("connection closed"));
    finish_commit(&mut app, commit, Err(error));
    app.update(lost(AttemptId::default().next()));
    let shown = screen(&mut app);
    assert!(shown.contains("its outcome is unknown"), "{shown}");
    assert_eq!(pending_count(&app), 3);
}

#[test]
fn json_opens_formatted_and_must_be_valid() {
    let mut app = editing_json();
    type_text(&mut app, ",");
    save(&mut app);
    insta::assert_snapshot!(screen(&mut app));
    press(&mut app, KeyCode::Backspace);
    save(&mut app);
    assert!(workspace(&app).cell_editor.is_none());
    assert_eq!(pending_count(&app), 0);

    let mut app = previewing_users();
    type_text(&mut app, "lll");
    press(&mut app, KeyCode::Enter);
    type_text(&mut app, "e");
    assert!(workspace(&app).viewer.is_none());
    type_text(&mut app, "ja0");
    press(&mut app, KeyCode::Esc);
    type_text(&mut app, "q1");
    assert!(!app.should_quit(), "the editor takes every key");
    press(&mut app, KeyCode::Esc);
    assert!(workspace(&app).cell_editor.is_none());
    assert_eq!(pending_count(&app), 0);
}

fn clipboard_commands(app: &mut App, keys: &str) -> Vec<ClipboardCommand> {
    keys.chars()
        .flat_map(|key| {
            let key = KeyEvent::from(KeyCode::Char(key));
            app.update(AppEvent::Terminal(Event::Key(key))).clipboard
        })
        .collect()
}

fn copy(text: &str, label: &str) -> ClipboardCommand {
    ClipboardCommand::Copy {
        text: text.into(),
        label: label.into(),
    }
}

#[test]
fn cells_and_rows_are_copied() {
    let mut app = previewing_users();
    assert_eq!(
        clipboard_commands(&mut app, "llly"),
        [copy("{\"a\":1}", "the cell")]
    );
    assert_eq!(
        clipboard_commands(&mut app, "hy"),
        [copy("", "a cell without a value")]
    );
    let header = "id\tname\tnote\tbody\ttotal";
    let first = "1\tAnn\t\t\"{\"\"a\"\":1}\"\t9";
    let second = "2\tBob\t\tnull\t9";
    assert_eq!(
        clipboard_commands(&mut app, "Y"),
        [copy(&format!("{header}\n{first}"), "1 row")]
    );
    for end in ["y", "Y"] {
        let commands = clipboard_commands(&mut app, &format!("gVj{end}"));
        let text = format!("{header}\n{first}\n{second}");
        assert_eq!(commands, [copy(&text, "2 rows")]);
    }
    let copied = ClipboardEvent::Copied {
        label: "2 rows".into(),
        route: CopyRoute::Terminal,
    };
    app.update(AppEvent::Clipboard(copied));
    assert!(screen(&mut app).contains("copied 2 rows through the terminal"));
}

#[test]
fn keys_that_change_rows_do_nothing_while_rows_are_selected() {
    let mut app = previewing_users();
    assert_eq!(clipboard_commands(&mut app, "Vjdxon"), []);
    assert_eq!(pending_count(&app), 0);
    press(&mut app, KeyCode::Esc);
    type_text(&mut app, "d");
    assert_eq!(pending_count(&app), 1);
}

#[test]
fn rows_of_a_result_are_copied() {
    let (mut app, _) = paused();
    type_text(&mut app, "3");
    let commands = clipboard_commands(&mut app, "Vjy");
    assert!(
        matches!(&commands[..], [ClipboardCommand::Copy { label, .. }] if label == "2 rows"),
        "{commands:?}"
    );
}

#[test]
fn editors_use_the_same_clipboard() {
    let (mut app, _) = connected();
    write_sql(&mut app, "select 1\n;");
    type_text(&mut app, "k");
    assert_eq!(
        clipboard_commands(&mut app, "yy"),
        [copy("select 1\n", "1 line")]
    );
    assert_eq!(clipboard_commands(&mut app, "p"), [ClipboardCommand::Read]);
    let text = ClipboardEvent::Read("from outside\n".into());
    app.update(AppEvent::Clipboard(text));
    assert_eq!(editor(&app).text(), "select 1\nfrom outside\n;");

    let mut app = previewing_users();
    type_text(&mut app, "le");
    assert_eq!(clipboard_commands(&mut app, "p"), [ClipboardCommand::Read]);
    app.update(AppEvent::Clipboard(ClipboardEvent::Read("ika".into())));
    save(&mut app);
    assert!(sql(&app).contains("'Aikann'"), "{}", sql(&app));
}

#[test]
fn escape_closes_the_cell_editor_only_in_normal_mode() {
    let mut app = previewing_users();
    type_text(&mut app, "ei!");
    press(&mut app, KeyCode::Esc);
    type_text(&mut app, "v");
    press(&mut app, KeyCode::Esc);
    type_text(&mut app, "d");
    press(&mut app, KeyCode::Esc);
    assert!(workspace(&app).cell_editor.is_some());
    press(&mut app, KeyCode::Esc);
    assert!(workspace(&app).cell_editor.is_none());
    assert_eq!(pending_count(&app), 0);
}
