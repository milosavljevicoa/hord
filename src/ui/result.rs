use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Stylize;
use ratatui::text::Line;
use ratatui::widgets::Block;

use super::grid;
use super::text::{row_count, with_thousands_separators};
use crate::app::{LoadingEnd, QueryResult};
use crate::db::{MAX_RESULT_MEGABYTES, MAX_RESULT_ROWS};

pub fn render(
    result: &mut QueryResult,
    is_focused: bool,
    block: Block,
    frame: &mut Frame,
    area: Rect,
) {
    let row_count = row_count(result.grid.rows().len() as u64);
    let position = match result.end {
        LoadingEnd::Complete => format!(" {row_count} "),
        LoadingEnd::NotYet | LoadingEnd::LimitReached | LoadingEnd::Closed => {
            format!(" {row_count} loaded ")
        }
    };
    let block = block
        .title(" Result ")
        .title_bottom(Line::from(position).dim().right_aligned());
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let notice = match result.end {
        LoadingEnd::NotYet | LoadingEnd::Complete => None,
        LoadingEnd::LimitReached => Some(format!(
            "The limit of {} rows or {MAX_RESULT_MEGABYTES} MB is reached. Further rows are not shown.",
            with_thousands_separators(MAX_RESULT_ROWS as u64)
        )),
        LoadingEnd::Closed => {
            Some("The query is closed. Run it again to load more rows.".to_owned())
        }
    };
    let [rows_area, notice_area] = Layout::vertical([
        Constraint::Fill(1),
        Constraint::Length(notice.is_some().into()),
    ])
    .areas(inner);
    grid::render(&mut result.grid, is_focused, rows_area, frame.buffer_mut());
    if let Some(notice) = notice {
        frame.render_widget(Line::from(notice).yellow(), notice_area);
    }
}
