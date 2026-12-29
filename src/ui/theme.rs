//! The look of the app. Only the 16 colors of the terminal are used, so it follows the user's
//! theme. The one exception is `current_row`, because none of the 16 is a soft background. Bright ones are avoided, because some themes use those for greys, and muted text is dim
//! instead of grey for the same reason.

use ratatui::buffer::Buffer;
use ratatui::layout::{Margin, Rect};
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType};

const ACCENT: Color = Color::Cyan;
/// Of rounded boxes, also where they share a line.
const BORDER_SYMBOLS: [&str; 11] = ["─", "│", "╭", "╮", "╰", "╯", "├", "┤", "┬", "┴", "┼"];

pub fn accent() -> Style {
    Style::new().fg(ACCENT)
}

pub fn muted() -> Style {
    Style::new().dim()
}

/// The selected item of a list. Only the focused panel shows a filled one.
pub fn selected(is_focused: bool) -> Style {
    if is_focused {
        accent().bold().reversed()
    } else {
        accent().bold()
    }
}

/// The row of the selected cell. It sets the text color too, so that text is readable in light and
/// dark themes.
pub fn current_row() -> Style {
    Style::new().bg(Color::Indexed(237)).fg(Color::Indexed(252))
}

/// Text or rows that the user selected to copy or run.
pub fn selected_range() -> Style {
    Style::new().bg(ACCENT).fg(Color::Black)
}

/// A match of the search. The one that the user is at looks like a selected range instead.
pub fn search_match() -> Style {
    Style::new().bg(Color::Yellow).fg(Color::Black)
}

/// Stands out from the text and from a selected range.
pub fn cursor() -> Style {
    Style::new().fg(Color::Reset).bg(Color::Reset).reversed()
}

pub fn title(text: impl Into<String>, is_focused: bool) -> Line<'static> {
    let style = if is_focused { accent() } else { Style::new() };
    Line::from(Span::styled(text.into(), style.bold()))
}

/// Its titles do not take the style of the border.
pub fn block(is_focused: bool) -> Block<'static> {
    Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(if is_focused { accent() } else { muted() })
        .title_style(Style::reset())
}

/// Gives the border of a drawn box the color of the focus, and leaves its titles alone.
pub fn highlight_border(area: Rect, buffer: &mut Buffer) {
    let inner = area.inner(Margin::new(1, 1));
    for position in area
        .positions()
        .filter(|position| !inner.contains(*position))
    {
        let cell = &mut buffer[position];
        if BORDER_SYMBOLS.contains(&cell.symbol()) {
            cell.set_style(Style::reset().patch(accent()));
        }
    }
}
