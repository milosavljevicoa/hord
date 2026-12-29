use std::collections::HashMap;

use super::cell_editor::CellTarget;
use super::changes::{NewCell, PendingChanges, PendingRow, RowKey, RowRef};
use super::input::TextInput;
use super::structure::StructurePanel;
use crate::db::{
    ColumnInfo, DbError, PreviewOptions, PreviewPage, RequestId, Sort, SortDirection, TableRef,
};
use crate::sql::Filter;
use crate::ui::grid::{GridState, RowMark};
use crate::ui::viewer::ViewerState;

const DEFAULT_PLACEHOLDER: &str = "<default>";
const UNSET_PLACEHOLDER: &str = "<unset>";

/// The paged rows of one table.
pub(crate) struct Preview {
    pub table: TableRef,
    /// The page on screen. It stays there while another page loads, and after an error.
    pub page: Option<LoadedPage>,
    count: Option<RowCount>,
    pub loading: Option<PageRequest>,
    pub counting: Option<CountRequest>,
    pub error: Option<DbError>,
    /// The text of a filter that is not active, because the user still types it, or because its rows
    /// are loading or failed to load.
    pub filter_draft: Option<FilterDraft>,
    /// Covers the rows while it is there.
    pub structure: Option<StructurePanel>,
}

pub(crate) struct LoadedPage {
    pub number: u64,
    pub columns: Vec<ColumnInfo>,
    /// The filter and the order of these rows.
    pub options: PreviewOptions,
    pub has_next: bool,
    pub estimated_total: Option<u64>,
    pub grid: GridState,
    /// The first rows of the grid that are not in the database.
    new_row_count: usize,
    /// The values in the database of cells that show an edit, by position on the page.
    covered: HashMap<(usize, usize), Option<String>>,
    /// Whether a commit changed the table since the rows were loaded.
    pub is_outdated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PageRequest {
    pub request: RequestId,
    pub options: PreviewOptions,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CountRequest {
    pub request: RequestId,
    pub filter: Option<Filter>,
}

/// An exact count, which is right only for rows with the same filter.
struct RowCount {
    filter: Option<Filter>,
    total: u64,
}

pub(crate) struct FilterDraft {
    pub input: TextInput,
    pub is_editing: bool,
}

impl Preview {
    pub fn new(table: TableRef, loading: PageRequest) -> Self {
        Self {
            table,
            page: None,
            count: None,
            loading: Some(loading),
            counting: None,
            error: None,
            filter_draft: None,
            structure: None,
        }
    }

    pub fn next_page(&self) -> Option<u64> {
        let page = self.page.as_ref()?;
        page.has_next.then_some(page.number + 1)
    }

    pub fn previous_page(&self) -> Option<u64> {
        self.page.as_ref()?.number.checked_sub(1)
    }

    /// The filter and the order that the user asked for last. The page on screen can still differ.
    pub fn requested_options(&self) -> PreviewOptions {
        let loading = self.loading.as_ref().map(|loading| &loading.options);
        let shown = self.page.as_ref().map(|page| &page.options);
        loading.or(shown).cloned().unwrap_or_default()
    }

    /// The exact number of rows with the filter of the page on screen.
    pub fn exact_total(&self) -> Option<u64> {
        let page = self.page.as_ref()?;
        let count = self.count.as_ref()?;
        (count.filter == page.options.filter).then_some(count.total)
    }

    /// Ascending, then descending, then the default order. `None` if there is no column to sort by.
    pub fn options_with_next_sort(&self) -> Option<PreviewOptions> {
        let page = self.page.as_ref()?;
        let column = &page.columns.get(page.grid.selected_column())?.name;
        let options = self.requested_options();
        let current = options.sort.filter(|sort| sort.column == *column);
        let next_direction = match current.map(|sort| sort.direction) {
            None => Some(SortDirection::Ascending),
            Some(SortDirection::Ascending) => Some(SortDirection::Descending),
            Some(SortDirection::Descending) => None,
        };
        Some(PreviewOptions {
            filter: options.filter,
            sort: next_direction.map(|direction| Sort {
                column: column.clone(),
                direction,
            }),
        })
    }

    /// Looks at the structure of the table if that is on screen.
    pub fn view_selected_cell(&self) -> Option<ViewerState> {
        if let Some(panel) = &self.structure {
            let grid = panel.grid()?;
            let column = &grid.columns()[grid.selected_column()];
            return Some(ViewerState::new(column, None, grid.selected_value()?));
        }
        let page = self.page.as_ref()?;
        let value = page.grid.selected_value()?;
        let column = page.columns.get(page.grid.selected_column())?;
        let title = format!("{}.{}", self.table, column.name);
        if let Some(placeholder) = page.grid.selected_placeholder() {
            return Some(ViewerState::placeholder(&title, placeholder));
        }
        Some(ViewerState::new(&title, Some(&column.type_name), value))
    }

    /// Starts with the text that failed, or else with the active filter.
    pub fn edit_filter(&mut self) {
        if let Some(draft) = &mut self.filter_draft {
            draft.is_editing = true;
            return;
        }
        let Some(page) = &self.page else {
            return;
        };
        let active = page.options.filter.as_ref().map_or("", Filter::text);
        self.filter_draft = Some(FilterDraft {
            input: TextInput::new(active),
            is_editing: true,
        });
    }

    pub fn edited_filter(&mut self) -> Option<&mut TextInput> {
        let draft = self.filter_draft.as_mut()?;
        draft.is_editing.then_some(&mut draft.input)
    }

    pub fn discard_filter_draft(&mut self) {
        self.filter_draft = None;
        self.error = None;
    }

    /// Lets the user correct the filter whose rows did not load.
    fn reopen_filter_draft(&mut self) {
        if let Some(draft) = &mut self.filter_draft {
            draft.is_editing = true;
        }
    }

    pub fn loading_cancelled(&mut self, message: &str) {
        self.error = Some(DbError::new(message));
        self.reopen_filter_draft();
    }

    /// The rows on screen and their count no longer match the table.
    pub fn table_changed(&mut self) {
        self.count = None;
        if let Some(page) = &mut self.page {
            page.is_outdated = true;
        }
    }

    /// Rows from before a commit keep what they show, because the database may contain it now.
    pub fn show_changes(&mut self, changes: Option<&PendingChanges>) {
        if let Some(page) = &mut self.page
            && !page.is_outdated
        {
            page.show_changes(changes);
        }
    }

    /// The result must belong to the page that is loading.
    pub fn page_loaded(&mut self, result: Result<PreviewPage, DbError>) {
        let Some(PageRequest { options, .. }) = self.loading.take() else {
            return;
        };
        match result {
            Ok(page) => {
                self.filter_draft.take_if(|draft| !draft.is_editing);
                self.show(page, options);
            }
            Err(error) => {
                self.error = Some(error);
                self.reopen_filter_draft();
            }
        }
    }

    /// The result must belong to the count that is running.
    pub fn rows_counted(&mut self, result: Result<u64, DbError>) {
        let Some(CountRequest { filter, .. }) = self.counting.take() else {
            return;
        };
        match result {
            Ok(total) => self.count = Some(RowCount { filter, total }),
            Err(error) => self.error = Some(error),
        }
    }

    fn show(&mut self, loaded: PreviewPage, options: PreviewOptions) {
        if let Some(current) = &mut self.page
            && loaded.number > current.number
            && loaded.rows.is_empty()
        {
            // The rows of the next page were deleted in the meantime, so this is the last page.
            current.has_next = false;
            return;
        }
        let mut page = LoadedPage::new(loaded, options);
        if let Some(current) = &self.page {
            page.grid.keep_column_of(&current.grid);
            if current.is_outdated && current.number == page.number {
                let row = current.grid.selected_row();
                let row = row.saturating_sub(current.new_row_count);
                page.grid.select_cell(row, page.grid.selected_column());
            }
        }
        self.page = Some(page);
    }
}

impl LoadedPage {
    pub fn new(loaded: PreviewPage, options: PreviewOptions) -> Self {
        let names = loaded.columns.iter().map(|column| column.name.clone());
        let mut grid = GridState::new(names.collect(), loaded.rows);
        if let Some(sort) = &options.sort {
            grid.mark_column(&sort.column, sort_mark(sort.direction));
        }
        Self {
            number: loaded.number,
            columns: loaded.columns,
            options,
            has_next: loaded.has_next,
            estimated_total: loaded.estimated_total,
            grid,
            new_row_count: 0,
            covered: HashMap::new(),
            is_outdated: false,
        }
    }

    /// How many rows come from the database.
    pub fn row_count(&self) -> usize {
        self.grid.rows().len() - self.new_row_count
    }

    pub fn selected_row(&self) -> Option<RowRef> {
        let row = self.grid.selected_row();
        if row < self.new_row_count {
            return Some(RowRef::New(row));
        }
        (row < self.grid.rows().len()).then(|| RowRef::Stored(self.key_of(row)))
    }

    /// The selected cell with its value in the database, or in the new row.
    pub fn selected_cell(&self) -> Option<CellTarget> {
        Some(CellTarget {
            row: self.selected_row()?,
            column: self.grid.selected_column(),
            value: self.grid.selected_value()?.clone(),
        })
    }

    pub fn selected_column(&self) -> Option<&ColumnInfo> {
        self.columns.get(self.grid.selected_column())
    }

    pub fn has_primary_key(&self) -> bool {
        self.columns.iter().any(|column| column.is_primary_key)
    }

    /// Without the values that PostgreSQL makes, and without the key, which must stay unique.
    pub fn duplicate_of_selected_row(&self) -> Option<Vec<NewCell>> {
        let row = self.grid.selected_row();
        let values = self.grid.rows().get(row)?;
        let cells = values.iter().zip(&self.columns).enumerate();
        let duplicate = cells.map(|(index, (value, column))| {
            let is_unset = self.grid.placeholder(row, index).is_some();
            if is_unset || column.is_primary_key || !column.is_writable() {
                NewCell::Unset
            } else {
                NewCell::Set(value.clone())
            }
        });
        Some(duplicate.collect())
    }

    /// Replaces what the grid shows of the changes. The selected row stays selected.
    fn show_changes(&mut self, changes: Option<&PendingChanges>) {
        for ((row, column), value) in std::mem::take(&mut self.covered) {
            let row = row + self.new_row_count;
            self.grid.replace_value(row, column, value);
        }
        let new_rows: Vec<_> = changes
            .into_iter()
            .flat_map(PendingChanges::new_rows)
            .collect();
        let old_count = std::mem::replace(&mut self.new_row_count, new_rows.len());
        // The columns of the table can differ from those at the time of the change.
        let positions: Vec<_> = changes
            .into_iter()
            .flat_map(|changes| &changes.columns)
            .map(|changed| {
                let mut columns = self.columns.iter();
                columns.position(|column| column.name == changed.name)
            })
            .collect();
        self.show_new_rows(old_count, &new_rows, &positions);
        if let Some(changes) = changes {
            self.show_stored_rows(changes, &positions);
        }
    }

    fn show_new_rows(
        &mut self,
        old_count: usize,
        new_rows: &[&[NewCell]],
        positions: &[Option<usize>],
    ) {
        let mut rows = vec![vec![None; self.columns.len()]; new_rows.len()];
        let mut unset = Vec::new();
        for (row, cells) in new_rows.iter().enumerate() {
            for (cell, column) in cells.iter().zip(positions) {
                match (cell, column) {
                    (NewCell::Set(value), Some(column)) => rows[row][*column] = value.clone(),
                    (NewCell::Unset, Some(column)) => unset.push((row, *column)),
                    (_, None) => {}
                }
            }
        }
        self.grid.replace_first_rows(old_count, rows);
        for (row, column) in unset {
            let info = &self.columns[column];
            let placeholder = if info.has_default || info.is_generated {
                DEFAULT_PLACEHOLDER
            } else {
                UNSET_PLACEHOLDER
            };
            self.grid.set_placeholder(row, column, placeholder);
        }
        for row in 0..new_rows.len() {
            self.grid.mark_row(row, RowMark::New);
        }
    }

    fn show_stored_rows(&mut self, changes: &PendingChanges, positions: &[Option<usize>]) {
        let changed_rows = changes.stored_rows();
        for row in self.new_row_count..self.grid.rows().len() {
            match changed_rows.get(&self.key_of(row)) {
                Some(PendingRow::Edited { cells, .. }) => {
                    self.grid.mark_row(row, RowMark::Edited);
                    for cell in cells {
                        if let Some(column) = positions[cell.column] {
                            let old = self.grid.replace_value(row, column, cell.new.clone());
                            self.covered.insert((row - self.new_row_count, column), old);
                        }
                    }
                }
                Some(PendingRow::Deleted { .. }) => self.grid.mark_row(row, RowMark::Deleted),
                Some(PendingRow::New(_)) | None => {}
            }
        }
    }

    /// The key in the database, also while the row shows an edited one.
    fn key_of(&self, row: usize) -> RowKey {
        let values = self.grid.rows()[row].iter().zip(&self.columns).enumerate();
        values
            .filter(|(_, (_, column))| column.is_primary_key)
            .map(|(index, (value, _))| {
                let covered = self.covered.get(&(row - self.new_row_count, index));
                covered.unwrap_or(value).clone()
            })
            .collect()
    }
}

fn sort_mark(direction: SortDirection) -> char {
    match direction {
        SortDirection::Ascending => '▲',
        SortDirection::Descending => '▼',
    }
}
