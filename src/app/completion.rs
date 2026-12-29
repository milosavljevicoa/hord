use std::ops::Range;

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::Position;

use super::editor::Editor;
use crate::db::{DatabaseNames, DbError, RequestId, TableNames};
use crate::sql::{
    CompletionPoint, TableMention, completion_point, keywords, quote_identifier_if_needed,
};
use crate::ui::scroll::ListView;

/// The names that the editor suggests. Old ones stay when loading them again fails.
#[derive(Default)]
pub(crate) struct Names {
    pub loaded: DatabaseNames,
    pub loading: Option<RequestId>,
    pub error: Option<DbError>,
}

impl Names {
    pub fn finish_loading(&mut self, result: Result<DatabaseNames, DbError>) {
        self.loading = None;
        match result {
            Ok(names) => {
                self.loaded = names;
                self.error = None;
            }
            Err(error) => self.error = Some(error),
        }
    }

    pub fn is_first_load(&self) -> bool {
        self.loading.is_some() && self.loaded == DatabaseNames::default()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Suggestion {
    /// What accepting writes into the editor.
    pub text: String,
    pub kind: SuggestionKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SuggestionKind {
    Keyword,
    Schema,
    Table,
    Column,
}

/// The open list of suggestions. It is never empty.
pub(crate) struct CompletionPopup {
    pub suggestions: Vec<Suggestion>,
    pub selected: usize,
    pub view: ListView,
    /// The text in the editor that a suggestion replaces.
    word: Range<usize>,
}

impl CompletionPopup {
    pub fn open(editor: &Editor, names: &DatabaseNames) -> Option<Self> {
        let point = completion_point(&editor.text(), editor.cursor_offset())?;
        let suggestions = suggestions(&point, names);
        (!suggestions.is_empty()).then_some(Self {
            suggestions,
            selected: 0,
            view: ListView::default(),
            word: point.word,
        })
    }

    /// Stays open while the user types the same word, or continues it with a dot.
    pub fn after_key(self, key: KeyEvent, editor: &Editor, names: &DatabaseNames) -> Option<Self> {
        Self::open(editor, names)
            .filter(|popup| popup.word.start == self.word.start || key.code == KeyCode::Char('.'))
    }

    pub fn with_next_selected(mut self) -> Self {
        self.selected = (self.selected + 1).min(self.suggestions.len() - 1);
        self
    }

    pub fn with_previous_selected(mut self) -> Self {
        self.selected = self.selected.saturating_sub(1);
        self
    }

    pub fn click(&mut self, position: Position) {
        if let Some(index) = self.view.item_at(position, self.suggestions.len()) {
            self.selected = index;
        }
    }

    pub fn scroll_by(&mut self, lines: isize) {
        let count = self.suggestions.len();
        self.selected = self.view.scroll_by(lines, self.selected, count);
    }

    pub fn accept(self, editor: &mut Editor) {
        editor.replace(self.word, &self.suggestions[self.selected].text);
    }
}

fn suggestions(point: &CompletionPoint, names: &DatabaseNames) -> Vec<Suggestion> {
    let typed = point.typed.to_lowercase();
    let is_match = |name: &str| name.to_lowercase().starts_with(&typed);
    match &point.qualifier[..] {
        [] => {
            let columns = columns(tables_of(point, names), is_match);
            let keywords = matching_keywords(&point.typed);
            let mut tables_and_schemas = tables(names, is_match);
            tables_and_schemas.extend(schemas(names, is_match));
            if point.expects_table {
                [tables_and_schemas, columns, keywords].concat()
            } else {
                [columns, keywords, tables_and_schemas].concat()
            }
        }
        [qualifier] => {
            let in_schema = tables_in_schema(names, qualifier, is_match);
            let in_table = columns(tables_called(qualifier, point, names), is_match);
            let is_schema = names.schemas.contains(qualifier);
            // An alias can have the name of a schema.
            if is_schema && (point.expects_table || in_table.is_empty()) {
                in_schema
            } else {
                in_table
            }
        }
        [.., schema, table] => {
            let mention = TableMention {
                schema: Some(schema.clone()),
                name: table.clone(),
                alias: None,
            };
            columns(find_table(&mention, names).into_iter().collect(), is_match)
        }
    }
}

fn matching_keywords(typed: &str) -> Vec<Suggestion> {
    let is_uppercase = typed.starts_with(char::is_uppercase);
    let typed = typed.to_lowercase();
    let mut keywords: Vec<_> = keywords()
        .filter(|keyword| keyword.starts_with(&typed))
        .collect();
    keywords.sort_unstable();
    keywords
        .into_iter()
        .map(|keyword| Suggestion {
            text: if is_uppercase {
                keyword.to_uppercase()
            } else {
                keyword.to_owned()
            },
            kind: SuggestionKind::Keyword,
        })
        .collect()
}

fn schemas(names: &DatabaseNames, is_match: impl Fn(&str) -> bool) -> Vec<Suggestion> {
    let schemas = names.schemas.iter().filter(|schema| is_match(schema));
    schemas
        .map(|schema| named(SuggestionKind::Schema, schema))
        .collect()
}

/// Tables outside the search path come last, with the schema that they need.
fn tables(names: &DatabaseNames, is_match: impl Fn(&str) -> bool) -> Vec<Suggestion> {
    let (reachable, others): (Vec<_>, Vec<_>) = names
        .tables
        .iter()
        .filter(|entry| is_match(&entry.table.name))
        .partition(|entry| entry.is_in_search_path);
    let reachable = reachable
        .into_iter()
        .map(|entry| named(SuggestionKind::Table, &entry.table.name));
    let others = others.into_iter().map(|entry| Suggestion {
        text: format!(
            "{}.{}",
            quote_identifier_if_needed(&entry.table.schema),
            quote_identifier_if_needed(&entry.table.name)
        ),
        kind: SuggestionKind::Table,
    });
    reachable.chain(others).collect()
}

fn tables_in_schema(
    names: &DatabaseNames,
    schema: &str,
    is_match: impl Fn(&str) -> bool,
) -> Vec<Suggestion> {
    let tables = names.tables.iter().map(|entry| &entry.table);
    tables
        .filter(|table| table.schema == schema && is_match(&table.name))
        .map(|table| named(SuggestionKind::Table, &table.name))
        .collect()
}

/// Names that several tables share appear once.
fn columns(tables: Vec<&TableNames>, is_match: impl Fn(&str) -> bool) -> Vec<Suggestion> {
    let mut suggestions = Vec::new();
    for column in tables.into_iter().flat_map(|entry| &entry.columns) {
        let suggestion = named(SuggestionKind::Column, column);
        if is_match(column) && !suggestions.contains(&suggestion) {
            suggestions.push(suggestion);
        }
    }
    suggestions
}

fn named(kind: SuggestionKind, name: &str) -> Suggestion {
    Suggestion {
        text: quote_identifier_if_needed(name),
        kind,
    }
}

fn tables_of<'a>(point: &CompletionPoint, names: &'a DatabaseNames) -> Vec<&'a TableNames> {
    let mentions = point.tables.iter();
    mentions
        .filter_map(|mention| find_table(mention, names))
        .collect()
}

/// The table with this alias or name in the statement, or else in the database, because users often
/// write the columns before `FROM`.
fn tables_called<'a>(
    qualifier: &str,
    point: &CompletionPoint,
    names: &'a DatabaseNames,
) -> Vec<&'a TableNames> {
    let is_called =
        |mention: &&TableMention| mention.alias.as_ref().unwrap_or(&mention.name) == qualifier;
    let mentions: Vec<_> = point.tables.iter().filter(is_called).collect();
    if !mentions.is_empty() {
        let mentions = mentions.into_iter();
        return mentions
            .filter_map(|mention| find_table(mention, names))
            .collect();
    }
    let mention = TableMention {
        schema: None,
        name: qualifier.to_owned(),
        alias: None,
    };
    find_table(&mention, names).into_iter().collect()
}

