use std::borrow::Cow;
use std::collections::HashMap;
use std::ops::RangeInclusive;

use ratatui::buffer::Buffer;
use ratatui::layout::{Constraint, Layout, Position, Rect};
use ratatui::style::{Color, Modifier, Style};

use super::scroll::ListView;
use super::text::{Fitted, fit};
use super::theme;

const MAX_COLUMN_WIDTH: u16 = 40;
const SEPARATOR: &str = " │ ";
const SEPARATOR_WIDTH: u16 = 3;
const HEADER_HEIGHT: u16 = 1;
pub(super) const NULL: &str = "NULL";
/// The column of the row marks and the space after it.
const MARKS_WIDTH: u16 = 2;

/// Rows with a selected cell and a scroll position. It knows nothing about where the rows are from.
pub struct GridState {
    columns: Vec<String>,
    /// Full values. `None` is `NULL`.
    rows: Vec<Vec<Option<String>>>,
    widths: Vec<u16>,
    /// A column with a mark in front of its name.
    mark: Option<(usize, char)>,
    row_marks: HashMap<usize, RowMark>,
    /// What stands in cells that have no value, by row and column. Other empty cells are `NULL`.
    placeholders: HashMap<(usize, usize), &'static str>,
    selected_row: usize,
    selected_column: usize,
    /// The other end of the selected rows, while the user selects several.
    selection_start: Option<usize>,
    /// The lines of the rows, without the header.
    view: ListView,
    first_column: usize,
}

/// How a row differs from the database.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowMark {
    New,
    Edited,
    Deleted,
}

impl RowMark {
    fn symbol(self) -> &'static str {
        match self {
            Self::New => "+",
            Self::Edited => "~",
            Self::Deleted => "-",
        }
    }

    fn style(self) -> Style {
        match self {
            Self::New => Style::new().fg(Color::Green),
            Self::Edited => Style::new().fg(Color::Yellow),
            Self::Deleted => Style::new().fg(Color::Red),
        }
    }
}

/// Where a search starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchStep {
    SelectedCell,
    NextCell,
    PreviousCell,
}

impl GridState {
    pub fn new(columns: Vec<String>, rows: Vec<Vec<Option<String>>>) -> Self {
        let widths = columns
            .iter()
            .map(|name| fit(name, MAX_COLUMN_WIDTH).width.max(1))
            .collect();
        let mut grid = Self {
            columns,
            rows: Vec::new(),
            widths,
            mark: None,
            row_marks: HashMap::new(),
            placeholders: HashMap::new(),
            selected_row: 0,
            selected_column: 0,
            selection_start: None,
            view: ListView::default(),
            first_column: 0,
        };
        grid.append(rows);
        grid
    }

    pub fn append(&mut self, rows: Vec<Vec<Option<String>>>) {
        self.widen_for(&rows);
        self.rows.extend(rows);
    }

    fn widen_for(&mut self, rows: &[Vec<Option<String>>]) {
        for row in rows {
            for (column, value) in row.iter().enumerate() {
                self.widen(column, value.as_deref().unwrap_or(NULL));
            }
        }
    }

    fn widen(&mut self, column: usize, text: &str) {
        if let Some(width) = self.widths.get_mut(column) {
            *width = fit(text, MAX_COLUMN_WIDTH).width.max(*width);
        }
    }

    /// Replaces the first `old_count` rows. The selected row stays selected, unless it is gone.
    /// Marks and placeholders end, because they belong to positions.
    pub fn replace_first_rows(&mut self, old_count: usize, rows: Vec<Vec<Option<String>>>) {
        self.widen_for(&rows);
        let new_count = rows.len();
        self.rows.splice(..old_count, rows);
        if self.selected_row >= old_count {
            self.selected_row = self.selected_row - old_count + new_count;
        }
        self.selected_row = self.selected_row.min(self.last_row());
        self.selection_start = None;
        self.row_marks.clear();
        self.placeholders.clear();
    }

