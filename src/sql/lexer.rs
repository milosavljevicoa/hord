use super::keywords::is_keyword;

/// One lexical element of SQL, as byte offsets into the input. Whitespace gives no token.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SqlToken {
    pub start: usize,
    pub end: usize,
    pub kind: SqlTokenKind,
}

/// An unclosed string, quoted name or block comment reaches the end of the input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SqlTokenKind {
    Keyword,
    /// A name without quotes.
    Name,
    QuotedName {
        is_closed: bool,
    },
    /// Of any kind, also with dollar quotes.
    String {
        is_closed: bool,
    },
    Number,
    LineComment,
    BlockComment {
        is_closed: bool,
    },
    Operator,
    Semicolon,
    /// Any other character, such as a parenthesis or a dot.
    Punctuation,
}

impl SqlTokenKind {
    pub fn is_word(self) -> bool {
        matches!(self, Self::Keyword | Self::Name)
    }

    pub fn is_comment(self) -> bool {
        matches!(self, Self::LineComment | Self::BlockComment { .. })
    }
}

/// Never fails. It works on incomplete SQL, unlike the scanner of PostgreSQL.
pub fn tokenize(text: &str) -> Vec<SqlToken> {
    let mut tokens = Vec::new();
    let mut position = 0;
    let mut is_after_dot = false;
    while let Some(offset) = text[position..].find(|character| !is_whitespace(character)) {
        let start = position + offset;
        let (kind, length) = first_token(&text[start..]);
        position = start + length;
        let kind = match kind {
            // PostgreSQL accepts every keyword as a name there. After a space, the name is more
            // likely still missing, as in `select o. from orders o`.
            SqlTokenKind::Keyword if is_after_dot && offset == 0 => SqlTokenKind::Name,
            kind => kind,
        };
        is_after_dot = &text[start..position] == ".";
        tokens.push(SqlToken {
            start,
            end: position,
            kind,
        });
    }
    tokens
}

/// The text must not be empty.
fn first_token(text: &str) -> (SqlTokenKind, usize) {
    let mut characters = text.chars();
    let first = characters.next().unwrap_or_default();
    let second = characters.next();
    match first {
        ';' => (SqlTokenKind::Semicolon, 1),
        '\'' => {
            let (length, is_closed) = quoted_length(text, first);
            (SqlTokenKind::String { is_closed }, length)
        }
        '"' => {
            let (length, is_closed) = quoted_length(text, first);
            (SqlTokenKind::QuotedName { is_closed }, length)
        }
        '$' => match dollar_quoted_length(text) {
            Some((length, is_closed)) => (SqlTokenKind::String { is_closed }, length),
            None => (SqlTokenKind::Punctuation, 1),
        },
        '-' if second == Some('-') => {
            let length = text.find(['\n', '\r']).unwrap_or(text.len());
            (SqlTokenKind::LineComment, length)
        }
        '/' if second == Some('*') => block_comment(text),
        'e' | 'E' if second == Some('\'') => {
            let (length, is_closed) = escape_string_length(&text[1..]);
            (SqlTokenKind::String { is_closed }, 1 + length)
        }
        _ if is_word_start(first) => {
            let length = text
                .find(|character| !is_word_part(character))
                .unwrap_or(text.len());
            let kind = if is_keyword(&text[..length]) {
                SqlTokenKind::Keyword
            } else {
                SqlTokenKind::Name
            };
            (kind, length)
        }
        '.' if second == Some('.') => (SqlTokenKind::Punctuation, 2),
        '.' if second.is_some_and(|character| character.is_ascii_digit()) => {
            (SqlTokenKind::Number, number_length(text))
        }
        _ if first.is_ascii_digit() => (SqlTokenKind::Number, number_length(text)),
        _ if is_operator_part(first) => (SqlTokenKind::Operator, operator_length(text)),
        _ => (SqlTokenKind::Punctuation, first.len_utf8()),
    }
}

/// The length, and whether the closing quote is there.
fn quoted_length(text: &str, quote: char) -> (usize, bool) {
    let mut position = 1;
    while let Some(offset) = text[position..].find(quote) {
        position += offset + 1;
        let is_doubled = text[position..].starts_with(quote);
        if !is_doubled {
            return (position, true);
        }
        position += 1;
    }
    (text.len(), false)
}

