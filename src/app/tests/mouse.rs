use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};

use super::*;

const CLICK: MouseEventKind = MouseEventKind::Down(MouseButton::Left);

fn mouse(app: &mut App, kind: MouseEventKind, (column, row): (u16, u16)) -> Vec<DbCommand> {
    let event = MouseEvent {
        kind,
        column,
        row,
        modifiers: KeyModifiers::NONE,
    };
    app.update(AppEvent::Terminal(Event::Mouse(event))).db
}

/// Where the text first starts on the screen. This also draws, which sets the areas to click.
fn place_of(app: &mut App, text: &str) -> (u16, u16) {
    let terminal = draw(app, 100, 20);
    let buffer = terminal.backend().buffer();
    let wanted: Vec<String> = text.chars().map(String::from).collect();
    for y in 0..buffer.area.height {
        for x in 0..buffer.area.width {
            let is_match = wanted.iter().zip(x..).all(|(symbol, x)| {
                buffer
                    .cell((x, y))
                    .is_some_and(|cell| cell.symbol() == symbol)
            });
            if is_match {
                return (x, y);
            }
        }
    }
    panic!("no {text:?} on the screen:\n{}", screen(app));
}

fn click(app: &mut App, text: &str) -> Vec<DbCommand> {
    let place = place_of(app, text);
    mouse(app, CLICK, place)
}

fn wheel(app: &mut App, kind: MouseEventKind, text: &str) -> Vec<DbCommand> {
    let place = place_of(app, text);
    mouse(app, kind, place)
}

fn selected_cell(app: &App) -> (usize, usize) {
    let grid = match &workspace(app).grid {
        GridContent::Preview(preview) => match &preview.structure {
            Some(panel) => panel.grid().unwrap(),
            None => &preview.page.as_ref().unwrap().grid,
        },
        GridContent::Result(result) => &result.grid,
        GridContent::Empty => panic!("no rows"),
    };
    (grid.selected_row(), grid.selected_column())
}

#[test]
fn a_click_focuses_the_panel_also_on_its_border() {
    let mut app = previewing();
    for (title, panel) in [
        ("1 Tree", Panel::Tree),
        ("2 Editor", Panel::Editor),
        ("3 Grid", Panel::Grid),
    ] {
        assert_eq!(click(&mut app, title), []);
        assert_eq!(focus(&app), panel);
    }
    mouse(&mut app, CLICK, (0, 19));
    assert_eq!(focus(&app), Panel::Grid, "the status bar is no panel");
}

#[test]
fn a_click_selects_a_tree_node_and_only_its_arrow_expands_it() {
    let (mut app, _) = connected();
    type_text(&mut app, "3");
    click(&mut app, "orders");
    assert_eq!(focus(&app), Panel::Tree);
    let orders = TableRef::new("public", "orders");
    assert_eq!(workspace(&app).tree.selected_table(), Some(&orders));

    click(&mut app, "public");
    assert!(screen(&mut app).contains("▾ public"));
    assert_eq!(workspace(&app).tree.selected_table(), None);
    click(&mut app, "▾ public");
    assert!(screen(&mut app).contains("▸ public"));
    click(&mut app, "▸ public");
    assert!(screen(&mut app).contains("▾ public"));
    click(&mut app, "▾ app");
    assert!(!screen(&mut app).contains("public"));

    let (_, last_line) = place_of(&mut app, "└");
    mouse(&mut app, CLICK, (5, last_line - 1));
    assert!(
        screen(&mut app).contains("▸ app"),
        "empty lines are no node"
    );
}

#[test]
fn a_click_selects_the_cell_and_the_wheel_scrolls_the_rows() {
    let mut app = previewing();
    type_text(&mut app, "1");
    click(&mut app, "Row 2");
    assert_eq!(focus(&app), Panel::Grid);
    let (row, column) = selected_cell(&app);
    let (x, y) = place_of(&mut app, "Row 2");
    assert_eq!((row, column), (1, 1));
    mouse(&mut app, CLICK, (x + 1, y + 2));
    assert_eq!(selected_cell(&app), (3, 1));
    let header = place_of(&mut app, "3 Grid").1 + 1;
    mouse(&mut app, CLICK, (x, header));
    assert_eq!(selected_cell(&app), (3, 1), "the header is no row");

    type_text(&mut app, "1");
    wheel(&mut app, MouseEventKind::ScrollDown, "3 Grid");
    assert_eq!(focus(&app), Panel::Tree, "the wheel changes no focus");
    assert_eq!(selected_cell(&app), (3, 1));
    assert!(!screen(&mut app).contains("Row 3 "));
    wheel(&mut app, MouseEventKind::ScrollDown, "3 Grid");
    assert_eq!(selected_cell(&app), (6, 1), "the selection stays visible");
    wheel(&mut app, MouseEventKind::ScrollUp, "3 Grid");
    wheel(&mut app, MouseEventKind::ScrollUp, "3 Grid");
    assert_eq!(place_of(&mut app, "Row 2"), (x, y));
}

