use super::quote_identifier;

/// The SQL of one commit. What the user reviews is what runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangeScript {
    row_statements: Vec<String>,
}

/// A change of one row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RowChange<'a> {
    /// Without values, every column gets its default.
    Insert {
        values: Vec<(&'a str, Option<&'a str>)>,
    },
    Update {
        values: Vec<(&'a str, Option<&'a str>)>,
        old_values: Vec<ColumnValue<'a>>,
    },
    Delete {
        old_values: Vec<ColumnValue<'a>>,
    },
}

/// What a column must still contain. `None` is `NULL`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColumnValue<'a> {
    pub column: &'a str,
    pub value: Option<&'a str>,
    pub has_equality: bool,
}

impl ChangeScript {
    pub const BEGIN: &'static str = "BEGIN;";
    pub const COMMIT: &'static str = "COMMIT;";

    /// The name of the table must already be quoted.
    pub fn new<'a>(table: &str, changes: impl IntoIterator<Item = RowChange<'a>>) -> Self {
        let statements = changes.into_iter().map(|change| statement(table, &change));
        Self {
            row_statements: statements.collect(),
        }
    }

    /// Each of them must affect exactly one row.
    pub fn row_statements(&self) -> &[String] {
        &self.row_statements
    }

    pub fn text(&self) -> String {
        let rows = self.row_statements.iter().map(String::as_str);
        let lines: Vec<_> = std::iter::once(Self::BEGIN)
            .chain(rows)
            .chain([Self::COMMIT])
            .collect();
        lines.join("\n")
    }
}

fn statement(table: &str, change: &RowChange) -> String {
    match change {
        RowChange::Insert { values } if values.is_empty() => {
            format!("INSERT INTO {table} DEFAULT VALUES;")
        }
        RowChange::Insert { values } => {
            let (columns, values): (Vec<_>, Vec<_>) = values
                .iter()
                .map(|(column, value)| (quote_identifier(column), literal(*value)))
                .unzip();
            format!(
                "INSERT INTO {table} ({}) VALUES ({});",
                columns.join(", "),
                values.join(", ")
            )
        }
        RowChange::Update { values, old_values } => {
            let assignments: Vec<_> = values
                .iter()
                .map(|(column, value)| {
                    format!("{} = {}", quote_identifier(column), literal(*value))
                })
                .collect();
            format!(
                "UPDATE {table} SET {} WHERE {};",
                assignments.join(", "),
                conditions(old_values)
            )
        }
        RowChange::Delete { old_values } => {
            format!("DELETE FROM {table} WHERE {};", conditions(old_values))
        }
    }
}

fn conditions(old_values: &[ColumnValue]) -> String {
    let conditions: Vec<_> = old_values
        .iter()
        .map(|old| {
            let column = quote_identifier(old.column);
            match old.value {
                None => format!("{column} IS NULL"),
                Some(_) if old.has_equality => format!("{column} = {}", literal(old.value)),
                Some(_) => format!("{column}::text = {}", literal(old.value)),
            }
        })
        .collect();
    conditions.join(" AND ")
}

/// Needs `standard_conforming_strings = on`, which makes backslashes literal.
fn literal(value: Option<&str>) -> String {
    value.map_or_else(
        || "NULL".to_owned(),
        |text| format!("'{}'", text.replace('\'', "''")),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn old<'a>(column: &'a str, value: Option<&'a str>) -> ColumnValue<'a> {
        ColumnValue {
            column,
            value,
            has_equality: true,
        }
    }

    #[test]
    fn script_has_one_statement_for_each_change() {
        let script = ChangeScript::new(
            r#""public"."users""#,
            [
                RowChange::Update {
                    values: vec![("email", Some("new@x.com"))],
                    old_values: vec![old("id", Some("42")), old("email", Some("old@x.com"))],
                },
                RowChange::Insert {
                    values: vec![("email", Some("a@x.com")), ("name", None)],
                },
                RowChange::Insert { values: Vec::new() },
                RowChange::Delete {
                    old_values: vec![old("id", Some("43"))],
                },
                RowChange::Update {
                    values: vec![("name", Some("")), ("payload", Some("{\n  \"a\": 1\n}"))],
                    old_values: vec![
                        old("order", Some("1")),
                        old("line \"x\"", Some("2")),
                        old("name", None),
                        ColumnValue {
                            has_equality: false,
                            ..old("payload", Some(r#"{"it's": "a\\b"}"#))
                        },
                    ],
                },
            ],
        );
        insta::assert_snapshot!(script.text());
    }
}
