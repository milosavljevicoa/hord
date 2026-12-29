//! JSON as text. Values are never parsed into data, because that can reorder keys, drop duplicates
//! and change large numbers.

use std::fmt;

const INDENT: &str = "  ";
const LITERALS: [&str; 3] = ["true", "false", "null"];

/// One lexical element, as byte offsets into the input. Whitespace gives no token.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JsonToken {
    pub start: usize,
    pub end: usize,
    pub kind: JsonTokenKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JsonTokenKind {
    /// A string with a colon after it.
    Key,
    /// An unclosed one ends at the end of its line.
    String,
    Number,
    /// `true`, `false` or `null`.
    Literal,
    /// A bracket, a brace, a colon or a comma.
    Punctuation,
    /// Text that can never be JSON, such as a word without quotes.
    Invalid,
}

/// Where the text stops being JSON. The line and the column (in characters) count from 1.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JsonError {
    pub line: usize,
    pub column: usize,
    pub message: String,
}

impl fmt::Display for JsonError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "line {}, column {}: {}",
            self.line, self.column, self.message
        )
    }
}

impl std::error::Error for JsonError {}

/// Indents by two spaces. It changes only whitespace.
pub fn format(text: &str) -> Result<String, JsonError> {
    let mut formatted = String::with_capacity(text.len());
    let mut depth = 0;
    let mut is_just_opened = false;
    check(text, |token| {
        let token = &text[token.start..token.end];
        let is_closing = matches!(token, "}" | "]");
        if is_closing {
            depth -= 1;
        }
        if is_just_opened != is_closing {
            start_line(&mut formatted, depth);
        }
        formatted.push_str(token);
        is_just_opened = matches!(token, "{" | "[");
        match token {
            "{" | "[" => depth += 1,
            "," => start_line(&mut formatted, depth),
            ":" => formatted.push(' '),
            _ => {}
        }
    })?;
    Ok(formatted)
}

pub fn validate(text: &str) -> Result<(), JsonError> {
    check(text, |_| {})
}

/// Works on incomplete JSON too. A line gives the same tokens alone as inside its text, except for
/// a key whose colon is on a later line.
pub fn tokenize(text: &str) -> Vec<JsonToken> {
    tokens(text).collect()
}

fn start_line(text: &mut String, depth: usize) {
    text.push('\n');
    text.extend(std::iter::repeat_n(INDENT, depth));
}

/// Hands over each token after it is known to be correct in its place.
fn check(text: &str, mut use_token: impl FnMut(JsonToken)) -> Result<(), JsonError> {
    let mut grammar = Grammar::default();
    for token in tokens(text) {
        grammar
            .accept(&text[token.start..token.end], token.kind)
            .map_err(|fault| error_at(text, token.start + fault.offset, fault.message))?;
        use_token(token);
    }
    match grammar.expected {
        Expected::Nothing => Ok(()),
        expected => Err(error_at(text, text.len(), expected.message())),
    }
}

fn error_at(text: &str, offset: usize, message: &str) -> JsonError {
    let before = &text[..offset];
    let line_start = before.rfind('\n').map_or(0, |index| index + 1);
    JsonError {
        line: before.matches('\n').count() + 1,
        column: before[line_start..].chars().count() + 1,
        message: message.to_owned(),
    }
}

fn tokens(text: &str) -> impl Iterator<Item = JsonToken> {
    let mut position = 0;
    std::iter::from_fn(move || {
        let start = position + text[position..].find(|character| !is_whitespace(character))?;
        let (kind, length) = first_token(&text[start..]);
        position = start + length;
        Some(JsonToken {
            start,
            end: position,
            kind,
        })
    })
}

fn is_whitespace(character: char) -> bool {
    matches!(character, ' ' | '\t' | '\n' | '\r')
}