    /// Returns the old value. The cell must exist.
    pub fn replace_value(
        &mut self,
        row: usize,
        column: usize,
        value: Option<String>,
    ) -> Option<String> {
        self.widen(column, value.as_deref().unwrap_or(NULL));
        std::mem::replace(&mut self.rows[row][column], value)
    }

    pub fn mark_row(&mut self, row: usize, mark: RowMark) {
        self.row_marks.insert(row, mark);
    }

    /// Shows the text instead of `NULL` in a cell without a value.
    pub fn set_placeholder(&mut self, row: usize, column: usize, text: &'static str) {
        self.widen(column, text);
        self.placeholders.insert((row, column), text);
    }

    /// What stands in a cell instead of a value.
    pub fn placeholder(&self, row: usize, column: usize) -> Option<&'static str> {
        self.placeholders.get(&(row, column)).copied()
    }

    pub fn selected_placeholder(&self) -> Option<&'static str> {
        self.placeholder(self.selected_row, self.selected_column)
    }

    pub fn columns(&self) -> &[String] {
        &self.columns
    }

    pub fn rows(&self) -> &[Vec<Option<String>>] {
        &self.rows
    }

    pub fn selected_row(&self) -> usize {
        self.selected_row
    }

    pub fn selected_column(&self) -> usize {
        self.selected_column
    }

    /// `None` if there are no rows.
    pub fn selected_value(&self) -> Option<&Option<String>> {
        self.rows.get(self.selected_row)?.get(self.selected_column)
    }

    /// Does nothing if there is no such column.
    pub fn mark_column(&mut self, name: &str, mark: char) {
        let Some(column) = self.columns.iter().position(|column| column == name) else {
            return;
        };
        self.mark = Some((column, mark));
        let header_width = fit(&self.header(column), MAX_COLUMN_WIDTH).width;
        self.widths[column] = self.widths[column].max(header_width);
    }

    fn header(&self, column: usize) -> Cow<'_, str> {
        let name = &self.columns[column];
        match self.mark {
            Some((marked, mark)) if marked == column => format!("{mark} {name}").into(),
            _ => name.into(),
        }
    }

    /// Selects a cell that contains the text, ignoring case. It continues at the other end. If no
    /// cell matches, the selection stays and the answer is `false`. `NULL` matches nothing.
    pub fn select_match(&mut self, text: &str, step: SearchStep) -> bool {
        let column_count = self.columns.len();
        let count = self.rows.len() * column_count;
        let selected = self.selected_row * column_count + self.selected_column;
        let wanted = text.to_lowercase();
        let found = (0..count)
            .map(|distance| match step {
                SearchStep::SelectedCell => (selected + distance) % count,
                SearchStep::NextCell => (selected + distance + 1) % count,
                SearchStep::PreviousCell => (selected + count - distance - 1) % count,
            })
            .map(|cell| (cell / column_count, cell % column_count))
            .find(|(row, column)| {
                self.rows[*row]
                    .get(*column)
                    .and_then(Option::as_ref)
                    .is_some_and(|value| contains_ignoring_case(value, &wanted))
            });
        if let Some((row, column)) = found {
            self.selected_row = row;
            self.selected_column = column;
        }
        found.is_some()
    }

    /// Does nothing if there is no such cell.
    pub fn select_cell(&mut self, row: usize, column: usize) {
        self.selected_row = row.min(self.last_row());
        self.selected_column = column.min(self.last_column());
    }

    pub fn start_selecting_rows(&mut self) {
        self.selection_start = Some(self.selected_row);
    }

    pub fn stop_selecting_rows(&mut self) {
        self.selection_start = None;
    }

    pub fn is_selecting_rows(&self) -> bool {
        self.selection_start.is_some()
    }

    /// The row of the selected cell, or all rows up to where the user started to select.
    pub fn selected_rows(&self) -> &[Vec<Option<String>>] {
        self.rows.get(self.selected_row_range()).unwrap_or_default()
    }

    fn selected_row_range(&self) -> RangeInclusive<usize> {
        let start = self.selection_start.unwrap_or(self.selected_row);
        start.min(self.selected_row)..=start.max(self.selected_row)
    }

    pub fn select_up(&mut self) {
        self.selected_row = self.selected_row.saturating_sub(1);
    }

    pub fn select_down(&mut self) {
        self.selected_row = (self.selected_row + 1).min(self.last_row());
    }

    pub fn select_left(&mut self) {
        self.selected_column = self.selected_column.saturating_sub(1);
    }

    pub fn select_right(&mut self) {
        self.selected_column = (self.selected_column + 1).min(self.last_column());
    }

    pub fn select_first_row(&mut self) {
        self.selected_row = 0;
    }

    pub fn select_last_row(&mut self) {
        self.selected_row = self.last_row();
    }

    /// Continues in the same column, for another page of the same rows.
    pub fn keep_column_of(&mut self, other: &GridState) {
        if self.columns == other.columns {
            self.selected_column = other.selected_column;
            self.first_column = other.first_column;
        }
    }

    fn last_row(&self) -> usize {
        self.rows.len().saturating_sub(1)
    }

    fn last_column(&self) -> usize {
        self.columns.len().saturating_sub(1)
    }

    fn scroll_to_selection(&mut self, area: Rect) {
        let header_height = HEADER_HEIGHT.min(area.height);
        let rows_area = Rect {
            y: area.y + header_height,
            height: area.height - header_height,
            ..area
        };
        self.view
            .show(rows_area, self.selected_row, self.rows.len());
        self.first_column = self.first_column.min(self.selected_column);
        while self.first_column < self.selected_column
            && self.width_up_to_selection() > area.width.into()
        {
            self.first_column += 1;
        }
    }

    /// Keeps the selected cell, unless its row leaves the view.
    pub fn scroll_by(&mut self, lines: isize) {
        let count = self.rows.len();
        let row = self.view.scroll_by(lines, self.selected_row, count);
        self.select_cell(row, self.selected_column);
    }

    /// The row and the column of the cell on the screen. The separator after a cell belongs to it.
    pub fn cell_at(&self, position: Position) -> Option<(usize, usize)> {
        let row = self.view.item_at(position, self.rows.len())?;
        let mut columns = self.visible_columns(self.view.area);
        let (column, _) =
            columns.find(|(_, area)| position.x < area.right().saturating_add(SEPARATOR_WIDTH))?;
        Some((row, column))
    }

    /// The visible columns, and the part of the area that each one fills.
    fn visible_columns(&self, area: Rect) -> impl Iterator<Item = (usize, Rect)> {
        let mut x = area.x;
        (self.first_column..self.columns.len()).map_while(move |column| {
            let width = self.widths[column].min(area.right().checked_sub(x)?);
            let column_area = Rect { x, width, ..area };
            x = x.saturating_add(width + SEPARATOR_WIDTH);
            (width > 0).then_some((column, column_area))
        })
    }

    fn width_up_to_selection(&self) -> usize {
        let shown = &self.widths[self.first_column..=self.selected_column];
        let separators = (shown.len() - 1) * usize::from(SEPARATOR_WIDTH);
        shown.iter().copied().map(usize::from).sum::<usize>() + separators
    }
}