/// Without a schema, a table outside the search path is the last choice: `SET search_path` in the
/// editor can make it reachable, and `hord` does not see that.
fn find_table<'a>(mention: &TableMention, names: &'a DatabaseNames) -> Option<&'a TableNames> {
    let mut candidates = names.tables.iter().filter(|entry| {
        let schema = &entry.table.schema;
        entry.table.name == mention.name
            && mention
                .schema
                .as_ref()
                .is_none_or(|wanted| wanted == schema)
    });
    let first = candidates.next()?;
    if first.is_in_search_path {
        return Some(first);
    }
    candidates
        .find(|entry| entry.is_in_search_path)
        .or(Some(first))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::TableRef;

    fn names() -> DatabaseNames {
        let table = |schema: &str, name: &str, columns: &[&str]| TableNames {
            table: TableRef::new(schema, name),
            is_in_search_path: schema == "public",
            columns: columns.iter().map(|column| (*column).into()).collect(),
        };
        DatabaseNames {
            schemas: vec!["archive".into(), "public".into()],
            tables: vec![
                table("archive", "old_orders", &["id", "summary"]),
                table("archive", "orders", &["archived"]),
                table("public", "Odd Name", &["Weird Column", "order"]),
                table("public", "customers", &["id", "email", "name"]),
                table("public", "orders", &["id", "customer_id", "status"]),
            ],
        }
    }

    /// `|` marks the cursor.
    fn suggested(marked: &str) -> Vec<(String, SuggestionKind)> {
        let offset = marked.find('|').expect("a cursor");
        let point = completion_point(&marked.replacen('|', "", 1), offset).expect("a point");
        let suggestions = suggestions(&point, &names()).into_iter();
        suggestions
            .map(|suggestion| (suggestion.text, suggestion.kind))
            .collect()
    }

    fn texts(marked: &str) -> Vec<String> {
        suggested(marked)
            .into_iter()
            .map(|(text, _)| text)
            .collect()
    }

    #[test]
    fn tables_and_schemas_come_first_where_a_table_is_expected() {
        for marked in [
            "select * from |",
            "select 1 from a join |",
            "update |",
            "insert into |",
        ] {
            assert_eq!(
                texts(marked)[..7],
                [
                    "\"Odd Name\"",
                    "customers",
                    "orders",
                    "archive.old_orders",
                    "archive.orders",
                    "archive",
                    "public"
                ],
                "{marked}"
            );
        }
    }

    #[test]
    fn a_schema_offers_only_its_tables() {
        assert_eq!(texts("select * from archive.|"), ["old_orders", "orders"]);
        assert_eq!(texts("select * from ARCHIVE.OL|"), ["old_orders"]);
        assert_eq!(texts("select * from missing.|"), [""; 0]);
    }

    #[test]
    fn a_table_or_alias_offers_only_its_columns() {
        let orders = ["id", "customer_id", "status"];
        assert_eq!(texts("select orders.| from orders"), orders);
        assert_eq!(
            texts("select o.| from customers c join orders o on true"),
            orders
        );
        assert_eq!(texts("select orders.|"), orders, "before FROM is written");
        assert_eq!(texts("select public.orders.|"), orders);
        assert_eq!(texts("select o.| from archive.orders o"), ["archived"]);
        assert_eq!(texts("select archive.| from orders archive"), orders);
        assert_eq!(
            texts("select o.| from \"Odd Name\" o"),
            ["\"Weird Column\"", "\"order\""]
        );
        assert_eq!(texts("select x.| from orders o"), [""; 0]);
    }

    #[test]
    fn elsewhere_columns_of_the_statement_come_before_keywords() {
        let found = suggested("select | from customers c, orders o; select * from \"Odd Name\"");
        let columns: Vec<_> = found[..5].iter().map(|(text, _)| text.as_str()).collect();
        assert_eq!(columns, ["id", "email", "name", "customer_id", "status"]);
        assert_eq!(found[5], ("abort".into(), SuggestionKind::Keyword));
        assert_eq!(texts("select 1 from orders where sta|")[..1], ["status"]);
        assert_eq!(texts("select 1; sel|"), ["select"]);
    }

    #[test]
    fn typing_narrows_in_any_case() {
        assert_eq!(texts("select * from CUST|"), ["customers"]);
        assert_eq!(texts("select * from odd|"), ["\"Odd Name\""]);
        assert_eq!(texts("select * from \"Odd N|"), ["\"Odd Name\""]);
        assert_eq!(texts("SEL|"), ["SELECT"]);
        assert_eq!(texts("select zzz|"), [""; 0]);
    }
}
