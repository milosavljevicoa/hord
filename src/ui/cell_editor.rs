use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Style, Stylize};
use ratatui::text::Line;
use ratatui::widgets::{Block, BorderType, Clear, Paragraph, Wrap};

use super::editor::{self, Language};
use super::text::fit;
use crate::app::CellEditor;

const SMALL_WIDTH: u16 = 100;
const SMALL_HEIGHT: u16 = 6;
const ERROR_HEIGHT: u16 = 2;
/// Without this, an empty text would look the same.
const NO_VALUE: &str = " has no value, type and delete to make it an empty text ";

pub fn render(cell_editor: &mut CellEditor, frame: &mut Frame, area: Rect) {
    let area = if cell_editor.is_large() {
        area
    } else {
        area.centered(Constraint::Max(SMALL_WIDTH), Constraint::Max(SMALL_HEIGHT))
    };
    let title = format!(" Edit {} ", cell_editor.title);
    let mode_width = 10;
    let title = fit(&title, area.width.saturating_sub(mode_width)).text;
    let mut block = Block::bordered()
        .border_type(BorderType::Thick)
        .border_style(Style::new().cyan())
        .title(title);
    if !cell_editor.has_value() {
        block = block.title_bottom(NO_VALUE);
    }
    let error_height = if cell_editor.error.is_some() {
        ERROR_HEIGHT
    } else {
        0
    };
    let [error_area, editor_area] =
        Layout::vertical([Constraint::Length(error_height), Constraint::Fill(1)]).areas(area);
    frame.render_widget(Clear, area);
    if let Some(error) = &cell_editor.error {
        let error = Paragraph::new(Line::from(error.as_str()).red()).wrap(Wrap { trim: false });
        frame.render_widget(error, error_area);
    }
    let language = if cell_editor.is_json {
        Language::Json
    } else {
        Language::Plain
    };
    editor::render(
        &mut cell_editor.editor,
        language,
        true,
        block,
        frame,
        editor_area,
    );
}
