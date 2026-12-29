use crate::app::Hint;

const GAP: &str = "   ";

/// The hints on one line of at most `width` terminal cells. The first ones matter most, so the
/// others give up their space, but the hint about the help stays.
pub fn line(hints: &[Hint], width: usize) -> String {
    let (help, others): (Vec<_>, Vec<_>) = hints.iter().partition(|hint| hint.is_help);
    let help: Vec<_> = help.into_iter().map(text_of).collect();
    let help = help.concat();
    let mut line = String::new();
    for hint in others {
        let text = text_of(hint);
        let gap = if line.is_empty() { "" } else { GAP };
        let space_for_help = if help.is_empty() {
            0
        } else {
            GAP.len() + help.len()
        };
        if line.len() + gap.len() + text.len() + space_for_help > width {
            break;
        }
        line += gap;
        line += &text;
    }
    let gap = if line.is_empty() || help.is_empty() {
        ""
    } else {
        GAP
    };
    if line.len() + gap.len() + help.len() <= width {
        line += gap;
        line += &help;
    }
    line
}

/// All hints, on as many lines as they need.
pub fn lines(hints: &[Hint], width: usize) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for text in hints.iter().map(text_of) {
        match lines.last_mut() {
            Some(line) if line.len() + GAP.len() + text.len() <= width => {
                *line += GAP;
                *line += &text;
            }
            _ => lines.push(text),
        }
    }
    lines
}

fn text_of(hint: &Hint) -> String {
    format!("{} {}", hint.keys, hint.text)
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
