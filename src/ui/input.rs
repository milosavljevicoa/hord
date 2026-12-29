use ratatui::buffer::CellWidth;
use ratatui::style::Stylize;
use ratatui::text::{Line, Span};
use unicode_segmentation::UnicodeSegmentation;

use super::text::fit;
use crate::app::TextInput;

/// The prefix and the text on one line. While the user types, the cursor is always visible.
pub fn line(prefix: &str, input: &TextInput, is_editing: bool, width: u16) -> Line<'static> {
    if !is_editing {
        let text = format!("{prefix}{}", input.text());
        return Line::from(fit(&text, width).text).yellow();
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
        Span::from(format!("{prefix}{visible}")),
        Span::from(under_cursor.to_owned()).reversed(),
        Span::from(rest.to_owned()),
    ])
    .yellow()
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
        assert_eq!(line.spans[1].content, "a");
    }
}
