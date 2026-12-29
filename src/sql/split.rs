use super::lexer::{SqlToken, SqlTokenKind, tokenize};

/// The place of one statement, as byte offsets into the input. It includes the comments in front of
/// the statement, which can hold planner hints, and excludes the semicolon.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StatementSpan {
    pub start: usize,
    pub end: usize,
}

/// Never fails. After an unclosed quote or comment, the rest of the input is the last statement.
pub fn split_statements(text: &str) -> Vec<StatementSpan> {
    let mut statements = Vec::new();
    let mut draft = Draft::default();
    let mut previous_end = None;
    for token in tokenize(text) {
        match token.kind {
            SqlTokenKind::Semicolon if !draft.body.is_open() => {
                if draft.has_content {
                    statements.push(StatementSpan {
                        start: draft.start.unwrap_or(token.start),
                        end: token.start,
                    });
                }
                draft = Draft::default();
                previous_end = Some(token.end);
            }
            // A comment on the last line of a statement belongs to that statement.
            SqlTokenKind::LineComment
                if draft.start.is_none()
                    && previous_end.is_some_and(|end| is_one_line(&text[end..token.start])) => {}
            SqlTokenKind::LineComment | SqlTokenKind::BlockComment { is_closed: true } => {
                draft.start.get_or_insert(token.start);
            }
            _ => draft.add(token, text),
        }
    }
    if draft.has_content {
        statements.push(StatementSpan {
            start: draft.start.unwrap_or(draft.end),
            end: draft.end,
        });
    }
    statements
}

/// The statement at an offset. Outside every statement, it is the one that ended earlier on the same
/// line, then the next one, then the last one.
pub fn statement_at(text: &str, offset: usize) -> Option<StatementSpan> {
    let statements = split_statements(text);
    let next_index = statements.partition_point(|statement| statement.end < offset);
    let previous = next_index.checked_sub(1).map(|index| statements[index]);
    let next = statements.get(next_index).copied();
    if next.is_some_and(|statement| statement.start <= offset) {
        return next;
    }
    previous
        .filter(|statement| is_one_line(&text[statement.end..offset]))
        .or(next)
        .or(previous)
}

fn is_one_line(text: &str) -> bool {
    !text.contains('\n')
}

#[derive(Default)]
struct Draft {
    start: Option<usize>,
    end: usize,
    has_content: bool,
    body: Body,
}

impl Draft {
    fn add(&mut self, token: SqlToken, text: &str) {
        self.start.get_or_insert(token.start);
        self.end = token.end;
        self.has_content = true;
        self.body.follow(token.kind, &text[token.start..token.end]);
    }
}

/// The two places where PostgreSQL allows semicolons inside a statement: the parentheses of a rule
/// and the `BEGIN ATOMIC` body of a routine.
#[derive(Default)]
enum Body {
    #[default]
    Start,
    AfterCreate,
    Rule {
        depth: usize,
    },
    Routine {
        depth: usize,
        is_after_begin: bool,
    },
    Impossible,
}

impl Body {
    fn is_open(&self) -> bool {
        matches!(self, Self::Rule { depth } | Self::Routine { depth, .. } if *depth > 0)
    }

