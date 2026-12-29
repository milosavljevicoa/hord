use std::ops::{Range, RangeInclusive};

use edtui::{EditorMode, EditorTheme, EditorView, Highlight, Index2};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::Block;

use super::text::fit;
use super::{theme, viewer};
use crate::app::Editor;
use crate::json;
use crate::sql::lexer::{SqlTokenKind, tokenize};

const TAB_WIDTH: u16 = 4;

/// Decides the colors of a text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Language {
    Sql,
    Json,
    Plain,
}

/// Where the border shows the Vim mode and the search pattern.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModePosition {
    /// For an editor whose bottom border can hold the title of the panel below.
    TopRight,
    BottomLeft,
}

pub fn render(
    editor: &mut Editor,
    language: Language,
    mode_position: ModePosition,
    is_focused: bool,
    block: Block,
    frame: &mut Frame,
    area: Rect,
) {
    let block = with_mode(block, editor, mode_position, area.width / 2);
    let text_area = block.inner(area);
    frame.render_widget(block, area);
    // `edtui` never returns when a line holds a character that is wider than the area.
    if text_area.width < TAB_WIDTH {
        return;
    }
    // `edtui` always shows the cursor, so no other rows can be on the screen.
    let (row, height) = (editor.state.cursor.row, usize::from(text_area.height));
    let rows = row.saturating_sub(height)..=row + height;
    let max_columns = height * usize::from(text_area.width);
    let text = editor.text();
    let highlights = highlights(&text, &styled_parts(&text, language), rows, max_columns);
    editor.state.set_highlights(highlights);
    let cursor = if is_focused {
        theme::cursor()
    } else {
        Style::new()
    };
    let theme = EditorTheme::default()
        .base(Style::new())
        .cursor_style(cursor)
        .selection_style(theme::selected_range())
        .hide_status_line();
    let view = EditorView::new(&mut editor.state)
        .tab_width(TAB_WIDTH.into())
        .theme(theme);
    frame.render_widget(view, text_area);
}

/// The mode is next to the corner, so it does not move while the user types a pattern.
fn with_mode<'a>(
    block: Block<'a>,
    editor: &Editor,
    position: ModePosition,
    max_pattern_width: u16,
) -> Block<'a> {
    let mode = format!(" {} ", mode_name(editor.mode())).bold();
    let pattern = (editor.mode() == EditorMode::Search).then(|| editor.state.search_pattern());
    let fit_pattern = |text: String| Span::from(fit(&text, max_pattern_width).text);
    match position {
        ModePosition::TopRight => {
            let pattern = pattern.map(|pattern| fit_pattern(format!(" /{pattern}")));
            let line: Line = pattern.into_iter().chain([mode]).collect();
            block.title_top(line.right_aligned())
        }
        ModePosition::BottomLeft => {
            let pattern = pattern.map(|pattern| fit_pattern(format!("/{pattern} ")));
            let line: Line = [mode].into_iter().chain(pattern).collect();
            block.title_bottom(line)
        }
    }
}

/// The parts of the text that have a color, in order.
fn styled_parts(text: &str, language: Language) -> Vec<(Range<usize>, Style)> {
    match language {
        Language::Sql => tokenize(text)
            .into_iter()
            .filter_map(|token| Some((token.start..token.end, style_of(token.kind)?)))
            .collect(),
        Language::Json => json::tokenize(text)
            .into_iter()
            .map(|token| (token.start..token.end, viewer::style_of(token.kind)))
            .collect(),
        Language::Plain => Vec::new(),
    }
}

