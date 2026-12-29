use super::*;

fn open_help(app: &mut App) -> String {
    assert_eq!(press(app, KeyCode::Char('?')), []);
    assert!(app.help.is_some());
    screen(app)
}

/// The whole help on a screen that is high enough.
fn whole_help(app: &mut App) -> String {
    press(app, KeyCode::Char('?'));
    draw(app, 100, 60).backend().to_string()
}

#[test]
fn help_shows_the_keys_of_the_current_place_and_the_general_ones() {
    let (mut tree, _) = connected();
    let mut editor = editing("select 1");
    let mut preview = previewing();
    let mut structure = showing_structure();
    for (name, app) in [
        ("tree", &mut tree),
        ("editor", &mut editor),
        ("preview", &mut preview),
        ("structure", &mut structure),
    ] {
        insta::assert_snapshot!(name, whole_help(app));
    }
}

/// The app with this text in the editor, in normal mode.
fn editing(sql: &str) -> App {
    let (mut app, _) = connected();
    write_sql(&mut app, sql);
    app
}

#[test]
fn every_popup_has_help_that_returns_to_it() {
    let mut cell_editor = changes::editing_json();
    press(&mut cell_editor, KeyCode::Esc);
    let popups = [
        (picker(), "next connection"),
        (opened_from_url().0, "cancel connecting"),
        (asking_to_quit(), "yes"),
        (asking_to_run("drop table t"), "scroll down"),
        (viewing(VIEWED_JSON), "close the viewer"),
        (recall::showing_history(), "load the SQL"),
        (recall::showing_favorites(), "delete the favorite"),
        (changes::reviewing(), "commit the changes"),
        (cell_editor, "pending change"),
        (changes::asked_to_open_another_table(), "discard and open"),
    ];
    for (mut app, expected) in popups {
        let before = screen(&mut app);
        let help = open_help(&mut app);
        assert!(help.contains(expected), "{expected}: {help}");
        press(&mut app, KeyCode::Esc);
        assert_eq!(screen(&mut app), before);
        open_help(&mut app);
        press(&mut app, KeyCode::Char('?'));
        assert_eq!(screen(&mut app), before);
    }
}

#[test]
fn help_takes_the_keys_and_scrolls_when_it_does_not_fit() {
    let mut app = previewing();
    let first = open_help(&mut app);
    assert!(first.contains("Table") && !first.contains("General"));
    press(&mut app, KeyCode::Char('G'));
    let last = screen(&mut app);
    assert!(last.contains("show these keys"), "{last}");
    press(&mut app, KeyCode::Char('j'));
    assert_eq!(screen(&mut app), last);
    press(&mut app, KeyCode::Char('g'));
    press(&mut app, KeyCode::Char('k'));
    assert_eq!(screen(&mut app), first);
    for key in ['1', 'd', 's', '/'] {
        assert_eq!(press(&mut app, KeyCode::Char(key)), []);
    }
    press(&mut app, KeyCode::Esc);
    assert_eq!(focus(&app), Panel::Grid);
    assert!(workspace(&app).pending_changes().is_none());
}

#[test]
fn a_question_below_the_help_gets_no_answer() {
    let mut app = asking_to_run("drop table t");
    open_help(&mut app);
    for key in [KeyCode::Char('y'), KeyCode::Enter, KeyCode::Char('q')] {
        assert_eq!(press(&mut app, key), []);
    }
    press(&mut app, KeyCode::Esc);
    assert!(app.question.is_some() && !app.should_quit());

    let (mut app, _) = connected();
    open_help(&mut app);
    press(&mut app, KeyCode::Char('q'));
    assert!(app.should_quit());
}

#[test]
fn a_question_mark_is_text_while_the_user_types() {
    let mut app = typing_filter("a ");
    press(&mut app, KeyCode::Char('?'));
    assert!(app.help.is_none() && screen(&mut app).contains("Filter: a ?"));

    let mut app = editing("select 1");
    type_text(&mut app, "i?");
    assert!(app.help.is_none() && editor(&app).text().contains('?'));

    let (mut app, attempt) = opened_from_url();
    app.update(AppEvent::Db(DbEvent::PasswordRequired { attempt }));
    press(&mut app, KeyCode::Char('?'));
    let commands = press(&mut app, KeyCode::Enter);
    assert_eq!(typed_password(&commands), Some(Password::new("?")));

    let mut app = recall::naming("select 1");
    press(&mut app, KeyCode::Char('?'));
    assert!(app.help.is_none());

    let mut app = editing("select ?");
    type_text(&mut app, "0f?");
    assert!(app.help.is_none());
    assert_eq!(editor(&app).cursor_offset(), "select ".len());
}

/// Catches a key that works without a definition, and so without help.
#[test]
fn keys_outside_the_help_do_nothing() {
    let places: [fn() -> App; 10] = [
        picker,
        || connected().0,
        previewing,
        showing_structure,
        || searching("row 1"),
        || viewing(VIEWED_JSON),
        || searching_viewer("a"),
        recall::showing_history,
        recall::showing_favorites,
        changes::reviewing,
    ];
    let characters = (' '..='~').map(KeyCode::Char);
    let others = [
        KeyCode::Enter,
        KeyCode::Esc,
        KeyCode::Tab,
        KeyCode::BackTab,
        KeyCode::Backspace,
        KeyCode::Delete,
        KeyCode::Insert,
        KeyCode::Up,
        KeyCode::Down,
        KeyCode::Left,
        KeyCode::Right,
        KeyCode::Home,
        KeyCode::End,
        KeyCode::PageUp,
        KeyCode::PageDown,
        KeyCode::F(1),
        KeyCode::F(5),
    ];
    let codes: Vec<_> = characters.chain(others).collect();
    for place in places {
        let mut app = place();
        let before = screen(&mut app);
        for code in &codes {
            for modifiers in [KeyModifiers::NONE, KeyModifiers::CONTROL] {
                let key = KeyEvent::new(*code, modifiers);
                if app.key_context().action_of(key).is_some() {
                    continue;
                }
                let commands = app.update(AppEvent::Terminal(Event::Key(key)));
                assert_eq!(commands, Commands::default(), "{key:?}");
                assert_eq!(screen(&mut app), before, "{key:?}");
            }
        }
        assert!(!app.should_quit());
    }
}

#[test]
fn hints_follow_the_panel_and_the_state() {
    let status = |app: &mut App, width: u16| {
        let screen = draw(app, width, 20).backend().to_string();
        let line = screen.lines().last().unwrap().trim_matches('"').trim_end();
        line.to_owned()
    };
    let (mut app, attempt) = connected();
    assert!(status(&mut app, 100).contains("Enter open   / filter"));
    type_text(&mut app, "2");
    assert!(status(&mut app, 100).contains("Enter run   F5 run all"));
    type_text(&mut app, "i");
    assert!(status(&mut app, 100).contains("Ctrl-Space suggest"));
    type_text(&mut app, "select 1");
    press(&mut app, KeyCode::Esc);
    press(&mut app, KeyCode::Enter);
    assert!(status(&mut app, 100).contains("  Ctrl-C cancel   Enter run"));
    app.update(lost(attempt));
    assert!(status(&mut app, 100).ends_with("  R reconnect   q quit   ? help"));

    let mut app = previewing();
    let full = status(&mut app, 300);
    assert!(full.ends_with("q quit   ? help"), "{full}");
    let narrow = status(&mut app, 60);
    assert!(narrow.ends_with("  n/p page   s sort   ? help"), "{narrow}");
    assert!(status(&mut app, 40).ends_with("  ? help"));
}
