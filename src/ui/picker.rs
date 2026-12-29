use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Stylize;
use ratatui::text::Line;
use ratatui::widgets::{Paragraph, Row, Table, TableState, Wrap};

use super::message::error_lines;
use super::{hints, theme};
use crate::APP_NAME;
use crate::app::Hint;
use crate::config::ConnectionSpec;
use crate::db::DbError;

const MESSAGE_HEIGHT: u16 = 4;

pub fn render(
    saved: &[ConnectionSpec],
    selected: usize,
    warning: Option<&str>,
    error: Option<&DbError>,
    hints: &[Hint],
    frame: &mut Frame,
    area: Rect,
) {
    let mut message = error.map(error_lines).unwrap_or_default();
    message.extend(
        warning
            .iter()
            .map(|text| Line::from((*text).to_owned()).yellow()),
    );
    let message_height = if message.is_empty() {
        0
    } else {
        MESSAGE_HEIGHT
    };
    let [list_area, message_area, hints_area] = Layout::vertical([
        Constraint::Fill(1),
        Constraint::Length(message_height),
        Constraint::Length(1),
    ])
    .areas(area);

    let space = usize::from(hints_area.width).saturating_sub(1);
    let mut state = TableState::new().with_selected(selected);
    frame.render_stateful_widget(connection_table(saved), list_area, &mut state);
    frame.render_widget(
        Paragraph::new(message).wrap(Wrap { trim: false }),
        message_area,
    );
    frame.render_widget(
        hints::line(hints, space).right_aligned(),
        Rect {
            width: hints_area.width.saturating_sub(1),
            ..hints_area
        },
    );
}

fn connection_table(connections: &[ConnectionSpec]) -> Table<'static> {
    let name_width = connections
        .iter()
        .map(|spec| Line::from(spec.label()).width() as u16)
        .max()
        .unwrap_or(0);
    let rows = connections.iter().map(|spec| {
        let mark = if spec.read_only { "read-only" } else { "" };
        Row::new([Line::from(spec.label()), Line::from(mark).yellow()])
    });
    Table::new(rows, [Constraint::Length(name_width), Constraint::Fill(1)])
        .column_spacing(3)
        .highlight_symbol("> ")
        .row_highlight_style(theme::selected(true))
        .block(theme::block(true).title(theme::title(format!(" {APP_NAME}: connections "), true)))
}