pub fn render(grid: &mut GridState, is_focused: bool, area: Rect, buffer: &mut Buffer) {
    let full_area = area;
    let marks_width = match grid.row_marks.is_empty() {
        true => 0,
        false => MARKS_WIDTH.min(area.width),
    };
    let [marks_area, area] =
        Layout::horizontal([Constraint::Length(marks_width), Constraint::Fill(1)]).areas(area);
    grid.scroll_to_selection(area);
    if is_focused && !grid.is_selecting_rows() {
        highlight_current_row(grid, full_area, buffer);
    }
    render_row_marks(grid, marks_area, buffer);
    let separator_style = Style::new().add_modifier(Modifier::DIM);
    for (column, column_area) in grid.visible_columns(area) {
        render_column(grid, is_focused, column, column_area, buffer);
        if column + 1 < grid.columns.len() {
            let x = column_area.right();
            for y in area.rows().map(|row| row.y) {
                let space = usize::from(area.right() - x);
                buffer.set_stringn(x, y, SEPARATOR, space, separator_style);
            }
        }
    }
}

/// Goes below everything else in the row, which keeps this background unless it has its own.
fn highlight_current_row(grid: &GridState, area: Rect, buffer: &mut Buffer) {
    if grid.rows.is_empty() {
        return;
    }
    let line = usize::from(HEADER_HEIGHT) + grid.selected_row - grid.view.offset;
    if let Some(row_area) = area.rows().nth(line) {
        buffer.set_style(row_area, theme::current_row());
    }
}

