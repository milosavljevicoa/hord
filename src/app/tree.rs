use std::collections::BTreeSet;

use crossterm::event::KeyEvent;
use ratatui::layout::Position;

use super::input::TextInput;
use super::keys::FieldAction;
use crate::db::{DbError, RequestId, Schema, TableRef};
use crate::ui::scroll::ListView;

const DEFAULT_SCHEMA: &str = "public";
/// The arrow and the space after it, in terminal cells.
const ARROW_WIDTH: u16 = 2;

/// The schemas and tables of the active database.
pub(crate) struct Tree {
    schemas: Vec<Schema>,
    expansion: Expansion,
    /// Kept by name, so that it survives a refresh.
    selected: TreeNode,
    pub filter: Filter,
    pub loading: Option<RequestId>,
    pub error: Option<DbError>,
    pub view: ListView,
}

struct Expansion {
    is_root_expanded: bool,
    expanded: BTreeSet<String>,
    /// While a filter is active every schema starts expanded, so that the matches show.
    collapsed_matches: BTreeSet<String>,
}

#[derive(Default)]
pub(crate) struct Filter {
    pub input: TextInput,
    pub is_editing: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum TreeNode {
    Database,
    Schema(String),
    Table(TableRef),
}

impl TreeNode {
    /// The free cells in front of the arrow and the name.
    pub fn indent(&self) -> u16 {
        match self {
            Self::Database => 0,
            Self::Schema(_) => ARROW_WIDTH,
            Self::Table(_) => 3 * ARROW_WIDTH,
        }
    }

