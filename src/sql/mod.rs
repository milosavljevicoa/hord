mod changes;
mod completion;
mod filter;
mod keywords;
pub mod lexer;
pub mod safety;
mod split;
mod statement;

pub use changes::{ChangeScript, ColumnValue, RowChange};
pub use completion::{CompletionPoint, TableMention, completion_point};
pub use filter::Filter;
pub use keywords::keywords;
pub use split::{StatementSpan, split_statements, statement_at};
pub use statement::{StatementFacts, TransactionControl, inspect};

/// Always adds quotes, so that reserved words, capitals and spaces need no special case.
pub fn quote_identifier(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// For SQL that people read and edit. Follows `quote_ident` of PostgreSQL.
pub fn quote_identifier_if_needed(name: &str) -> String {
    let is_plain = name.starts_with(|first: char| first.is_ascii_lowercase() || first == '_')
        && name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_');
    if is_plain && !keywords::is_restricted_keyword(name) {
        name.to_owned()
    } else {
        quote_identifier(name)
    }
}

/// Correct for either value of `standard_conforming_strings`.
pub fn quote_literal(text: &str) -> String {
    let quoted = text.replace('\'', "''");
    if quoted.contains('\\') {
        format!("E'{}'", quoted.replace('\\', "\\\\"))
    } else {
        format!("'{quoted}'")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifiers_are_quoted() {
        assert_eq!(quote_identifier("Odd Name"), r#""Odd Name""#);
        assert_eq!(quote_identifier(r#"a"b"#), r#""a""b""#);
        assert_eq!(quote_identifier(r"a\b'c"), r#""a\b'c""#);
    }

    #[test]
    fn only_names_that_need_quotes_get_them() {
        for name in ["orders", "_a1", "name", "status"] {
            assert_eq!(quote_identifier_if_needed(name), name);
        }
        for name in ["Odd Name", "Id", "1a", "order", "é", "", r#"a"b"#] {
            assert_eq!(quote_identifier_if_needed(name), quote_identifier(name));
        }
    }

    #[test]
    fn literals_are_quoted() {
        assert_eq!(quote_literal("plain"), "'plain'");
        assert_eq!(quote_literal("it's"), "'it''s'");
        assert_eq!(quote_literal(r"it's a\b"), r"E'it''s a\\b'");
    }
}
