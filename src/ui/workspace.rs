use std::ops::RangeInclusive;

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Stylize;
use ratatui::symbols::merge::MergeStrategy;
use ratatui::text::Line;
use ratatui::widgets::{Block, Paragraph, Wrap};

use super::message::{commit_error_lines, error_lines};
use super::text::fit;
use super::{
    cell_editor, completion, editor, input, preview, result, status_bar, theme, tree, viewer,
};
use crate::app::{CommitState, GridContent, Hint, Link, Panel, PanelAreas, SearchState, Workspace};

const TREE_WIDTH: u16 = 32;
/// Neighboring panels overlap by one cell.
const SHARED_BORDER: i16 = -1;
const NOTICE_HEIGHTS: RangeInclusive<u16> = 3..=8;

pub fn render(
    label: &str,
    link: &Link,
    workspace: &mut Workspace,
    warning: Option<&str>,
    hints: &[Hint],
    frame: &mut Frame,
    area: Rect,
) {
    let notice = notice(link, warning, workspace, area.width);
    let notice_height = height_of(&notice, area.width);
    let [panels_area, notice_area, status_area] = Layout::vertical([
        Constraint::Fill(1),
        Constraint::Length(notice_height),
        Constraint::Length(1),
    ])
    .areas(area);
    match &mut workspace.viewer {
        Some(viewer) => viewer::render(viewer, &[], frame, panels_area),
        None => {
            render_panels(workspace, frame, panels_area);
            if let Some(popup) = &mut workspace.completion
                && let Some(cursor) = workspace.editor.state.cursor_screen_position()
            {
                completion::render(popup, cursor, frame, panels_area);
            }
        }
    }
    if let Some(cell_editor) = &mut workspace.cell_editor {
        cell_editor::render(cell_editor, frame, panels_area);
    }
    frame.render_widget(
        Paragraph::new(notice).wrap(Wrap { trim: false }),
        notice_area,
    );
    status_bar::render(label, link, workspace, hints, frame, status_area);
}

fn render_panels(workspace: &mut Workspace, frame: &mut Frame, area: Rect) {
    let [tree_area, right_area] =
        Layout::horizontal([Constraint::Max(TREE_WIDTH), Constraint::Fill(2)])
            .spacing(SHARED_BORDER)
            .areas(area);
    let [editor_area, grid_area] = Layout::vertical([Constraint::Fill(2), Constraint::Fill(3)])
        .spacing(SHARED_BORDER)
        .areas(right_area);
    workspace.areas = PanelAreas {
        tree: tree_area,
        editor: editor_area,
        grid: grid_area,
    };

    tree::render(
        &mut workspace.tree,
        &workspace.database,
        workspace.focus == Panel::Tree,
        panel_block(Panel::Tree, workspace.focus),
        frame,
        tree_area,
    );
    editor::render(
        &mut workspace.editor,
        editor::Language::Sql,
        editor::ModePosition::TopRight,
        workspace.focus == Panel::Editor,
        panel_block(Panel::Editor, workspace.focus),
        frame,
        editor_area,
    );
    // After the editor, because the line that they share holds the title of the grid.
    let is_grid_focused = workspace.focus == Panel::Grid;
    let mut grid_block = panel_block(Panel::Grid, workspace.focus);
    if let Some(search) = &workspace.search {
        let is_typing = search.state == SearchState::Typing;
        let mut line = input::line(" /", &search.input, is_typing, grid_area.width / 2);
        line.push_span(" ");
        grid_block = grid_block.title_bottom(line);
    }
    match &mut workspace.grid {
        GridContent::Preview(preview) => {
            preview::render(preview, is_grid_focused, grid_block, frame, grid_area);
        }
        GridContent::Result(result) => {
            result::render(result, is_grid_focused, grid_block, frame, grid_area);
        }
        GridContent::Empty => frame.render_widget(grid_block, grid_area),
    }
    let focused_area = workspace.areas.of(workspace.focus);
    theme::highlight_border(focused_area, frame.buffer_mut());
}

fn notice(
    link: &Link,
    warning: Option<&str>,
    workspace: &Workspace,
    width: u16,
) -> Vec<Line<'static>> {
    let commit_error = match &workspace.commit {
        CommitState::Failed(error) => commit_error_lines(error),
        CommitState::None | CommitState::Running(_) | CommitState::Done { .. } => Vec::new(),
    };
    if let Link::Down(error) = link {
        let mut lines = vec![Line::from("Not connected. Press R to reconnect.").bold()];
        lines.extend(commit_error);
        lines.extend(error_lines(error));
        return lines;
    }
    let warnings = warning.into_iter().chain(workspace.notice.as_deref());
    let mut lines: Vec<_> = warnings
        .flat_map(str::lines)
        .map(|text| Line::from(text.to_owned()).yellow())
        .collect();
    let has_commit_error = !commit_error.is_empty();
    lines.extend(commit_error);
    // Together they would look like one message, although the error is older.
    if workspace.notice.is_none()
        && !has_commit_error
        && let Some(error) = workspace
            .execution
            .as_ref()
            .and_then(|execution| execution.error())
    {
        lines.extend(error_lines(error));
    }
    let notices = &workspace.server_notices;
    if notices.hidden_count > 0 {
        let text = format!("{} earlier messages are not shown", notices.hidden_count);
        lines.push(Line::from(text).dim());
    }
    lines.extend(notices.shown.iter().map(|notice| {
        let text = format!("{}: {}", notice.severity, notice.message);
        Line::from(fit(&text, width).text).yellow()
    }));
    lines
}

/// Counts wrapped lines by their width. Wrapping at words can need one more, which is cut off.
fn height_of(lines: &[Line], width: u16) -> u16 {
    if lines.is_empty() {
        return 0;
    }
    let height: usize = lines
        .iter()
        .map(|line| line.width().div_ceil(width.max(1).into()).max(1))
        .sum();
    u16::try_from(height)
        .unwrap_or(u16::MAX)
        .clamp(*NOTICE_HEIGHTS.start(), *NOTICE_HEIGHTS.end())
}

fn panel_block(panel: Panel, focus: Panel) -> Block<'static> {
    let title = match panel {
        Panel::Tree => " 1 Tree ",
        Panel::Editor => " 2 Editor ",
        Panel::Grid => " 3 Grid ",
    };
    let is_focused = panel == focus;
    // `highlight_border` colors the border of the focused panel, when all of them are drawn.
    theme::block(false)
        .merge_borders(MergeStrategy::Fuzzy)
        .title(theme::title(title, is_focused))
}
