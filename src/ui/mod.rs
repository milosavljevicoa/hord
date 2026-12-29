mod cell_editor;
mod completion;
mod editor;
pub mod grid;
mod help;
mod hints;
mod input;
mod message;
mod picker;
mod popup;
mod preview;
mod query_status;
mod recall;
mod result;
pub mod scroll;
mod status_bar;
mod structure;
pub(crate) mod text;
mod theme;
mod tree;
pub mod viewer;
mod workspace;

use ratatui::Frame;
use ratatui::layout::Rect;

use crate::app::event_loop::TICK;
use crate::app::{App, Connection, Hint, Link, RecallPopup, Screen};

pub fn render(app: &mut App, frame: &mut Frame) {
    let area = frame.area();
    let hints = app.hints();
    match &mut app.screen {
        Screen::Picker { error } => picker::render(
            &app.saved,
            app.selected,
            app.warning.as_deref(),
            error.as_ref(),
            &hints,
            frame,
            area,
        ),
        Screen::Connection(connection) => {
            let warning = app.warning.as_deref();
            render_connection(
                connection,
                app.recall.as_mut(),
                warning,
                &hints,
                frame,
                area,
            );
        }
    }
    if let Some(question) = &mut app.question {
        popup::question(question, frame, area);
    }
    if let Some(help) = &mut app.help {
        help::render(help, &hints, frame, above_last_line(area));
    }
}

fn render_connection(
    connection: &mut Connection,
    popup: Option<&mut RecallPopup>,
    warning: Option<&str>,
    hints: &[Hint],
    frame: &mut Frame,
    area: Rect,
) {
    if let Some(workspace) = &mut connection.workspace {
        workspace::render(
            &connection.label,
            &connection.link,
            workspace,
            warning,
            hints,
            frame,
            area,
        );
    }
    if let Some(popup) = popup {
        recall::render(popup, frame, area);
    }
    match &connection.link {
        Link::AskingPassword { input, error } => {
            popup::password(&connection.label, input, error.as_ref(), frame, area);
        }
        Link::Connecting { ticks } if connection.workspace.is_none() => {
            popup::connecting(&connection.label, TICK * *ticks, hints, frame, area);
        }
        Link::Down(error) if connection.workspace.is_none() => {
            popup::failed(&connection.label, error, hints, frame, area);
        }
        Link::Connecting { .. } | Link::Down(_) | Link::Up => {}
    }
}

/// The status bar stays visible, because it names the connection.
fn above_last_line(area: Rect) -> Rect {
    let height = area.height.saturating_sub(1);
    Rect { height, ..area }
}