fn render_row_marks(grid: &GridState, area: Rect, buffer: &mut Buffer) {
    let lines = area.rows().skip(HEADER_HEIGHT.into());
    for (line, row) in lines.zip(grid.view.offset..grid.rows.len()) {
        if let Some(mark) = grid.row_marks.get(&row) {
            render_text(
                mark.symbol(),
                mark.style().add_modifier(Modifier::BOLD),
                line,
                buffer,
            );
        }
    }
}

fn render_column(
    grid: &GridState,
    is_focused: bool,
    column: usize,
    area: Rect,
    buffer: &mut Buffer,
) {
    let mut lines = area.rows();
    let Some(header) = lines.next() else {
        return;
    };
    let header_style = Style::new().add_modifier(Modifier::BOLD | Modifier::UNDERLINED);
    render_text(&grid.header(column), header_style, header, buffer);

    let rows = grid.rows.iter().enumerate().skip(grid.view.offset);
    for (line, (index, row)) in lines.zip(rows) {
        let Some(value) = row.get(column) else {
            continue;
        };
        let mark = grid.row_marks.get(&index);
        let mut style = mark.map_or_else(Style::new, |mark| mark.style());
        let text = value.as_deref().unwrap_or_else(|| {
            style = style.add_modifier(Modifier::DIM | Modifier::ITALIC);
            grid.placeholder(index, column).unwrap_or(NULL)
        });
        let is_in_range = grid.is_selecting_rows() && grid.selected_row_range().contains(&index);
        let is_selected = index == grid.selected_row && column == grid.selected_column;
        style = match (is_in_range, is_selected) {
            (true, true) => style.patch(theme::cursor()),
            (true, false) => style.patch(theme::selected_range()),
            // The color of a row mark stays.
            (false, true) => theme::selected(is_focused).patch(style),
            (false, false) => style,
        };
        render_text(text, style, line, buffer);
    }
}

fn render_text(text: &str, style: Style, area: Rect, buffer: &mut Buffer) {
    let Fitted { text, .. } = fit(text, area.width);
    buffer.set_style(area, style);
    buffer.set_string(area.x, area.y, text, style);
}

