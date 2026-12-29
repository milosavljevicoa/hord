use super::safety::{Danger, classify};

/// One SQL condition that a user typed, without the word `WHERE`. It exists only if the parser
/// accepts it as exactly one condition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Filter(String);

impl Filter {
    /// `None` for blank text, which filters nothing. The error is the message of the parser.
    pub fn parse(text: &str) -> Result<Option<Self>, String> {
        let text = text.trim();
        if text.is_empty() {
            return Ok(None);
        }
        // Without the parentheses, the text must be complete by itself, which `true) OR (true` is
        // not. Inside them, it can add neither a clause nor a statement.
        if let Some(error) = parser_error(&format!("SELECT WHERE {text}")) {
            return Err(error);
        }
        let filter = Self(text.to_owned());
        let query = format!("SELECT WHERE {}", filter.condition());
        if let Some(error) = parser_error(&query) {
            return Err(error);
        }
        match classify(&query).read_only_refusal() {
            Some(refusal) => Err(refusal),
            None => Ok(Some(filter)),
        }
    }

    /// As the user typed it.
    pub fn text(&self) -> &str {
        &self.0
    }

    /// In parentheses, for use after `WHERE`. A comment at the end of the text ends with its line.
    /// The server reads it like the parser only while `standard_conforming_strings` is on.
    pub fn condition(&self) -> String {
        format!("(\n{}\n)", self.0)
    }
}

fn parser_error(query: &str) -> Option<String> {
    classify(query)
        .dangers
        .into_iter()
        .find_map(|danger| match danger {
            Danger::Unparsable(error) => Some(error),
            _ => None,
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conditions_are_accepted_and_kept_as_typed() {
        for text in [
            "true",
            "status = 'paid' AND total > 100",
            "name like '%;%' or note = ')--('",
            "id in (select customer_id from orders order by 1 limit 5)",
            "(a = 1) or (b = 2)",
            "true -- a comment",
            "true /* a comment */",
            "body @> '{\"a\": 1}' and tags && array['x']",
            "exists (with a as (select 1) select * from a)",
        ] {
            let filter = Filter::parse(&format!("  {text} ")).unwrap().unwrap();
            assert_eq!(filter.text(), text);
        }
    }

    #[test]
    fn blank_text_is_no_filter() {
        for text in ["", "  "] {
            assert_eq!(Filter::parse(text), Ok(None));
        }
    }

    #[test]
    fn anything_but_one_condition_is_rejected() {
        for text in [
            "true; DROP TABLE x",
            "true;",
            "true ORDER BY 1",
            "true LIMIT 1",
            "true GROUP BY a",
            "true UNION SELECT 1",
            "true FOR UPDATE",
            "true) OR (true",
            "true) UNION SELECT 1 WHERE (true",
            "true); DROP TABLE x; SELECT (1",
            "true); DROP TABLE x --",
            "true) --",
            "true /*",
            "true, false",
            "-- only a comment",
            "where true",
            "status =",
            "'open",
            "$$open",
            "exists (with a as (delete from t returning *) select * from a)",
            "delete from t",
        ] {
            assert!(Filter::parse(text).is_err(), "{text}");
        }
    }

    #[test]
    fn errors_come_from_the_parser() {
        let error = Filter::parse("true ORDER BY 1").unwrap_err();
        assert_eq!(error, "syntax error at or near \"ORDER\"");
        let error = Filter::parse("a =").unwrap_err();
        assert_eq!(error, "syntax error at end of input");
    }
}
