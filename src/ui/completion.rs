use ratatui::Frame;
use ratatui::buffer::{Buffer, CellWidth};
use ratatui::layout::{Position, Rect};
use ratatui::style::Stylize;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};

use super::text::fit;
use super::theme;
use crate::app::{CompletionPopup, Suggestion, SuggestionKind};

const MAX_ROWS: usize = 10;
const MAX_NAME_WIDTH: u16 = 50;
/// Of the longest name of a kind.
const KIND_WIDTH: u16 = 7;
const BORDERS: u16 = 2;
/// The borders and one suggestion.
const MIN_HEIGHT: u16 = 3;

pub fn render(popup: &mut CompletionPopup, cursor: Position, frame: &mut Frame, area: Rect) {
    let name_width = popup
        .suggestions
        .iter()
        .map(|suggestion| fit(&suggestion.text, MAX_NAME_WIDTH).width)
        .max()
        .unwrap_or(0);
    let width = name_width + 1 + KIND_WIDTH + BORDERS;
    let row_count = popup.suggestions.len().min(MAX_ROWS) as u16;
    let area = place(cursor, width, row_count + BORDERS, area);
    if area.height < MIN_HEIGHT {
        return;
    }
    let block = theme::block(true);
    let rows_area = block.inner(area);
    popup
        .view
        .show(rows_area, popup.selected, popup.suggestions.len());
    let lines: Vec<_> = popup
        .suggestions
        .iter()
        .enumerate()
        .skip(popup.view.offset)
        .take(rows_area.height.into())
        .map(|(index, suggestion)| {
            let line = line(suggestion, name_width);
            if index == popup.selected {
                line.style(theme::selected(true))
            } else {
                line
            }
        })
        .collect();
    blank_wide_characters_reaching_into(area, frame.buffer_mut());
    frame.render_widget(Clear, area);
    frame.render_widget(Paragraph::new(lines).block(block), area);
}

/// The terminal draws the second half of such a character over the left border.
fn blank_wide_characters_reaching_into(area: Rect, buffer: &mut Buffer) {
    let Some(x) = area.left().checked_sub(1) else {
        return;
    };
    for y in area.top()..area.bottom() {
        if let Some(cell) = buffer.cell_mut((x, y))
            && cell.symbol().cell_width() > 1
        {
            cell.set_symbol(" ");
        }
    }
}

fn line(suggestion: &Suggestion, name_width: u16) -> Line<'static> {
    let name = fit(&suggestion.text, name_width);
    let gap = " ".repeat((name_width - name.width + 1).into());
    let kind = match suggestion.kind {
        SuggestionKind::Keyword => "keyword",
        SuggestionKind::Schema => "schema",
        SuggestionKind::Table => "table",
        SuggestionKind::Column => "column",
    };
    let kind = format!("{kind:<width$}", width = KIND_WIDTH.into());
    Line::from(vec![Span::from(name.text + &gap), Span::from(kind).dim()])
}

/// Below the cursor if there is room, or else on the side with more room. Never on its line.
fn place(cursor: Position, width: u16, height: u16, area: Rect) -> Rect {
    let room_above = cursor.y.saturating_sub(area.top());
    let room_below = area.bottom().saturating_sub(cursor.y.saturating_add(1));
    let is_below = room_below >= height.min(room_above);
    let height = height.min(if is_below { room_below } else { room_above });
    let width = width.min(area.width);
    let x = cursor.x.min(area.right().saturating_sub(width));
    let y = if is_below {
        cursor.y.saturating_add(1)
    } else {
        cursor.y.saturating_sub(height)
    };
    Rect::new(x, y, width, height).intersection(area)
}

#[cfg(test)]
mod tests {
    use super::*;

    const AREA: Rect = Rect::new(0, 0, 80, 24);

    #[test]
    fn popup_stays_on_the_screen_and_off_the_cursor_line() {
        let at = |x, y| place(Position::new(x, y), 30, 12, AREA);
        assert_eq!(at(5, 3), Rect::new(5, 4, 30, 12));
        assert_eq!(at(79, 3), Rect::new(50, 4, 30, 12), "right edge");
        assert_eq!(at(5, 22), Rect::new(5, 10, 30, 12), "bottom edge");
        assert_eq!(at(79, 23), Rect::new(50, 11, 30, 12), "corner");
    }

    #[test]
    fn wide_characters_do_not_cover_the_left_border() {
        let mut buffer = Buffer::with_lines(["日本語", "a日本 "]);
        blank_wide_characters_reaching_into(Rect::new(3, 0, 2, 2), &mut buffer);
        let symbols = |y| [0, 1, 2, 3, 4].map(|x| buffer[(x, y)].symbol().trim().to_owned());
        assert_eq!(symbols(0), ["日", "", "", "", "語"]);
        assert_eq!(symbols(1), ["a", "日", "", "本", ""]);
    }

    #[test]
    fn popup_shrinks_to_the_larger_side_of_a_low_screen() {
        let low = Rect::new(0, 0, 20, 9);
        let at = |y| place(Position::new(0, y), 30, 12, low);
        assert_eq!(at(2), Rect::new(0, 3, 20, 6));
        assert_eq!(at(6), Rect::new(0, 0, 20, 6));
    }
}
