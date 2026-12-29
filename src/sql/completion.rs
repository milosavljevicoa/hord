use std::ops::Range;

use super::keywords::is_restricted_keyword;
use super::lexer::{SqlToken, SqlTokenKind, tokenize};
use super::split::split_statements;

/// What the SQL around the cursor says about the word that the user types there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletionPoint {
    /// The text that a suggestion replaces, as byte offsets. Empty between two words.
    pub word: Range<usize>,
    /// The part of the word in front of the cursor, without quotes.
    pub typed: String,
    /// The names in front of the word, such as `schema` and `table` in `schema.table.`.
    pub qualifier: Vec<String>,
    /// Whether a table comes here, such as after `FROM`.
    pub expects_table: bool,
    /// The tables of the statement, also those after the cursor.
    pub tables: Vec<TableMention>,
}

/// A table as a statement names it. Unquoted names are in lower case, as in PostgreSQL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableMention {
    pub schema: Option<String>,
    pub name: String,
    pub alias: Option<String>,
}

/// `None` where no name or keyword can stand: in strings, comments and numbers.
pub fn completion_point(text: &str, offset: usize) -> Option<CompletionPoint> {
    let tokens = tokenize(text);
    let before_cursor = tokens
        .iter()
        .find(|token| token.start < offset && offset <= token.end);
    let word = match before_cursor {
        Some(token) => word_at(text, *token, offset)?,
        None => offset..offset,
    };
    let typed = match text[word.start..offset].strip_prefix('"') {
        Some(quoted) if offset < word.end || !is_closed_name(before_cursor) => unescape(quoted),
        Some(quoted) => unescape(quoted.strip_suffix('"').unwrap_or(quoted)),
        None => text[word.start..offset].to_owned(),
    };

    // An unclosed quote in the word would hide the rest of the statement.
    let rest = format!("{} {}", &text[..word.start], &text[word.end..]);
    let statement = statement_around(&rest, word.start);
    let words = Words::new(&rest[statement.clone()]);
    let cursor = word.start - statement.start;
    let mut head = &words.tokens[..words.tokens.partition_point(|token| token.end <= cursor)];
    let mut qualifier = Vec::new();
    while let [before @ .., dot] = head
        && words.text(*dot) == "."
    {
        let (name, before) = before.split_last()?;
        qualifier.insert(0, words.name(*name)?);
        head = before;
    }
    Some(CompletionPoint {
        word,
        typed,
        qualifier,
        expects_table: words.expects_table_after(head),
        tables: words.table_mentions(),
    })
}

fn word_at(text: &str, token: SqlToken, offset: usize) -> Option<Range<usize>> {
    let is_inside = offset < token.end;
    match token.kind {
        SqlTokenKind::Keyword | SqlTokenKind::Name => Some(token.start..token.end),
        // The closing quote may belong to a later name, so the text up to it must stay.
        SqlTokenKind::QuotedName { .. } if is_inside => {
            let closing_quote = usize::from(text[offset..].starts_with('"'));
            Some(token.start..offset + closing_quote)
        }
        SqlTokenKind::QuotedName { .. } => Some(token.start..offset),
        SqlTokenKind::Number | SqlTokenKind::LineComment => None,
        SqlTokenKind::String { is_closed } | SqlTokenKind::BlockComment { is_closed }
            if is_inside || !is_closed =>
        {
            None
        }
        _ => Some(offset..offset),
    }
}

fn is_closed_name(token: Option<&SqlToken>) -> bool {
    token.is_some_and(|token| token.kind == SqlTokenKind::QuotedName { is_closed: true })
}

/// Empty if the offset is not in a statement, for example after a semicolon.
fn statement_around(text: &str, offset: usize) -> Range<usize> {
    split_statements(text)
        .into_iter()
        .rfind(|statement| statement.start <= offset)
        .filter(|statement| {
            let gap = text.get(statement.end..offset).unwrap_or_default();
            tokenize(gap)
                .iter()
                .all(|token| token.kind != SqlTokenKind::Semicolon)
        })
        .map_or(offset..offset, |statement| {
            statement.start..statement.end.max(offset)
        })
}

/// The tokens of one statement that matter for finding tables.
struct Words<'a> {
    statement: &'a str,
    tokens: Vec<SqlToken>,
}