    fn follow(&mut self, kind: SqlTokenKind, token: &str) {
        let is_word = |word: &str| kind.is_word() && token.eq_ignore_ascii_case(word);
        match self {
            Self::Start if is_word("create") => *self = Self::AfterCreate,
            Self::AfterCreate if is_word("or") || is_word("replace") => {}
            Self::AfterCreate if is_word("rule") => *self = Self::Rule { depth: 0 },
            Self::AfterCreate if is_word("function") || is_word("procedure") => {
                *self = Self::Routine {
                    depth: 0,
                    is_after_begin: false,
                };
            }
            Self::Start | Self::AfterCreate => *self = Self::Impossible,
            Self::Rule { depth } => match token {
                "(" => *depth += 1,
                ")" => *depth = depth.saturating_sub(1),
                _ => {}
            },
            Self::Routine {
                depth,
                is_after_begin,
            } => {
                let starts_body = *depth == 0 && *is_after_begin && is_word("atomic");
                if starts_body || (*depth > 0 && is_word("case")) {
                    *depth += 1;
                } else if is_word("end") {
                    *depth = depth.saturating_sub(1);
                }
                *is_after_begin = is_word("begin");
            }
            Self::Impossible => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn split(text: &str) -> Vec<&str> {
        split_statements(text)
            .into_iter()
            .map(|span| &text[span.start..span.end])
            .collect()
    }

    #[test]
    fn semicolons_separate_statements() {
        assert_eq!(split("select 1; select 2"), ["select 1", "select 2"]);
        assert_eq!(
            split(";;\n select 1 ;\n;select 2;"),
            ["select 1 ", "select 2"]
        );
    }

    #[test]
    fn nothing_but_space_and_comments_is_no_statement() {
        for text in ["", " \n\t", ";", "-- a; b", "/* a; /* b; */ */ ; -- c\n"] {
            assert_eq!(split(text), [""; 0], "{text:?}");
        }
    }

    #[test]
    fn semicolons_inside_quotes_and_comments_do_not_split() {
        let statements = [
            "select 'a;b'",
            "select 'it''s; fine'",
            r"select 'a\'",
            r"select E'it\'s; fine'",
            r"select E'it''s; \' fine'",
            "select e'a'\n  'it\\'s; fine'",
            r#"select "a;""b""#,
            "select $$a;'b$$",
            "select $tag$a; $$ $other$ $tag$",
            "select $1, a$b, $é$;$é$",
            "select a$$b",
            "select 1 -- one; 'two\n + 2",
            "select 1 /* a; /* b; */ ' */ + 2",
            "select U&'a;', B'1', x'f'",
            "select 日本語 as \"日;本\"",
        ];
        for statement in statements {
            let text = format!("{statement};select 2");
            assert_eq!(split(&text), [statement, "select 2"]);
        }
    }

    #[test]
    fn unclosed_quotes_and_comments_take_the_rest() {
        let endings = [
            "select 'a; select 2;",
            "select \"a; select 2;",
            r"select E'a\'; select 2;",
            "select $x$a; select $y$ 2;",
            "select 1 /* a; /* b */ select 2;",
            "/* a; select 2;",
        ];
        for ending in endings {
            let text = format!("select 1;\n{ending}");
            assert_eq!(split(&text), ["select 1", ending]);
        }
    }

    #[test]
    fn bodies_of_rules_and_routines_stay_whole() {
        let statements = [
            "create or replace rule r as on insert to t do also (delete from a; select (1); )",
            "create function f() returns int begin atomic select case when true then 1 end; select 2; end",
            "CREATE PROCEDURE p() LANGUAGE sql BEGIN ATOMIC INSERT INTO t VALUES (1); END",
            "create function f() returns int language sql as 'select 1; select 2'",
        ];
        for statement in statements {
            let text = format!("{statement};\nselect 3");
            assert_eq!(split(&text), [statement, "select 3"]);
        }
        assert_eq!(
            split("begin; select (1; end"),
            ["begin", "select (1", "end"]
        );
    }

    #[test]
    fn comments_stay_with_the_statement_they_describe() {
        let text = "select 1; -- about one\n-- about two\nselect 2; /*+ hint */ select 3";
        assert_eq!(
            split(text),
            ["select 1", "-- about two\nselect 2", "/*+ hint */ select 3"]
        );
    }

    #[test]
    fn cursor_finds_its_statement() {
        let text = "select 1; -- one\n\n-- two\nselect 2 ; select 3;\n\n";
        let at = |needle: &str| {
            let offset = text.find(needle).unwrap();
            statement_at(text, offset).map(|span| text[span.start..span.end].trim_end())
        };
        assert_eq!(at("select 1"), Some("select 1"));
        assert_eq!(at("; -- one"), Some("select 1"));
        assert_eq!(at("one"), Some("select 1"));
        assert_eq!(at("\n-- two"), Some("-- two\nselect 2"));
        assert_eq!(at("two"), Some("-- two\nselect 2"));
        assert_eq!(at("; select 3"), Some("-- two\nselect 2"));
        assert_eq!(at("elect 3"), Some("select 3"));
        assert_eq!(
            statement_at(text, text.len()).map(|span| span.end),
            text.rfind(';')
        );
        assert_eq!(statement_at("-- nothing", 3), None);
    }
}