    /// `column` counts from the start of the line.
    fn has_arrow_at(&self, column: u16) -> bool {
        let start = self.indent();
        !matches!(self, Self::Table(_)) && (start..start + ARROW_WIDTH).contains(&column)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct TreeRow {
    pub node: TreeNode,
    pub is_expanded: bool,
}

impl Tree {
    pub fn new() -> Self {
        Self {
            schemas: Vec::new(),
            expansion: Expansion {
                is_root_expanded: true,
                expanded: BTreeSet::from([DEFAULT_SCHEMA.to_owned()]),
                collapsed_matches: BTreeSet::new(),
            },
            selected: TreeNode::Database,
            filter: Filter::default(),
            loading: None,
            error: None,
            view: ListView::default(),
        }
    }

    pub fn visible_rows(&self) -> Vec<TreeRow> {
        let mut rows = vec![TreeRow {
            node: TreeNode::Database,
            is_expanded: self.expansion.is_root_expanded,
        }];
        if !self.expansion.is_root_expanded {
            return rows;
        }
        for (schema, tables) in self.matches() {
            let is_expanded = self.is_schema_expanded(schema);
            rows.push(TreeRow {
                node: TreeNode::Schema(schema.to_owned()),
                is_expanded,
            });
            if is_expanded {
                rows.extend(tables.into_iter().map(|table| TreeRow {
                    node: TreeNode::Table(TableRef::new(schema, table)),
                    is_expanded: false,
                }));
            }
        }
        rows
    }

    pub fn selected_index(&self, rows: &[TreeRow]) -> usize {
        rows.iter()
            .position(|row| row.node == self.selected)
            .unwrap_or(0)
    }

    pub fn has_no_match(&self) -> bool {
        !self.filter.input.text().is_empty() && self.matches().is_empty()
    }

    pub fn selected_table(&self) -> Option<&TableRef> {
        match &self.selected {
            TreeNode::Table(table) => Some(table),
            TreeNode::Database | TreeNode::Schema(_) => None,
        }
    }

    /// If the selected node is gone, the node now in its place becomes selected.
    pub fn replace_schemas(&mut self, schemas: Vec<Schema>) {
        let old_index = self.selected_index(&self.visible_rows());
        self.schemas = schemas;
        let rows = self.visible_rows();
        if rows.iter().all(|row| row.node != self.selected) {
            self.select(&rows, old_index);
        }
    }

    pub fn select_next(&mut self) {
        let rows = self.visible_rows();
        self.select(&rows, self.selected_index(&rows) + 1);
    }

    pub fn select_previous(&mut self) {
        let rows = self.visible_rows();
        self.select(&rows, self.selected_index(&rows).saturating_sub(1));
    }

    /// Selects the node under the pointer. Its arrow also collapses or expands it.
    pub fn click(&mut self, position: Position) {
        let rows = self.visible_rows();
        let Some(index) = self.view.item_at(position, rows.len()) else {
            return;
        };
        self.filter.is_editing = false;
        self.select(&rows, index);
        let row = &rows[index];
        if !row.node.has_arrow_at(position.x - self.view.area.x) {
            return;
        }
        if row.is_expanded {
            self.collapse();
        } else {
            self.expand();
        }
    }

    pub fn scroll_by(&mut self, lines: isize) {
        let rows = self.visible_rows();
        let selected = self.selected_index(&rows);
        let index = self.view.scroll_by(lines, selected, rows.len());
        self.select(&rows, index);
    }

    pub fn expand(&mut self) {
        match &self.selected {
            TreeNode::Database => self.expansion.is_root_expanded = true,
            TreeNode::Schema(schema) => {
                self.expansion.expanded.insert(schema.clone());
                self.expansion.collapsed_matches.remove(schema);
            }
            TreeNode::Table(_) => {}
        }
    }

    /// Collapses the selected node, or selects its parent if there is nothing to collapse.
    pub fn collapse(&mut self) {
        match &self.selected {
            TreeNode::Database => self.expansion.is_root_expanded = false,
            TreeNode::Schema(schema) if self.is_schema_expanded(schema) => {
                self.expansion.expanded.remove(schema);
                self.expansion.collapsed_matches.insert(schema.clone());
            }
            TreeNode::Schema(_) => self.selected = TreeNode::Database,
            TreeNode::Table(table) => self.selected = TreeNode::Schema(table.schema.clone()),
        }
    }

    pub fn edit_filter(&mut self) {
        self.filter.is_editing = true;
        self.expansion.is_root_expanded = true;
    }

    pub fn finish_filter(&mut self, action: FieldAction) {
        match action {
            FieldAction::Accept => self.filter.is_editing = false,
            FieldAction::Cancel => self.clear_filter(),
        }
    }

    pub fn type_in_filter(&mut self, key: KeyEvent) {
        self.change_filter(|input| input.handle_key(key));
    }

    pub fn paste_into_filter(&mut self, text: &str) {
        self.change_filter(|input| input.paste(text));
    }

    fn change_filter(&mut self, change: impl FnOnce(&mut TextInput)) {
        let old_text = self.filter.input.text().to_owned();
        change(&mut self.filter.input);
        if self.filter.input.text() == old_text {
            return;
        }
        self.expansion.collapsed_matches.clear();
        self.select_first_match();
    }

    pub fn clear_filter(&mut self) {
        self.filter = Filter::default();
        self.expansion.collapsed_matches.clear();
        // The selected match must stay visible.
        if let TreeNode::Table(table) = &self.selected {
            self.expansion.expanded.insert(table.schema.clone());
        }
    }

    fn select_first_match(&mut self) {
        let rows = self.visible_rows();
        let first_table = rows
            .iter()
            .position(|row| matches!(row.node, TreeNode::Table(_)));
        self.select(&rows, first_table.unwrap_or(0));
    }

    fn select(&mut self, rows: &[TreeRow], index: usize) {
        if let Some(row) = rows.get(index).or(rows.last()) {
            self.selected = row.node.clone();
        }
    }

    fn is_schema_expanded(&self, schema: &str) -> bool {
        if self.filter.input.text().is_empty() {
            self.expansion.expanded.contains(schema)
        } else {
            !self.expansion.collapsed_matches.contains(schema)
        }
    }

    /// A schema whose own name matches shows all its tables.
    fn matches(&self) -> Vec<(&str, Vec<&str>)> {
        let wanted = self.filter.input.text().to_lowercase();
        let is_match = |name: &str| name.to_lowercase().contains(&wanted);
        self.schemas
            .iter()
            .filter_map(|schema| {
                let is_schema_match = is_match(&schema.name);
                let tables: Vec<_> = schema
                    .tables
                    .iter()
                    .map(String::as_str)
                    .filter(|table| is_schema_match || is_match(table))
                    .collect();
                (is_schema_match || !tables.is_empty()).then_some((schema.name.as_str(), tables))
            })
            .collect()
    }
}
