use ratatui::buffer::CellWidth;
use unicode_segmentation::UnicodeSegmentation;

const ELLIPSIS: &str = "…";

pub struct Fitted {
    pub text: String,
    pub width: u16,
}

/// Puts a value on one line of at most `max_width` terminal cells. It reads only the part that
/// fits, so a value of any length is cheap.
pub fn fit(value: &str, max_width: u16) -> Fitted {
    let mut text = String::new();
    let mut width = 0;
    let mut end_before_ellipsis = (0, 0);
    for grapheme in value.graphemes(true) {
        let symbol = visible_symbol(grapheme);
        let symbol_width = symbol.cell_width();
        if width + symbol_width > max_width {
            let (length, width) = end_before_ellipsis;
            text.truncate(length);
            return with_ellipsis(text, width, max_width);
        }
        text.push_str(symbol);
        width += symbol_width;
        if width < max_width {
            end_before_ellipsis = (text.len(), width);
        }
    }
    Fitted { text, width }
}

fn with_ellipsis(mut text: String, width: u16, max_width: u16) -> Fitted {
    if max_width == 0 {
        return Fitted { text, width };
    }
    text.push_str(ELLIPSIS);
    Fitted {
        text,
        width: width + 1,
    }
}

/// What stands for a grapheme on the screen, where breaks and control characters do harm.
pub fn visible_symbol(grapheme: &str) -> &str {
    match grapheme {
        "\n" | "\r\n" | "\r" | "\u{2028}" | "\u{2029}" => "↵",
        "\t" => "⇥",
        other if other.contains(char::is_control) => "\u{fffd}",
        other => other,
    }
}

/// Such as `1 row` or `1,000 rows`.
pub fn row_count(count: u64) -> String {
    let unit = if count == 1 { "row" } else { "rows" };
    format!("{} {unit}", with_thousands_separators(count))
}

pub fn with_thousands_separators(count: u64) -> String {
    let digits = count.to_string();
    let mut text = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            text.push(',');
        }
        text.push(digit);
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fitted(value: &str, max_width: u16) -> (String, u16) {
        let Fitted { text, width } = fit(value, max_width);
        (text, width)
    }

    #[test]
    fn short_values_stay_whole() {
        assert_eq!(fitted("abc", 3), ("abc".into(), 3));
        assert_eq!(fitted("", 0), (String::new(), 0));
    }

    #[test]
    fn long_values_end_with_an_ellipsis() {
        assert_eq!(fitted("abcd", 3), ("ab…".into(), 3));
        assert_eq!(fitted("abcd", 1), ("…".into(), 1));
        assert_eq!(fitted("abcd", 0), (String::new(), 0));
    }

    #[test]
    fn wide_characters_are_never_split() {
        assert_eq!(fitted("日本語", 6), ("日本語".into(), 6));
        assert_eq!(fitted("日本語", 5), ("日本…".into(), 5));
        assert_eq!(fitted("日本語", 4), ("日…".into(), 3));
        assert_eq!(fitted("👩‍👩‍👧‍👦x", 3), ("👩‍👩‍👧‍👦x".into(), 3));
    }

    #[test]
    fn breaks_and_control_characters_become_symbols() {
        assert_eq!(fitted("a\r\nb\nc\td", 9), ("a↵b↵c⇥d".into(), 7));
        assert_eq!(fitted("\x1b[31m", 9), ("\u{fffd}[31m".into(), 5));
    }

    #[test]
    fn exact_counts_have_separators() {
        assert_eq!(with_thousands_separators(0), "0");
        assert_eq!(with_thousands_separators(999), "999");
        assert_eq!(with_thousands_separators(1_000_000), "1,000,000");
    }
}