/// Backslashes escape in `E''` strings, also in the parts that continue on a later line.
fn escape_string_length(text: &str) -> (usize, bool) {
    let mut position = 1;
    while let Some(offset) = text[position..].find(['\\', '\'']) {
        position += offset + 1;
        let rest = &text[position..];
        if text[..position].ends_with('\\') {
            position += rest.chars().next().map_or(0, char::len_utf8);
            continue;
        }
        let gap = rest.len() - rest.trim_start_matches(is_whitespace).len();
        let is_doubled_or_continued =
            (gap == 0 || rest[..gap].contains('\n')) && rest[gap..].starts_with('\'');
        if !is_doubled_or_continued {
            return (position, true);
        }
        position += gap + 1;
    }
    (text.len(), false)
}

fn number_length(text: &str) -> usize {
    let digits_length = |text: &str, is_digit: fn(&char) -> bool| {
        text.find(|character| !(is_digit(&character) || character == '_'))
            .unwrap_or(text.len())
    };
    let decimal_length = |text: &str| digits_length(text, char::is_ascii_digit);

    let prefix = text.get(..2).map(str::to_ascii_lowercase);
    if matches!(prefix.as_deref(), Some("0x" | "0o" | "0b")) {
        return 2 + digits_length(&text[2..], char::is_ascii_hexdigit);
    }
    let mut length = decimal_length(text);
    if text[length..].starts_with('.') && !text[length..].starts_with("..") {
        length += 1 + decimal_length(&text[length + 1..]);
    }
    if let Some(exponent) = text[length..].strip_prefix(['e', 'E']) {
        let unsigned = exponent.strip_prefix(['+', '-']).unwrap_or(exponent);
        if unsigned.starts_with(|character: char| character.is_ascii_digit()) {
            length = text.len() - unsigned.len() + decimal_length(unsigned);
        }
    }
    length
}

/// A comment can follow an operator without a space.
fn operator_length(text: &str) -> usize {
    let length = text
        .find(|character| !is_operator_part(character))
        .unwrap_or(text.len());
    let operator = &text[..length];
    let comment_starts = ["--", "/*"].into_iter();
    comment_starts
        .filter_map(|start| operator.find(start))
        .min()
        .unwrap_or(length)
}

/// `None` if the text only starts with a dollar sign, such as the parameter `$1`.
fn dollar_quoted_length(text: &str) -> Option<(usize, bool)> {
    let tag_length = text[1..].find(|character| !is_word_part(character) || character == '$')?;
    let tag = &text[1..=tag_length];
    let delimiter_length = tag_length + 2;
    let is_tag = tag.chars().next().is_none_or(is_word_start);
    if !is_tag || !text[1 + tag_length..].starts_with('$') {
        return None;
    }
    let (delimiter, body) = text.split_at(delimiter_length);
    Some(match body.find(delimiter) {
        Some(end) => (delimiter_length + end + delimiter_length, true),
        None => (text.len(), false),
    })
}

fn block_comment(text: &str) -> (SqlTokenKind, usize) {
    let mut depth = 0;
    let mut position = 0;
    while let Some(offset) = text[position..].find(['/', '*']) {
        position += offset;
        let rest = &text[position..];
        if rest.starts_with("/*") {
            depth += 1;
            position += 2;
        } else if rest.starts_with("*/") {
            depth -= 1;
            position += 2;
            if depth == 0 {
                return (SqlTokenKind::BlockComment { is_closed: true }, position);
            }
        } else {
            position += 1;
        }
    }
    (SqlTokenKind::BlockComment { is_closed: false }, text.len())
}

/// Other Unicode spaces are parts of names to PostgreSQL.
fn is_whitespace(character: char) -> bool {
    matches!(character, ' ' | '\t' | '\n' | '\r' | '\x0b' | '\x0c')
}

fn is_word_start(character: char) -> bool {
    character.is_ascii_alphabetic() || character == '_' || !character.is_ascii()
}

fn is_word_part(character: char) -> bool {
    is_word_start(character) || character.is_ascii_digit() || character == '$'
}

