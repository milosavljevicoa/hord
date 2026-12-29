use ratatui::text::{Line, Span};

use super::theme;
use crate::app::Hint;

pub const GAP: &str = "   ";

/// The hints on one line of at most `width` terminal cells. The first ones matter most, so the
/// others give up their space, but the hint about the help stays.
pub fn line(hints: &[Hint], width: usize) -> Line<'static> {
    let (help, others): (Vec<_>, Vec<_>) = hints.iter().partition(|hint| hint.is_help);
    let Some(mut space) = width.checked_sub(joined(&help).width()) else {
        return Line::default();
    };
    let mut shown = Vec::new();
    for hint in others {
        let needs_gap = !shown.is_empty() || !help.is_empty();
        let gap = if needs_gap { GAP.len() } else { 0 };
        let Some(rest) = space.checked_sub(joined(&[hint]).width() + gap) else {
            break;
        };
        space = rest;
        shown.push(hint);
    }
    shown.extend(help);
    joined(&shown)
}

/// All hints, on as many lines as they need.
pub fn lines(hints: &[Hint], width: usize) -> Vec<Line<'static>> {
    let mut lines: Vec<Line> = Vec::new();
    for hint in hints {
        let hint = joined(&[hint]);
        match lines.last_mut() {
            Some(line) if line.width() + GAP.len() + hint.width() <= width => {
                line.push_span(GAP);
                line.extend(hint);
            }
            _ => lines.push(hint),
        }
    }
    lines
}

fn joined(hints: &[&Hint]) -> Line<'static> {
    let mut line = Line::default();
    for hint in hints {
        if !line.spans.is_empty() {
            line.push_span(GAP);
        }
        line.push_span(Span::styled(hint.keys.clone(), theme::accent()));
        line.push_span(Span::styled(format!(" {}", hint.text), theme::muted()));
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_narrow_line_drops_whole_hints_and_keeps_the_help() {
        let hint = |keys: &str, text, is_help| Hint {
            keys: keys.into(),
            text,
            is_help,
        };
        let hints = [
            hint("Enter", "open", false),
            hint("j/k", "move", false),
            hint("?", "help", true),
        ];
        let line = |hints: &[Hint], width| super::line(hints, width).to_string();
        let lines = |hints: &[Hint], width| -> Vec<String> {
            let lines = super::lines(hints, width);
            lines.iter().map(Line::to_string).collect()
        };
        let full = "Enter open   j/k move   ? help";
        assert_eq!(line(&hints, usize::MAX), full);
        assert_eq!(line(&hints, full.len()), full);
        assert_eq!(line(&hints, full.len() - 1), "Enter open   ? help");
        assert_eq!(line(&hints, 18), "? help");
        assert_eq!(line(&hints, 5), "");
        assert_eq!(line(&hints[..2], 21), "Enter open   j/k move");
        assert_eq!(line(&hints[..2], 20), "Enter open");
        assert_eq!(lines(&hints, 21), ["Enter open   j/k move", "? help"]);
        assert_eq!(lines(&hints, 5), ["Enter open", "j/k move", "? help"]);
    }
}
