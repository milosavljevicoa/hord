use ratatui::buffer::CellWidth;
use ratatui::style::Stylize;
use ratatui::text::{Line, Span};
use unicode_segmentation::UnicodeSegmentation;

use super::text::fit;
use super::theme;
use crate::app::{Search, SearchState, TextInput};

/// The prefix and the text on one line. While the user types, the cursor is always visible.
pub fn line(prefix: &str, input: &TextInput, is_editing: bool, width: u16) -> Line<'static> {
    if !is_editing {
        let text = fit(&format!("{prefix}{}", input.text()), width).text;
        let (prefix, text) = text.split_at_checked(prefix.len()).unwrap_or((&text, ""));
        return Line::from(vec![
            Span::styled(prefix.to_owned(), theme::accent()),
            Span::from(text.to_owned()),
        ]);
    }
    let (before, after) = input.around_cursor();
    let under_cursor = after.graphemes(true).next().unwrap_or(" ");
    let rest = after.get(under_cursor.len()..).unwrap_or_default();
    let mut space = width.saturating_sub(prefix.cell_width() + under_cursor.cell_width());
    let visible_length: usize = before
        .graphemes(true)
        .rev()
        .map_while(|grapheme| {
            space = space.checked_sub(grapheme.cell_width())?;
            Some(grapheme.len())
        })
        .sum();
    let visible = &before[before.len() - visible_length..];
    Line::from(vec![
        Span::styled(prefix.to_owned(), theme::accent().bold()),
        Span::from(visible.to_owned()),
        Span::from(under_cursor.to_owned()).reversed(),
        Span::from(rest.to_owned()),
    ])
}

/// Stands in the border below what the user searches.
pub fn search_line(search: &Search, width: u16) -> Line<'static> {
    let is_typing = search.state == SearchState::Typing;
    let mut line = line(" /", &search.input, is_typing, width);
    line.push_span(" ");
    line
}

#[cfg(test)]
mod tests {
    use crossterm::event::{KeyCode, KeyEvent};

    use super::*;

    #[test]
    fn the_cursor_stays_visible_in_a_long_text() {
        let mut input = TextInput::new("abc日本");
        assert_eq!(line("/", &input, true, 20).to_string(), "/abc日本 ");
        assert_eq!(line("/", &input, true, 6).to_string(), "/日本 ");
        assert_eq!(line("/", &input, false, 6).to_string(), "/abc…");
        input.handle_key(KeyEvent::from(KeyCode::Home));
        let line = line("/", &input, true, 6);
        assert_eq!(line.spans[2].content, "a");
    }
}
