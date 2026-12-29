use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Style, Stylize};
use ratatui::text::Line;
use ratatui::widgets::{Block, Paragraph, Wrap};

use super::message::error_lines;
use super::text::fit;
use super::{input, theme};
use crate::app::{Tree, TreeNode};

const ERROR_HEIGHT: u16 = 4;

pub fn render(
    tree: &mut Tree,
    database: &str,
    is_focused: bool,
    block: Block,
    frame: &mut Frame,
    area: Rect,
) {
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let message = message(tree);
    let message_height = if message.is_empty() { 0 } else { ERROR_HEIGHT };
    let is_filtered = tree.filter.is_editing || !tree.filter.input.text().is_empty();
    let [rows_area, message_area, filter_area] = Layout::vertical([
        Constraint::Fill(1),
        Constraint::Length(message_height),
        Constraint::Length(is_filtered.into()),
    ])
    .areas(inner);
    render_rows(tree, database, is_focused, frame, rows_area);
    frame.render_widget(
        Paragraph::new(message).wrap(Wrap { trim: false }),
        message_area,
    );
    if is_filtered {
        let filter = &tree.filter;
        let line = input::line("/", &filter.input, filter.is_editing, filter_area.width);
        frame.render_widget(line, filter_area);
    }
}

fn message(tree: &Tree) -> Vec<Line<'static>> {
    match &tree.error {
        Some(error) => error_lines(error),
        None if tree.has_no_match() => vec![Line::from("No matching tables").dim()],
        None => Vec::new(),
    }
}

fn render_rows(tree: &mut Tree, database: &str, is_focused: bool, frame: &mut Frame, area: Rect) {
    let rows = tree.visible_rows();
    let selected = tree.selected_index(&rows);
    tree.view.show(area, selected, rows.len());
    let visible = rows.iter().enumerate().skip(tree.view.offset);
    for (line, (index, row)) in area.rows().zip(visible) {
        let name = match &row.node {
            TreeNode::Database => database,
            TreeNode::Schema(name) => name,
            TreeNode::Table(table) => &table.name,
        };
        let indent = " ".repeat(row.node.indent().into());
        let arrow = match &row.node {
            TreeNode::Table(_) => "",
            _ if row.is_expanded => "▾ ",
            _ => "▸ ",
        };
        let text = fit(&format!("{indent}{arrow}{name}"), line.width).text;
        let style = if index == selected {
            theme::selected(is_focused)
        } else {
            Style::new()
        };
        frame.render_widget(Line::from(text).style(style), line);
    }
}