/// `wanted` must be in lower case.
fn contains_ignoring_case(value: &str, wanted: &str) -> bool {
    if value.is_ascii() && wanted.is_ascii() {
        // Without a copy, because this can run over hundreds of megabytes.
        let wanted = wanted.as_bytes();
        return wanted.is_empty()
            || value
                .as_bytes()
                .windows(wanted.len())
                .any(|part| part.eq_ignore_ascii_case(wanted));
    }
    value.to_lowercase().contains(wanted)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grid(columns: &[&str], rows: &[&[Option<&str>]]) -> GridState {
        let columns = columns.iter().map(|name| (*name).to_owned()).collect();
        let rows = rows
            .iter()
            .map(|row| row.iter().map(|value| value.map(str::to_owned)).collect())
            .collect();
        GridState::new(columns, rows)
    }

    fn draw(grid: &mut GridState, width: u16, height: u16) -> Buffer {
        let mut buffer = Buffer::empty(Rect::new(0, 0, width, height));
        render(grid, true, buffer.area, &mut buffer);
        buffer
    }

    fn lines(buffer: &Buffer) -> Vec<String> {
        ratatui::backend::TestBackend::with_lines(
            buffer
                .content
                .chunks(buffer.area.width.into())
                .map(|cells| cells.iter().map(|cell| cell.symbol()).collect::<String>()),
        )
        .to_string()
        .lines()
        .map(|line| line.trim_matches('"').trim_end().to_owned())
        .collect()
    }

    fn numbers(count: usize) -> GridState {
        let columns = vec!["n".into(), "square".into()];
        let rows = (0..count)
            .map(|n| vec![Some(n.to_string()), Some((n * n).to_string())])
            .collect();
        GridState::new(columns, rows)
    }

    #[test]
    fn null_differs_from_empty_and_from_the_word() {
        let mut grid = grid(
            &["a"],
            &[&[Some("x")], &[None], &[Some("")], &[Some("NULL")]],
        );
        let buffer = draw(&mut grid, 6, 5);
        assert_eq!(buffer[(0, 2)].symbol(), "N");
        assert!(buffer[(0, 2)].modifier.contains(Modifier::ITALIC));
        assert_eq!(buffer[(0, 3)].symbol(), " ");
        assert_eq!(buffer[(0, 4)].symbol(), "N");
        assert!(!buffer[(0, 4)].modifier.contains(Modifier::ITALIC));
    }

    #[test]
    fn long_values_are_cut_but_stay_in_memory() {
        let long = "x".repeat(100);
        let mut grid = grid(&["a", "b"], &[&[Some(&long), Some("end")]]);
        let expected = format!("{}… │ end", "x".repeat(39));
        assert_eq!(lines(&draw(&mut grid, 60, 2))[1], expected);
        assert_eq!(grid.rows()[0][0].as_deref(), Some(long.as_str()));
    }

    #[test]
    fn appended_rows_widen_their_columns_and_keep_the_selection() {
        let mut grid = numbers(3);
        grid.select_last_row();
        grid.append(vec![vec![Some("1000".into()), None]]);
        assert_eq!(lines(&draw(&mut grid, 20, 5))[4], "1000 │ NULL");
        assert_eq!(grid.selected_row(), 2);
    }

    #[test]
    fn view_follows_the_selection_down_and_up() {
        let mut grid = numbers(100);
        grid.select_last_row();
        let screen = lines(&draw(&mut grid, 20, 4));
        assert_eq!(
            screen,
            ["n  │ square", "97 │ 9409", "98 │ 9604", "99 │ 9801"]
        );
        grid.select_down();
        assert_eq!(grid.selected_row(), 99);
        grid.select_first_row();
        let screen = lines(&draw(&mut grid, 20, 4));
        assert_eq!(screen, ["n  │ square", "0  │ 0", "1  │ 1", "2  │ 4"]);
    }

    #[test]
    fn view_follows_the_selection_sideways() {
        let mut grid = grid(
            &["first", "second", "third"],
            &[&[Some("1"), Some("2"), Some("3")]],
        );
        assert_eq!(lines(&draw(&mut grid, 12, 1)), ["first │ sec…"]);
        grid.select_right();
        assert_eq!(lines(&draw(&mut grid, 12, 1)), ["second │ th…"]);
        grid.select_right();
        grid.select_right();
        assert_eq!(grid.selected_column(), 2);
        assert_eq!(lines(&draw(&mut grid, 12, 1)), ["third"]);
        grid.select_left();
        grid.select_left();
        assert_eq!(lines(&draw(&mut grid, 12, 1)), ["first │ sec…"]);
    }

    #[test]
    fn search_ignores_case_and_continues_at_the_other_end() {
        let mut grid = grid(
            &["a", "b"],
            &[
                &[Some("ÄPFEL"), None],
                &[Some("x"), Some("an Apple")],
                &[Some("APPLE"), Some("null")],
            ],
        );
        let mut find = |text, step| {
            let is_found = grid.select_match(text, step);
            (is_found, grid.selected_row(), grid.selected_column())
        };
        assert_eq!(find("aPPle", SearchStep::SelectedCell), (true, 1, 1));
        assert_eq!(find("apple", SearchStep::SelectedCell), (true, 1, 1));
        assert_eq!(find("apple", SearchStep::NextCell), (true, 2, 0));
        assert_eq!(find("apple", SearchStep::NextCell), (true, 1, 1));
        assert_eq!(find("apple", SearchStep::PreviousCell), (true, 2, 0));
        assert_eq!(find("äpfel", SearchStep::NextCell), (true, 0, 0));
        assert_eq!(find("NULL", SearchStep::NextCell), (true, 2, 1));
        assert_eq!(find("null", SearchStep::NextCell), (true, 2, 1));
        assert_eq!(find("pear", SearchStep::NextCell), (false, 2, 1));
    }

    #[test]
    fn mark_stays_visible_in_front_of_a_long_name() {
        let long = "x".repeat(50);
        let mut grid = grid(&["a", &long], &[&[Some("1"), Some("2")]]);
        grid.mark_column("a", '▲');
        assert_eq!(lines(&draw(&mut grid, 8, 1)), ["▲ a │ x…"]);
        grid.mark_column(&long, '▼');
        assert!(lines(&draw(&mut grid, 60, 1))[0].contains("│ ▼ xx"));
    }

    #[test]
    fn marked_rows_and_placeholders_look_different() {
        let mut grid = grid(&["a"], &[&[Some("1")], &[Some("2")], &[None]]);
        grid.select_last_row();
        grid.replace_first_rows(0, vec![vec![None], vec![Some(String::new())]]);
        assert_eq!(grid.selected_row(), 4);
        grid.set_placeholder(0, 0, "<default>");
        grid.mark_row(0, RowMark::New);
        grid.mark_row(2, RowMark::Edited);
        grid.mark_row(3, RowMark::Deleted);
        let buffer = draw(&mut grid, 12, 6);
        assert_eq!(
            lines(&buffer),
            ["  a", "+ <default>", "", "~ 1", "- 2", "  NULL"]
        );
        let colors = [1, 3, 4].map(|y| (buffer[(0, y)].fg, buffer[(2, y)].fg));
        assert_eq!(
            colors,
            [Color::Green, Color::Yellow, Color::Red].map(|color| (color, color))
        );
    }

    #[test]
    fn current_row_is_filled_and_its_cell_differs() {
        let mut grid = numbers(3);
        grid.mark_row(1, RowMark::Edited);
        grid.select_cell(1, 1);
        let row_background = theme::current_row().bg.unwrap();
        let buffer = draw(&mut grid, 20, 4);
        for x in 0..20 {
            assert_eq!(buffer[(x, 2)].bg, row_background);
            assert_eq!(buffer[(x, 1)].bg, Color::Reset);
            // The selected cell, `square`, is filled with its reversed text color.
            let is_selected_cell = (6..12).contains(&x);
            let is_reversed = buffer[(x, 2)].modifier.contains(Modifier::REVERSED);
            assert_eq!(is_reversed, is_selected_cell);
        }

        let mut unfocused = Buffer::empty(Rect::new(0, 0, 20, 4));
        render(&mut grid, false, unfocused.area, &mut unfocused);
        assert_eq!(unfocused[(0, 2)].bg, Color::Reset);
    }

    #[test]
    fn several_rows_can_be_selected_in_both_directions() {
        let mut grid = numbers(9);
        let first_values = |grid: &GridState| -> Vec<String> {
            let rows = grid.selected_rows().iter();
            rows.flat_map(|row| row[0].clone()).collect()
        };
        assert_eq!(first_values(&grid), ["0"]);
        grid.select_cell(4, 0);
        grid.start_selecting_rows();
        grid.select_down();
        assert_eq!(first_values(&grid), ["4", "5"]);
        (0..3).for_each(|_| grid.select_up());
        assert_eq!(first_values(&grid), ["2", "3", "4"]);
        grid.stop_selecting_rows();
        assert_eq!(first_values(&grid), ["2"]);
    }

    #[test]
    fn empty_grids_can_be_moved_in_and_drawn() {
        for mut grid in [grid(&[], &[]), grid(&["a"], &[]), grid(&[], &[&[], &[]])] {
            grid.select_down();
            grid.select_right();
            grid.select_last_row();
            assert!(!grid.select_match("a", SearchStep::NextCell));
            grid.start_selecting_rows();
            for (width, height) in [(0, 0), (1, 1), (10, 5)] {
                draw(&mut grid, width, height);
            }
        }
    }
}
