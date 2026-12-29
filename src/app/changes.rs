use std::collections::HashMap;

use crate::db::{ColumnInfo, TableRef, TextRow};
use crate::json;
use crate::sql::{ChangeScript, ColumnValue, RowChange};
use crate::ui::viewer::is_json_type;

/// The rows that the user changed in one table and did not commit yet.
pub(crate) struct PendingChanges {
    pub table: TableRef,
    /// As they were at the first change. The positions of cells refer to them.
    pub columns: Vec<ColumnInfo>,
    /// In the order in which the user first changed them.
    rows: Vec<PendingRow>,
    undo: Vec<UndoStep>,
}

/// The values of the primary key in the database, in the order of the columns.
pub(crate) type RowKey = TextRow;

/// Names a row in the grid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RowRef {
    /// Counts the new rows from the oldest one.
    New(usize),
    Stored(RowKey),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PendingRow {
    New(Vec<NewCell>),
    Edited { key: RowKey, cells: Vec<EditedCell> },
    Deleted { key: RowKey },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum NewCell {
    /// Left out of the `INSERT`.
    Unset,
    /// `None` is `NULL`.
    Set(Option<String>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct EditedCell {
    pub column: usize,
    old: Option<String>,
    pub new: Option<String>,
}

/// How to take back a change at one position of `rows`.
enum UndoStep {
    Remove,
    Replace(usize, PendingRow),
    Insert(usize, PendingRow),
}

/// A new row that cannot be committed yet.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct MissingKey {
    pub new_row: usize,
    pub column: usize,
}

impl PendingChanges {
    pub fn new(table: TableRef, columns: Vec<ColumnInfo>) -> Self {
        Self {
            table,
            columns,
            rows: Vec::new(),
            undo: Vec::new(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn new_rows(&self) -> impl Iterator<Item = &[NewCell]> {
        self.rows.iter().filter_map(|row| match row {
            PendingRow::New(cells) => Some(cells.as_slice()),
            PendingRow::Edited { .. } | PendingRow::Deleted { .. } => None,
        })
    }

    /// The changes of rows that are in the database.
    pub fn stored_rows(&self) -> HashMap<&RowKey, &PendingRow> {
        self.rows
            .iter()
            .filter_map(|row| Some((row.key()?, row)))
            .collect()
    }

    pub fn is_deleted(&self, row: &RowRef) -> bool {
        self.position(row)
            .is_some_and(|position| matches!(self.rows[position], PendingRow::Deleted { .. }))
    }

    pub fn insert(&mut self, cells: Vec<NewCell>) {
        self.push(PendingRow::New(cells));
    }

    /// `old` is the value in the database. An earlier edit of the same cell already knows it.
    pub fn set_cell(
        &mut self,
        row: &RowRef,
        column: usize,
        old: Option<String>,
        new: Option<String>,
    ) {
        let position = self.position(row);
        match (row, position.map(|position| self.rows[position].clone())) {
            (_, Some(PendingRow::New(mut cells))) => {
                cells[column] = NewCell::Set(new);
                self.replace(position, PendingRow::New(cells));
            }
            (_, Some(PendingRow::Edited { key, mut cells })) => {
                match cells.iter().position(|cell| cell.column == column) {
                    Some(index) if self.is_same(column, &cells[index].old, &new) => {
                        cells.remove(index);
                    }
                    Some(index) => cells[index].new = new,
                    None if self.is_same(column, &old, &new) => return,
                    None => cells.push(EditedCell { column, old, new }),
                }
                if cells.is_empty() {
                    self.remove(position);
                } else {
                    self.replace(position, PendingRow::Edited { key, cells });
                }
            }
            (RowRef::Stored(key), None) if !self.is_same(column, &old, &new) => {
                self.push(PendingRow::Edited {
                    key: key.clone(),
                    cells: vec![EditedCell { column, old, new }],
                });
            }
            (_, Some(PendingRow::Deleted { .. }) | None) => {}
        }
    }

    pub fn delete(&mut self, row: &RowRef) {
        let position = self.position(row);
        match row {
            RowRef::New(_) => self.remove(position),
            RowRef::Stored(key) => {
                let deleted = PendingRow::Deleted { key: key.clone() };
                if position.is_some() {
                    self.replace(position, deleted);
                } else {
                    self.push(deleted);
                }
            }
        }
    }

    /// Takes back the latest change. Returns `false` if there is none.
    pub fn undo(&mut self) -> bool {
        match self.undo.pop() {
            Some(UndoStep::Remove) => {
                self.rows.pop();
            }
            Some(UndoStep::Replace(position, row)) => self.rows[position] = row,
            Some(UndoStep::Insert(position, row)) => self.rows.insert(position, row),
            None => return false,
        }
        true
    }

    /// The first blank primary key column of a new row for which PostgreSQL has no default.
    pub fn missing_key(&self) -> Option<MissingKey> {
        self.new_rows().enumerate().find_map(|(new_row, cells)| {
            let column = cells.iter().zip(&self.columns).position(|(cell, column)| {
                *cell == NewCell::Unset
                    && column.is_primary_key
                    && !column.has_default
                    && !column.is_generated
            })?;
            Some(MissingKey { new_row, column })
        })
    }

    pub fn script(&self) -> ChangeScript {
        let changes = self.rows.iter().map(|row| self.row_change(row));
        ChangeScript::new(&self.table.quoted(), changes)
    }

    fn row_change<'a>(&'a self, row: &'a PendingRow) -> RowChange<'a> {
        let name = |column: usize| self.columns[column].name.as_str();
        match row {
            PendingRow::New(cells) => RowChange::Insert {
                values: cells
                    .iter()
                    .enumerate()
                    .filter_map(|(column, cell)| match cell {
                        NewCell::Unset => None,
                        NewCell::Set(value) => Some((name(column), value.as_deref())),
                    })
                    .collect(),
            },
            PendingRow::Edited { key, cells } => {
                let edited_beside_key = cells
                    .iter()
                    .filter(|cell| !self.columns[cell.column].is_primary_key)
                    .map(|cell| old_value(&self.columns[cell.column], cell.old.as_deref()));
                RowChange::Update {
                    values: cells
                        .iter()
                        .map(|cell| (name(cell.column), cell.new.as_deref()))
                        .collect(),
                    old_values: self.key_values(key).chain(edited_beside_key).collect(),
                }
            }
            PendingRow::Deleted { key } => RowChange::Delete {
                old_values: self.key_values(key).collect(),
            },
        }
    }

    fn key_values<'a>(&'a self, key: &'a RowKey) -> impl Iterator<Item = ColumnValue<'a>> {
        self.columns
            .iter()
            .filter(|column| column.is_primary_key)
            .zip(key)
            .map(|(column, value)| old_value(column, value.as_deref()))
    }

    /// The editor formats JSON, so its layout is no difference.
    fn is_same(&self, column: usize, first: &Option<String>, second: &Option<String>) -> bool {
        if first == second {
            return true;
        }
        let (Some(first), Some(second)) = (first, second) else {
            return false;
        };
        is_json_type(&self.columns[column].type_name)
            && matches!((json::format(first), json::format(second)), (Ok(a), Ok(b)) if a == b)
    }

    fn position(&self, row: &RowRef) -> Option<usize> {
        match row {
            RowRef::New(index) => self
                .rows
                .iter()
                .enumerate()
                .filter(|(_, row)| matches!(row, PendingRow::New(_)))
                .nth(*index)
                .map(|(position, _)| position),
            RowRef::Stored(key) => self.rows.iter().position(|row| row.key() == Some(key)),
        }
    }

    fn push(&mut self, row: PendingRow) {
        self.rows.push(row);
        self.undo.push(UndoStep::Remove);
    }

    fn replace(&mut self, position: Option<usize>, row: PendingRow) {
        let Some(position) = position else {
            return;
        };
        if self.rows[position] == row {
            return;
        }
        let old = std::mem::replace(&mut self.rows[position], row);
        self.undo.push(UndoStep::Replace(position, old));
    }

    fn remove(&mut self, position: Option<usize>) {
        let Some(position) = position else {
            return;
        };
        let old = self.rows.remove(position);
        self.undo.push(UndoStep::Insert(position, old));
    }
}

impl PendingRow {
    fn key(&self) -> Option<&RowKey> {
        match self {
            Self::New(_) => None,
            Self::Edited { key, .. } | Self::Deleted { key } => Some(key),
        }
    }
}

fn old_value<'a>(column: &'a ColumnInfo, value: Option<&'a str>) -> ColumnValue<'a> {
    ColumnValue {
        column: &column.name,
        value,
        has_equality: column.has_equality,
    }
}