/// The text must not be empty.
fn first_token(text: &str) -> (JsonTokenKind, usize) {
    let length_while = |is_part: fn(char) -> bool| {
        text.find(|character| !is_part(character))
            .unwrap_or(text.len())
    };
    match text.as_bytes()[0] {
        b'"' => {
            let length = string_length(text);
            let rest = text[length..].trim_start_matches(is_whitespace);
            if rest.starts_with(':') {
                (JsonTokenKind::Key, length)
            } else {
                (JsonTokenKind::String, length)
            }
        }
        b'{' | b'}' | b'[' | b']' | b':' | b',' => (JsonTokenKind::Punctuation, 1),
        b'-' | b'0'..=b'9' => {
            let is_part = |c: char| matches!(c, '0'..='9' | '-' | '+' | '.' | 'e' | 'E');
            (JsonTokenKind::Number, length_while(is_part))
        }
        _ => {
            let word_length = length_while(|character| character.is_alphanumeric());
            if LITERALS.contains(&&text[..word_length]) {
                return (JsonTokenKind::Literal, word_length);
            }
            let first_length = text.chars().next().map_or(0, char::len_utf8);
            (JsonTokenKind::Invalid, word_length.max(first_length))
        }
    }
}

fn string_length(text: &str) -> usize {
    let bytes = text.as_bytes();
    let mut index = 1;
    while let Some(byte) = bytes.get(index) {
        match byte {
            b'"' => return index + 1,
            b'\n' => return index,
            // An escaped line break still ends the line.
            b'\\' if matches!(bytes.get(index + 1), Some(b'"' | b'\\')) => index += 2,
            _ => index += 1,
        }
    }
    text.len()
}

/// Follows which token may come next. It uses no recursion, so deep nesting is safe.
#[derive(Default)]
struct Grammar {
    open: Vec<Container>,
    expected: Expected,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Container {
    Array,
    Object,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Expected {
    #[default]
    Value,
    ValueOrArrayEnd,
    Key,
    KeyOrObjectEnd,
    Colon,
    CommaOrArrayEnd,
    CommaOrObjectEnd,
    /// The value is complete.
    Nothing,
}

/// The offset counts from the start of the token.
struct Fault {
    offset: usize,
    message: &'static str,
}

impl Expected {
    fn message(self) -> &'static str {
        match self {
            Self::Value => "expected a value",
            Self::ValueOrArrayEnd => "expected a value or ]",
            Self::Key => "expected a key in double quotes",
            Self::KeyOrObjectEnd => "expected a key in double quotes or }",
            Self::Colon => "expected a colon",
            Self::CommaOrArrayEnd => "expected a comma or ]",
            Self::CommaOrObjectEnd => "expected a comma or }",
            Self::Nothing => "expected nothing after the value",
        }
    }
}

impl Grammar {
    fn accept(&mut self, token: &str, kind: JsonTokenKind) -> Result<(), Fault> {
        use Expected::*;
        self.expected = match (self.expected, token) {
            (ValueOrArrayEnd | CommaOrArrayEnd, "]") | (KeyOrObjectEnd | CommaOrObjectEnd, "}") => {
                self.open.pop();
                self.after_value()
            }
            (CommaOrArrayEnd, ",") => Value,
            (CommaOrObjectEnd, ",") => Key,
            (Colon, ":") => Value,
            (Key | KeyOrObjectEnd, _) if token.starts_with('"') => {
                check_string(token)?;
                Colon
            }
            (Value | ValueOrArrayEnd, "[") => {
                self.open.push(Container::Array);
                ValueOrArrayEnd
            }
            (Value | ValueOrArrayEnd, "{") => {
                self.open.push(Container::Object);
                KeyOrObjectEnd
            }
            (expected @ (Value | ValueOrArrayEnd), _) => {
                match kind {
                    JsonTokenKind::Key | JsonTokenKind::String => check_string(token)?,
                    JsonTokenKind::Number => check_number(token)?,
                    JsonTokenKind::Literal => {}
                    JsonTokenKind::Punctuation | JsonTokenKind::Invalid => {
                        return Err(Fault {
                            offset: 0,
                            message: expected.message(),
                        });
                    }
                }
                self.after_value()
            }
            (expected, _) => {
                return Err(Fault {
                    offset: 0,
                    message: expected.message(),
                });
            }
        };
        Ok(())
    }

