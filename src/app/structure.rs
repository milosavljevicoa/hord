use crate::db::{DbError, Listing, RequestId, TableStructure};
use crate::ui::grid::GridState;

/// What a preview shows instead of its rows.
pub(crate) struct StructurePanel {
    pub view: StructureView,
    pub content: StructureContent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StructureView {
    Columns,
    Constraints,
    ForeignKeys,
    Indexes,
}

pub(crate) enum StructureContent {
    Loading(RequestId),
    Loaded(Box<StructureGrids>),
    Failed(DbError),
}

pub(crate) struct StructureGrids {
    columns: GridState,
    constraints: GridState,
    foreign_keys: GridState,
    indexes: GridState,
}

impl StructureView {
    pub fn title(self) -> &'static str {
        match self {
            Self::Columns => "columns",
            Self::Constraints => "constraints",
            Self::ForeignKeys => "foreign keys",
            Self::Indexes => "indexes",
        }
    }

    /// `None` after the last one, where the rows follow.
    fn next(self) -> Option<Self> {
        match self {
            Self::Columns => Some(Self::Constraints),
            Self::Constraints => Some(Self::ForeignKeys),
            Self::ForeignKeys => Some(Self::Indexes),
            Self::Indexes => None,
        }
    }
}

impl StructurePanel {
    pub fn new(request: RequestId) -> Self {
        Self {
            view: StructureView::Columns,
            content: StructureContent::Loading(request),
        }
    }

    pub fn into_next(self) -> Option<Self> {
        let view = self.view.next()?;
        Some(Self { view, ..self })
    }

    pub fn loading(&self) -> Option<RequestId> {
        match self.content {
            StructureContent::Loading(request) => Some(request),
            StructureContent::Loaded(_) | StructureContent::Failed(_) => None,
        }
    }

    pub fn loaded(&mut self, result: Result<TableStructure, DbError>) {
        self.content = match result {
            Ok(structure) => StructureContent::Loaded(Box::new(structure.into())),
            Err(error) => StructureContent::Failed(error),
        };
    }

    pub fn grid(&self) -> Option<&GridState> {
        let StructureContent::Loaded(grids) = &self.content else {
            return None;
        };
        Some(match self.view {
            StructureView::Columns => &grids.columns,
            StructureView::Constraints => &grids.constraints,
            StructureView::ForeignKeys => &grids.foreign_keys,
            StructureView::Indexes => &grids.indexes,
        })
    }

    pub fn grid_mut(&mut self) -> Option<&mut GridState> {
        let StructureContent::Loaded(grids) = &mut self.content else {
            return None;
        };
        Some(match self.view {
            StructureView::Columns => &mut grids.columns,
            StructureView::Constraints => &mut grids.constraints,
            StructureView::ForeignKeys => &mut grids.foreign_keys,
            StructureView::Indexes => &mut grids.indexes,
        })
    }
}

impl From<TableStructure> for StructureGrids {
    fn from(structure: TableStructure) -> Self {
        let grid = |listing: Listing| GridState::new(listing.columns, listing.rows);
        Self {
            columns: grid(structure.columns),
            constraints: grid(structure.constraints),
            foreign_keys: grid(structure.foreign_keys),
            indexes: grid(structure.indexes),
        }
    }
}
