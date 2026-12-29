use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Position;

use super::workspace::Task;
use super::{App, Panel, Question, Workspace};
use crate::db::DbCommand;

const LINES_PER_WHEEL_STEP: isize = 3;

/// What the user does with the mouse, at the place of the pointer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Gesture {
    Click(Position),
    /// A positive number of lines scrolls down.
    Wheel(Position, isize),
}

impl Gesture {
    fn of(event: MouseEvent) -> Option<Self> {
        let position = Position::new(event.column, event.row);
        match event.kind {
            MouseEventKind::Down(MouseButton::Left) => Some(Self::Click(position)),
            MouseEventKind::ScrollDown => Some(Self::Wheel(position, LINES_PER_WHEEL_STEP)),
            MouseEventKind::ScrollUp => Some(Self::Wheel(position, -LINES_PER_WHEEL_STEP)),
            _ => None,
        }
    }
}

impl App {
    /// The topmost popup gets the event, and nothing below it.
    pub(super) fn handle_mouse(&mut self, event: MouseEvent) -> Vec<DbCommand> {
        let Some(gesture) = Gesture::of(event) else {
            return Vec::new();
        };
        if let Some(help) = &mut self.help {
            if let Gesture::Wheel(_, lines) = gesture {
                help.scroll_by(lines);
            }
        } else if self.is_asking_password() {
            // Only the keyboard answers a prompt.
        } else if let Some(question) = &mut self.question {
            if let Gesture::Wheel(_, lines) = gesture {
                question.scroll_by(lines);
            }
        } else if let Some(popup) = &mut self.recall {
            match gesture {
                Gesture::Click(position) => popup.click(position),
                Gesture::Wheel(_, lines) => popup.scroll_by(lines),
            }
        } else {
            return match gesture {
                Gesture::Click(position) => {
                    self.in_workspace(|workspace| workspace.click(position))
                }
                Gesture::Wheel(position, lines) => {
                    let workspace = self.workspace_mut();
                    let task = workspace.and_then(|workspace| workspace.wheel(position, lines));
                    task.map(|task| self.start_or_ask(task)).unwrap_or_default()
                }
            };
        }
        Vec::new()
    }
}

impl Question {
    /// A click never answers, because a slip could then lose data.
    fn scroll_by(&mut self, lines: isize) {
        match self {
            Self::ReviewChanges(review) => review.view.scroll_by(lines),
            Self::RunDangerous(script) => {
                let lines = i16::try_from(lines).unwrap_or_default();
                // Drawing stops it at the last line.
                script.scroll = script.scroll.saturating_add_signed(lines);
            }
            _ => {}
        }
    }
}

impl Workspace {
    fn click(&mut self, position: Position) -> Option<Task> {
        if let Some(cell_editor) = &mut self.cell_editor {
            cell_editor.editor.click(position);
            return None;
        }
        if self.viewer.is_some() {
            return None;
        }
        if let Some(popup) = &mut self.completion {
            popup.click(position);
            return None;
        }
        let panel = self.areas.panel_at(position)?;
        self.focus = panel;
        match panel {
            Panel::Tree => self.tree.click(position),
            Panel::Editor => self.editor.click(position),
            Panel::Grid => {
                let grid = self.shown_grid_mut()?;
                let (row, column) = grid.cell_at(position)?;
                grid.select_cell(row, column);
                return self.load_rows_near_the_end();
            }
        }
        None
    }

    fn wheel(&mut self, position: Position, lines: isize) -> Option<Task> {
        if let Some(cell_editor) = &mut self.cell_editor {
            cell_editor.editor.scroll_by(lines);
            return None;
        }
        if let Some(viewer) = &mut self.viewer {
            viewer.scroll_by(lines);
            return None;
        }
        if let Some(popup) = &mut self.completion {
            popup.scroll_by(lines);
            return None;
        }
        match self.areas.panel_at(position)? {
            Panel::Tree => self.tree.scroll_by(lines),
            Panel::Editor => self.editor.scroll_by(lines),
            Panel::Grid => {
                self.shown_grid_mut()?.scroll_by(lines);
                return self.load_rows_near_the_end();
            }
        }
        None
    }
}