impl<'a> Words<'a> {
    fn new(statement: &'a str) -> Self {
        let mut tokens = tokenize(statement);
        tokens.retain(|token| {
            let text = &statement[token.start..token.end];
            // They can stand between `FROM` and the table.
            let is_filler = token.kind == SqlTokenKind::Keyword
                && ["only", "lateral"]
                    .iter()
                    .any(|word| text.eq_ignore_ascii_case(word));
            !token.kind.is_comment() && !is_filler
        });
        Self { statement, tokens }
    }

    fn text(&self, token: SqlToken) -> &'a str {
        &self.statement[token.start..token.end]
    }

    /// The name as PostgreSQL stores it.
    fn name(&self, token: SqlToken) -> Option<String> {
        let text = self.text(token);
        match token.kind {
            SqlTokenKind::Keyword | SqlTokenKind::Name => Some(text.to_ascii_lowercase()),
            SqlTokenKind::QuotedName { is_closed: true } => {
                Some(unescape(&text[1..text.len() - 1]))
            }
            _ => None,
        }
    }

    /// `None` for keywords that begin another part of the statement.
    fn table_part(&self, token: SqlToken) -> Option<String> {
        let is_name = token.kind != SqlTokenKind::Keyword
            || !(is_restricted_keyword(self.text(token))
                || self.text(token).eq_ignore_ascii_case("set"));
        is_name.then(|| self.name(token)).flatten()
    }

    fn expects_table_after(&self, tokens: &[SqlToken]) -> bool {
        let mut clauses = Clauses::default();
        for token in tokens {
            clauses.follow(token.kind, self.text(*token));
        }
        clauses.expects_table
    }

    fn table_mentions(&self) -> Vec<TableMention> {
        let mut clauses = Clauses::default();
        let mut mentions = Vec::new();
        for (index, token) in self.tokens.iter().enumerate() {
            clauses.follow(token.kind, self.text(*token));
            if clauses.expects_table {
                mentions.extend(self.table_mention(&self.tokens[index + 1..]));
            }
        }
        mentions
    }

    fn table_mention(&self, tokens: &[SqlToken]) -> Option<TableMention> {
        let mut rest = tokens.iter().copied().peekable();
        let mut schema = None;
        let mut name = self.table_part(rest.next()?)?;
        while rest.next_if(|token| self.text(*token) == ".").is_some() {
            schema = Some(name);
            name = self.name(rest.next()?)?;
        }
        // An old way to include the child tables.
        rest.next_if(|token| self.text(*token) == "*");
        rest.next_if(|token| self.text(*token).eq_ignore_ascii_case("as"));
        let alias = rest.next().and_then(|token| self.table_part(token));
        Some(TableMention {
            schema,
            name,
            alias,
        })
    }
}

/// Follows a statement to find the places where a table is named.
struct Clauses {
    /// Whether a comma leads to another table, for each open parenthesis.
    in_table_list: Vec<bool>,
    expects_table: bool,
}

impl Default for Clauses {
    fn default() -> Self {
        Self {
            in_table_list: vec![false],
            expects_table: false,
        }
    }
}

impl Clauses {
    fn follow(&mut self, kind: SqlTokenKind, token: &str) {
        let token = match kind {
            SqlTokenKind::Name => String::new(),
            _ => token.to_ascii_lowercase(),
        };
        self.expects_table = match token.as_str() {
            "from" => {
                self.set_in_table_list(true);
                true
            }
            "join" | "update" | "into" => true,
            "," => self.in_table_list.last() == Some(&true),
            "(" => {
                self.in_table_list.push(false);
                self.expects_table
            }
            ")" => {
                if self.in_table_list.len() > 1 {
                    self.in_table_list.pop();
                }
                false
            }
            "select" | "where" | "group" | "having" | "window" | "order" | "limit" | "offset"
            | "fetch" | "for" | "union" | "intersect" | "except" | "returning" | "set" => {
                self.set_in_table_list(false);
                false
            }
            _ => false,
        };
    }

    fn set_in_table_list(&mut self, value: bool) {
        if let Some(last) = self.in_table_list.last_mut() {
            *last = value;
        }
    }
}