    fn after_value(&self) -> Expected {
        match self.open.last() {
            None => Expected::Nothing,
            Some(Container::Array) => Expected::CommaOrArrayEnd,
            Some(Container::Object) => Expected::CommaOrObjectEnd,
        }
    }
}

fn check_string(token: &str) -> Result<(), Fault> {
    let bytes = token.as_bytes();
    let mut index = 1;
    while let Some(byte) = bytes.get(index) {
        let fault = |message| Fault {
            offset: index,
            message,
        };
        index += match byte {
            b'"' => return Ok(()),
            0..0x20 => return Err(fault("a control character in a string must be escaped")),
            b'\\' => match bytes.get(index + 1) {
                Some(b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't') => 2,
                Some(b'u') if has_four_hex_digits(&bytes[index + 2..]) => 6,
                Some(b'u') => return Err(fault("\\u needs four hexadecimal digits")),
                _ => return Err(fault("unknown escape in a string")),
            },
            _ => 1,
        };
    }
    Err(Fault {
        offset: 0,
        message: "the string has no closing quote",
    })
}

fn has_four_hex_digits(bytes: &[u8]) -> bool {
    bytes
        .get(..4)
        .is_some_and(|digits| digits.iter().all(u8::is_ascii_hexdigit))
}

fn check_number(token: &str) -> Result<(), Fault> {
    let unsigned = token.strip_prefix('-').unwrap_or(token);
    let (mantissa, exponent) = match unsigned.split_once(['e', 'E']) {
        Some((mantissa, exponent)) => (mantissa, Some(exponent)),
        None => (unsigned, None),
    };
    let (whole, fraction) = match mantissa.split_once('.') {
        Some((whole, fraction)) => (whole, Some(fraction)),
        None => (mantissa, None),
    };
    let is_digits = |text: &str| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    let is_correct = is_digits(whole)
        && (whole == "0" || !whole.starts_with('0'))
        && fraction.is_none_or(is_digits)
        && exponent
            .is_none_or(|digits| is_digits(digits.strip_prefix(['+', '-']).unwrap_or(digits)));
    if is_correct {
        return Ok(());
    }
    Err(Fault {
        offset: 0,
        message: "this is not a JSON number",
    })
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    #[test]
    fn formats_with_two_spaces_and_compact_empty_containers() {
        let formatted = format(r#" {"a":[1,{"b":[ ]},"x"],"c":{ },"d":null}"#).unwrap();
        let expected = r#"{
  "a": [
    1,
    {
      "b": []
    },
    "x"
  ],
  "c": {},
  "d": null
}"#;
        assert_eq!(formatted, expected);
        assert_eq!(format(&formatted).as_deref(), Ok(expected));
        assert_eq!(format(" 1.50 ").as_deref(), Ok("1.50"));
    }

    #[test]
    fn formatting_keeps_key_order_duplicates_and_digits() {
        let text =
            r#"{"z":123456789012345678901234567890.1234567890,"a":1e-7,"z":-0.0,"a":1E+400}"#;
        let formatted = format(text).unwrap();
        let expected = "{\n  \"z\": 123456789012345678901234567890.1234567890,\n  \"a\": 1e-7,\n  \
                        \"z\": -0.0,\n  \"a\": 1E+400\n}";
        assert_eq!(formatted, expected);
    }

    #[test]
    fn formatting_never_changes_strings() {
        let text = r#"["a  b, {c: [d]}","\"\\\u00e9\/","日本語 🎉"]"#;
        let formatted = format(text).unwrap();
        let expected = "[\n  \"a  b, {c: [d]}\",\n  \"\\\"\\\\\\u00e9\\/\",\n  \"日本語 🎉\"\n]";
        assert_eq!(formatted, expected);
    }

    #[test]
    fn errors_name_the_place_and_what_is_wrong() {
        let cases = [
            ("", 1, 1, "expected a value"),
            ("{\n  \"é\": ,\n}", 2, 8, "expected a value"),
            ("{\"a\": 1,}", 1, 9, "expected a key in double quotes"),
            ("{a: 1}", 1, 2, "expected a key in double quotes or }"),
            ("{\"a\" 1}", 1, 6, "expected a colon"),
            ("[1 2]", 1, 4, "expected a comma or ]"),
            ("[1,]", 1, 4, "expected a value"),
            ("[1}", 1, 3, "expected a comma or ]"),
            ("{\"a\":1]", 1, 7, "expected a comma or }"),
            ("[\"a\":1]", 1, 5, "expected a comma or ]"),
            ("[", 1, 2, "expected a value or ]"),
            ("1 2", 1, 3, "expected nothing after the value"),
            ("[01]", 1, 2, "this is not a JSON number"),
            ("-", 1, 1, "this is not a JSON number"),
            ("1.", 1, 1, "this is not a JSON number"),
            ("1e", 1, 1, "this is not a JSON number"),
            ("True", 1, 1, "expected a value"),
            ("\"open", 1, 1, "the string has no closing quote"),
            ("\"a\nb\"", 1, 1, "the string has no closing quote"),
            ("\"a\\x\"", 1, 3, "unknown escape in a string"),
            ("\"\\u12g4\"", 1, 2, "\\u needs four hexadecimal digits"),
            ("\"\\u12", 1, 2, "\\u needs four hexadecimal digits"),
            (
                "\"é\t\"",
                1,
                3,
                "a control character in a string must be escaped",
            ),
        ];
        for (text, line, column, message) in cases {
            let expected = JsonError {
                line,
                column,
                message: message.into(),
            };
            assert_eq!(validate(text), Err(expected.clone()), "{text}");
            assert_eq!(format(text), Err(expected), "{text}");
        }
    }

    #[test]
    fn tokens_have_kinds_even_in_incomplete_json() {
        use JsonTokenKind::*;
        let text = "{\"a\" : [-1.5, tru, null, \"é\\\"\", %\n \"open\\";
        let found: Vec<_> = tokenize(text)
            .into_iter()
            .filter(|token| token.kind != Punctuation)
            .map(|token| (token.kind, &text[token.start..token.end]))
            .collect();
        let expected = [
            (Key, "\"a\""),
            (Number, "-1.5"),
            (Invalid, "tru"),
            (Literal, "null"),
            (String, "\"é\\\"\""),
            (Invalid, "%"),
            (String, "\"open\\"),
        ];
        assert_eq!(found, expected);
    }

    #[test]
    fn deep_nesting_is_safe() {
        let depth = 2_000;
        let text = "[".repeat(depth) + &"]".repeat(depth);
        assert_eq!(validate(&text), Ok(()));
        assert_eq!(format(&text).unwrap().lines().count(), 2 * depth - 1);
    }

    /// Generous, because this also runs in debug builds on busy machines.
    #[test]
    fn five_megabytes_format_quickly() {
        let entry =
            r#"{"id":12345678901234567890,"name":"Name \"x\" 日本","tags":["a","b"],"ok":true}"#;
        let count = 5 * 1024 * 1024 / entry.len() + 1;
        let text = format!("[{}]", vec![entry; count].join(","));
        let start = Instant::now();
        let formatted = format(&text).unwrap();
        let elapsed = start.elapsed();
        println!("formatted {} bytes in {elapsed:?}", text.len());
        assert_eq!(formatted.lines().count(), count * 9 + 2);
        assert!(elapsed < Duration::from_secs(3), "{elapsed:?}");
    }
}
