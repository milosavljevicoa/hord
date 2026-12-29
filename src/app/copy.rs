use crate::clipboard::CopyRoute;
use crate::db::TextRow;

/// Work with the clipboard, which `App` does not do itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClipboardCommand {
    Copy {
        text: String,
        /// Says what the text is, such as `3 rows`.
        label: String,
    },
    /// The editor waits for the text.
    Read,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClipboardEvent {
    Copied { label: String, route: CopyRoute },
    Read(String),
}

/// The format in which spreadsheets take cells, with a header line. `NULL` is empty.
pub(crate) fn tab_separated(columns: &[String], rows: &[TextRow]) -> String {
    let header = join(columns.iter().map(String::as_str));
    let rows = rows
        .iter()
        .map(|row| join(row.iter().map(|value| value.as_deref().unwrap_or_default())));
    std::iter::once(header)
        .chain(rows)
        .collect::<Vec<_>>()
        .join("\n")
}

fn join<'a>(values: impl Iterator<Item = &'a str>) -> String {
    values.map(quoted_if_needed).collect::<Vec<_>>().join("\t")
}

fn quoted_if_needed(value: &str) -> String {
    if value.contains(['\t', '"', '\n', '\r']) {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_are_quoted_as_spreadsheets_expect() {
        let text = |value: &str| Some(value.to_owned());
        let columns = ["id".to_owned(), "a \"b\"".to_owned(), "c".to_owned()];
        let rows = [
            vec![text("1"), text("tab\there"), None],
            vec![text("2"), text("say \"hi\""), text("two\r\nlines")],
            vec![text("3"), text(""), text("plain, 'text'")],
        ];
        assert_eq!(
            tab_separated(&columns, &rows),
            "id\t\"a \"\"b\"\"\"\tc\n\
             1\t\"tab\there\"\t\n\
             2\t\"say \"\"hi\"\"\"\t\"two\r\nlines\"\n\
             3\t\tplain, 'text'"
        );
    }
}