fn unescape(quoted: &str) -> String {
    quoted.replace("\"\"", "\"")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `|` marks the cursor.
    fn point(marked: &str) -> Option<CompletionPoint> {
        let offset = marked.find('|').expect("a cursor");
        completion_point(&marked.replacen('|', "", 1), offset)
    }

    fn typed(marked: &str) -> (String, String) {
        let point = point(marked).unwrap();
        let word = marked.replacen('|', "", 1)[point.word].to_owned();
        (word, point.typed)
    }

    fn tables(marked: &str) -> Vec<String> {
        let mentions = point(marked).unwrap().tables.into_iter();
        mentions
            .map(|table| {
                let schema = table.schema.map(|schema| schema + ".").unwrap_or_default();
                let alias = table.alias.map(|alias| format!(" {alias}"));
                format!("{schema}{}{}", table.name, alias.unwrap_or_default())
            })
            .collect()
    }

    #[test]
    fn nothing_is_suggested_in_strings_comments_and_numbers() {
        for marked in [
            "select 'a|'",
            "select 'a|",
            "select 'it''|s'",
            "select E'a\\'|b'",
            "select $$ a| $$",
            "select $x$|",
            "select 1 -- a|",
            "select 1 -- a|\nfrom t",
            "select /* a| */ 1",
            "select /* /* */ |",
            "select 12|",
            "select (1).|",
        ] {
            assert_eq!(point(marked), None, "{marked}");
        }
        for marked in ["select 'a' |", "/* a */|", "-- a\n|", "|"] {
            assert!(point(marked).is_some(), "{marked}");
        }
    }

    #[test]
    fn the_word_at_the_cursor_is_replaced() {
        let pair = |word: &str, typed: &str| (word.to_owned(), typed.to_owned());
        assert_eq!(typed("select cus|"), pair("cus", "cus"));
        assert_eq!(typed("select cus|tom, a"), pair("custom", "cus"));
        assert_eq!(typed("select |cus"), pair("", ""));
        assert_eq!(typed("日本 = 日|"), pair("日", "日"));
        assert_eq!(typed("from \"Odd N|"), pair("\"Odd N", "Odd N"));
        assert_eq!(typed("from \"Odd N|\""), pair("\"Odd N\"", "Odd N"));
        assert_eq!(typed("from \"Odd N\"|"), pair("\"Odd N\"", "Odd N"));
        assert_eq!(typed("from \"a\"\"|"), pair("\"a\"\"", "a\""));
    }

    #[test]
    fn an_unclosed_name_does_not_swallow_the_rest() {
        let marked = "select \"Od| from orders o where \"x\" = 1";
        assert_eq!(typed(marked).0, "\"Od");
        assert_eq!(tables(marked), ["orders o"]);
    }

    #[test]
    fn tables_are_expected_after_their_keywords() {
        for marked in [
            "select * from |",
            "select * from cus|",
            "select * from only |",
            "select * from a, |",
            "select * from a join b on f(a.x, 1) = b.x, |",
            "select * from a left join /* c */ |",
            "update |",
            "insert into |",
            "delete from |",
            "select (select 1 from |)",
            "select * from archive.|",
        ] {
            assert!(point(marked).unwrap().expects_table, "{marked}");
        }
        for marked in [
            "|",
            "select |",
            "select a, |",
            "select * from t |",
            "select * from a, b where |",
            "select * from t order by x, |",
            "insert into t (a, |",
            "update t set |",
            "select * from t where f(a, |",
            "select 1 from t; |",
        ] {
            assert!(!point(marked).unwrap().expects_table, "{marked}");
        }
    }

    #[test]
    fn qualifiers_are_read_backwards() {
        let qualifier = |marked| point(marked).unwrap().qualifier;
        assert_eq!(qualifier("select o.|"), ["o"]);
        assert_eq!(qualifier("select O.sta|"), ["o"]);
        assert_eq!(qualifier("select \"My \"\"S\".T.x|"), ["My \"S", "t"]);
        assert_eq!(qualifier("select a.b, |"), [""; 0]);
    }

    #[test]
    fn tables_and_aliases_of_the_statement_are_found() {
        assert_eq!(
            tables(
                "select 1 from x; select | from Orders AS o join archive.\"Old One\" oo on o.id = \
                 oo.id left join only c, lateral d where a in (select b from e, f g); select 2 from y"
            ),
            ["orders o", "archive.Old One oo", "c", "d", "e", "f g"]
        );
        assert_eq!(tables("update t set |"), ["t"]);
        assert_eq!(tables("insert into t (|) values (1)"), ["t"]);
        assert_eq!(tables("delete from t where |"), ["t"]);
        assert_eq!(tables("select 1 from t; |"), [""; 0]);
        assert_eq!(tables("select o.order, | from (select 1) s"), [""; 0]);
    }
}