fn is_operator_part(character: char) -> bool {
    "+-*/<>=~!@#%^&|`?:".contains(character)
}

#[cfg(test)]
mod tests {
    use super::*;

    const STRING: SqlTokenKind = SqlTokenKind::String { is_closed: true };
    const UNCLOSED_STRING: SqlTokenKind = SqlTokenKind::String { is_closed: false };

    fn tokens(text: &str) -> Vec<(&str, SqlTokenKind)> {
        tokenize(text)
            .into_iter()
            .map(|token| (&text[token.start..token.end], token.kind))
            .collect()
    }

    fn only_kind(text: &str) -> SqlTokenKind {
        match tokens(text)[..] {
            [(token, kind)] if token == text => kind,
            ref other => panic!("expected one token for {text:?}, got {other:?}"),
        }
    }

    #[test]
    fn finds_every_kind() {
        use SqlTokenKind::*;
        assert_eq!(
            tokens("SELECT a, \"B\"::int>=1.5 -- x\n/* y */ || 'z';"),
            [
                ("SELECT", Keyword),
                ("a", Name),
                (",", Punctuation),
                ("\"B\"", QuotedName { is_closed: true }),
                ("::", Operator),
                ("int", Keyword),
                (">=", Operator),
                ("1.5", Number),
                ("-- x", LineComment),
                ("/* y */", BlockComment { is_closed: true }),
                ("||", Operator),
                ("'z'", STRING),
                (";", Semicolon),
            ]
        );
    }

    #[test]
    fn strings_of_every_kind_are_one_token() {
        for text in [
            "'it''s'",
            r"'a\'",
            r"E'it\'s'",
            r"e'it''s \' b'",
            "E'a'\n  'it\\'s'",
            "$$it's$$",
            "$tag$ $$ $other$ $tag$",
            "'日本🎉'",
        ] {
            assert_eq!(only_kind(text), STRING, "{text}");
        }
    }

    #[test]
    fn unclosed_text_reaches_the_end() {
        for text in ["'a; -- b\n", "'it''", r"E'a\'", "E'\\", "$x$ a $$", "'"] {
            assert_eq!(only_kind(text), UNCLOSED_STRING, "{text}");
        }
        assert_eq!(
            only_kind("\"a\"\" b"),
            SqlTokenKind::QuotedName { is_closed: false }
        );
        assert_eq!(
            only_kind("/* a /* b */ c"),
            SqlTokenKind::BlockComment { is_closed: false }
        );
        assert_eq!(
            only_kind("/* a /* b */ c */"),
            SqlTokenKind::BlockComment { is_closed: true }
        );
    }

    #[test]
    fn numbers_are_whole() {
        for text in ["1", "1_000", "1.", "1.5", ".5", "1e10", "1.5E-3", "0xFF"] {
            assert_eq!(only_kind(text), SqlTokenKind::Number, "{text}");
        }
        let texts = |text| -> Vec<_> { tokens(text).into_iter().map(|(text, _)| text).collect() };
        assert_eq!(texts("1..10"), ["1", "..", "10"]);
        assert_eq!(texts("1e"), ["1", "e"]);
        assert_eq!(texts("a1.b2"), ["a1", ".", "b2"]);
    }

    #[test]
    fn comments_end_operators() {
        assert_eq!(tokens("+-- a"), tokens("+ -- a"));
        assert_eq!(tokens("*/* a */"), tokens("* /* a */"));
    }

    #[test]
    fn keywords_after_a_dot_are_names() {
        assert_eq!(tokens("o.order")[2], ("order", SqlTokenKind::Name));
        assert_eq!(tokens("o. from")[2], ("from", SqlTokenKind::Keyword));
    }

    #[test]
    fn every_prefix_of_a_statement_is_covered() {
        let text = "select E'é\\n', $a$日$a$, \"q\"\"\" /* /* */ */ from t where x >= 1.5e-3 -- 🎉";
        for (end, _) in text.char_indices() {
            let mut position = 0;
            for token in tokenize(&text[..end]) {
                assert!(text[position..token.start].trim().is_empty());
                assert!(token.end > token.start);
                position = token.end;
            }
            assert!(text[position..end].trim().is_empty());
        }
    }
}