#[test]
fn the_structure_of_a_table_takes_clicks_too() {
    let mut app = showing_structure();
    click(&mut app, "type 4");
    assert_eq!(selected_cell(&app), (3, 0));
    wheel(&mut app, MouseEventKind::ScrollDown, "type 4");
    assert!(!screen(&mut app).contains("type 1 "));
}

#[test]
fn scrolling_near_the_end_loads_more_rows() {
    let (mut app, request) = paused();
    assert_eq!(wheel(&mut app, MouseEventKind::ScrollDown, "3 Grid"), []);
    let mut commands = Vec::new();
    for _ in 0..200 {
        commands.extend(wheel(&mut app, MouseEventKind::ScrollDown, "3 Grid"));
    }
    assert_eq!(commands, [DbCommand::LoadMoreRows(request)]);
}

#[test]
fn a_click_places_the_cursor_in_every_mode_of_the_editor() {
    let (mut app, _) = connected();
    write_sql(&mut app, "select 日本, two;\nselect 3");
    type_text(&mut app, "1");
    click(&mut app, "two");
    assert_eq!(focus(&app), Panel::Editor);
    let text = editor(&app).text();
    let offset = |part: &str| text.find(part).unwrap();
    assert_eq!(editor(&app).cursor_offset(), offset("two"));

    let (x, y) = place_of(&mut app, "two;");
    mouse(&mut app, CLICK, (x + 20, y));
    assert_eq!(editor(&app).cursor_offset(), offset(";"));
    type_text(&mut app, "i");
    mouse(&mut app, CLICK, (x + 3, y));
    assert_eq!(editor(&app).cursor_offset(), offset(";"));
    mouse(&mut app, CLICK, (x + 20, y));
    assert_eq!(editor(&app).cursor_offset(), offset("\n"), "after the end");
    type_text(&mut app, "!");
    assert!(editor(&app).text().contains("two;!\n"));

    press(&mut app, KeyCode::Esc);
    type_text(&mut app, "v");
    click(&mut app, "two");
    assert_eq!(app.key_context(), KeyContext::EditorNormal);
    type_text(&mut app, "d");
    click(&mut app, "two");
    assert_eq!(app.key_context(), KeyContext::EditorNormal);
}

#[test]
fn a_click_in_an_empty_editor_is_harmless() {
    let (mut app, _) = connected();
    let (x, y) = place_of(&mut app, "2 Editor");
    for mode in ["", "2i"] {
        type_text(&mut app, mode);
        mouse(&mut app, CLICK, (x + 5, y + 3));
        screen(&mut app);
        assert_eq!(editor(&app).cursor_offset(), 0);
    }
    type_text(&mut app, "ok");
    assert_eq!(editor(&app).text(), "ok");
}

#[test]
fn wrapped_lines_and_long_texts_take_clicks_and_scroll() {
    let (mut app, _) = connected();
    let long_line = format!("select {}target", "column_name, ".repeat(12));
    write_sql(
        &mut app,
        &format!("{long_line}\n{}", "select 1;\n".repeat(40)),
    );
    type_text(&mut app, "gg");
    click(&mut app, "target");
    let target = long_line.find("target").unwrap();
    assert_eq!(editor(&app).cursor_offset(), target);

    for _ in 0..5 {
        wheel(&mut app, MouseEventKind::ScrollDown, "2 Editor");
    }
    assert!(!screen(&mut app).contains("target"));
    assert_ne!(editor(&app).cursor_offset(), target);
    for _ in 0..5 {
        wheel(&mut app, MouseEventKind::ScrollUp, "2 Editor");
    }
    assert!(screen(&mut app).contains("select column_name"));
}