/// Colors only what can be on the screen, because `edtui` compares every character with every
/// highlight.
fn highlights(
    text: &str,
    parts: &[(Range<usize>, Style)],
    rows: RangeInclusive<usize>,
    max_columns: usize,
) -> Vec<Highlight> {
    let mut highlights = Vec::new();
    let mut line_start = 0;
    for (row, line) in text.split('\n').enumerate().take(rows.end() + 1) {
        let line_end = line_start + line.len();
        let first_part = parts.partition_point(|(range, _)| range.end <= line_start);
        let line_parts = parts[first_part..]
            .iter()
            .take_while(|(range, _)| rows.contains(&row) && range.start < line_end);
        let mut column = 0;
        let mut position = line_start;
        for (range, style) in line_parts {
            let start = range.start.max(line_start);
            let end = range.end.min(line_end);
            column += text[position..start].chars().count();
            let next_column = column + text[start..end].chars().count();
            if column >= max_columns {
                break;
            }
            if let Some(last_column) = next_column.checked_sub(1) {
                let (first, last) = (Index2::new(row, column), Index2::new(row, last_column));
                highlights.push(Highlight::new(first, last, *style));
            }
            column = next_column;
            position = end;
        }
        line_start = line_end + 1;
    }
    highlights
}

fn style_of(kind: SqlTokenKind) -> Option<Style> {
    let style = Style::new();
    match kind {
        SqlTokenKind::Keyword => Some(style.fg(Color::Magenta)),
        SqlTokenKind::QuotedName { .. } => Some(style.fg(Color::Cyan)),
        SqlTokenKind::String { .. } => Some(style.fg(Color::Green)),
        SqlTokenKind::Number => Some(style.fg(Color::Yellow)),
        SqlTokenKind::LineComment | SqlTokenKind::BlockComment { .. } => Some(style.dim()),
        SqlTokenKind::Name
        | SqlTokenKind::Operator
        | SqlTokenKind::Semicolon
        | SqlTokenKind::Punctuation => None,
    }
}

fn mode_name(mode: EditorMode) -> &'static str {
    match mode {
        EditorMode::Normal => "NORMAL",
        EditorMode::Insert => "INSERT",
        EditorMode::Visual => "VISUAL",
        EditorMode::Search => "SEARCH",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn highlights(text: &str, rows: RangeInclusive<usize>, max_columns: usize) -> Vec<Highlight> {
        super::highlights(text, &styled_parts(text, Language::Sql), rows, max_columns)
    }

    /// The colored parts of the text.
    fn colored(text: &str, rows: RangeInclusive<usize>) -> Vec<(String, Style)> {
        let lines: Vec<Vec<char>> = text
            .split('\n')
            .map(|line| line.chars().collect())
            .collect();
        highlights(text, rows, 1000)
            .into_iter()
            .map(|highlight| {
                assert_eq!(highlight.start.row, highlight.end.row);
                let columns = highlight.start.col..=highlight.end.col;
                let part = lines[highlight.start.row][columns].iter().collect();
                (part, highlight.style)
            })
            .collect()
    }

    fn parts(text: &str, rows: RangeInclusive<usize>) -> Vec<String> {
        colored(text, rows)
            .into_iter()
            .map(|(part, _)| part)
            .collect()
    }

    #[test]
    fn each_kind_has_its_color() {
        let text = "select \"A\" + 1, 'x' -- c";
        let style = Style::new();
        let expected = [
            ("select", style.fg(Color::Magenta)),
            ("\"A\"", style.fg(Color::Cyan)),
            ("1", style.fg(Color::Yellow)),
            ("'x'", style.fg(Color::Green)),
            ("-- c", style.dim()),
        ];
        assert_eq!(
            colored(text, 0..=0),
            expected.map(|(part, style)| (part.to_owned(), style))
        );
    }

    #[test]
    fn columns_count_characters_after_wide_ones() {
        assert_eq!(
            parts("a, '日本🎉' as é, 12 from t", 0..=0),
            ["'日本🎉'", "as", "12", "from"]
        );
    }

    #[test]
    fn unclosed_text_is_colored_on_every_line_to_the_end() {
        assert_eq!(
            parts("select 'a\n\n  select 1", 0..=9),
            ["select", "'a", "  select 1"]
        );
        assert_eq!(parts("/* a\nb */ select", 1..=1), ["b */", "select"]);
    }

    #[test]
    fn only_the_asked_rows_and_columns_are_colored() {
        assert_eq!(parts("1\n2\n3\n4", 1..=2), ["2", "3"]);
        assert_eq!(highlights("1 2 3 4", 0..=0, 3).len(), 2);
    }
}