#[test]
fn a_click_answers_no_question() {
    let mut dangerous = asking_to_run("drop table t");
    let mut review = changes::reviewing();
    let mut leaving = changes::asked_to_open_another_table();
    let mut quitting = asking_to_quit();
    for app in [&mut dangerous, &mut review, &mut leaving, &mut quitting] {
        let before = screen(app);
        for row in 0..20 {
            for column in 0..100 {
                assert_eq!(mouse(app, CLICK, (column, row)), []);
            }
        }
        assert!(app.question.is_some() && !app.should_quit());
        assert_eq!(screen(app), before);
    }
}

#[test]
fn popups_keep_the_mouse_from_the_panels() {
    let (mut asking_password, attempt) = opened_from_url();
    asking_password.update(AppEvent::Db(DbEvent::PasswordRequired { attempt }));
    let mut helping = previewing();
    type_text(&mut helping, "?");
    let popups = [
        asking_password,
        helping,
        viewing(VIEWED_JSON),
        recall::naming("select 1"),
    ];
    for mut app in popups {
        let before = screen(&mut app);
        for place in [(5, 3), (50, 3), (50, 15)] {
            assert_eq!(mouse(&mut app, CLICK, place), []);
        }
        assert_eq!(screen(&mut app), before);
    }
}

#[test]
fn long_popups_scroll() {
    let mut help = previewing();
    type_text(&mut help, "?");
    let script: String = (0..30).map(|n| format!("delete from t{n}; ")).collect();
    for mut app in [help, asking_to_run(&script), viewing(&long_json())] {
        let first = screen(&mut app);
        mouse(&mut app, MouseEventKind::ScrollDown, (50, 10));
        assert_ne!(screen(&mut app), first);
        mouse(&mut app, MouseEventKind::ScrollUp, (50, 10));
        assert_eq!(screen(&mut app), first);
    }
}

fn long_json() -> String {
    let items: Vec<_> = (0..50).map(|n| n.to_string()).collect();
    format!("[{}]", items.join(","))
}

#[test]
fn lists_select_the_entry_under_the_pointer_without_loading_it() {
    let mut app = recall::showing_history();
    click(&mut app, "select pg_sleep");
    assert!(editor(&app).text().is_empty());
    press(&mut app, KeyCode::Enter);
    assert_eq!(editor(&app).text(), "select pg_sleep(60)");
}

#[test]
fn suggestions_take_the_mouse_and_the_editor_does_not() {
    let mut app = completing("select * from ");
    let suggestions: Vec<_> = suggested(&app).into_iter().map(str::to_owned).collect();
    let cursor = editor(&app).cursor_offset();
    click(&mut app, "1 Tree");
    assert_eq!(
        (focus(&app), suggested(&app).len()),
        (Panel::Editor, suggestions.len())
    );
    click(&mut app, "archive.old_invoices");
    assert_eq!(editor(&app).cursor_offset(), cursor);
    press(&mut app, KeyCode::Enter);
    assert_eq!(editor(&app).text(), "select * from archive.old_invoices");

    let mut app = completing("select * from ");
    wheel(&mut app, MouseEventKind::ScrollDown, "2 Editor");
    let popup = workspace(&app).completion.as_ref().unwrap();
    assert_eq!((popup.view.offset, popup.selected), (3, 3));
}

#[test]
fn a_click_moves_the_cursor_of_the_cell_editor() {
    let mut app = changes::editing_json();
    let before = workspace(&app)
        .cell_editor
        .as_ref()
        .unwrap()
        .editor
        .cursor_offset();
    click(&mut app, "}");
    let after = workspace(&app)
        .cell_editor
        .as_ref()
        .unwrap()
        .editor
        .cursor_offset();
    assert_ne!(before, after);
    assert_eq!(focus(&app), Panel::Grid);
}

#[test]
fn other_mouse_events_do_nothing() {
    let mut app = previewing();
    let before = screen(&mut app);
    for kind in [
        MouseEventKind::Down(MouseButton::Right),
        MouseEventKind::Up(MouseButton::Left),
        MouseEventKind::Drag(MouseButton::Left),
        MouseEventKind::Moved,
        MouseEventKind::ScrollLeft,
    ] {
        assert_eq!(wheel(&mut app, kind, "orders"), []);
    }
    assert_eq!(screen(&mut app), before);
}
