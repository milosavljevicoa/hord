use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Stylize;
use ratatui::text::Line;
use ratatui::widgets::{Block, Paragraph, Wrap};

use super::grid;
use super::message::error_lines;
use super::text::fit;
use crate::app::{StructureContent, StructurePanel};
use crate::db::TableRef;

pub fn render(
    panel: &mut StructurePanel,
    table: &TableRef,
    is_focused: bool,
    block: Block,
    frame: &mut Frame,
    area: Rect,
) {
    let title = format!(" {table}: {} ", panel.view.title());
    let block = block.title(fit(&title, area.width).text);
    let inner = block.inner(area);
    frame.render_widget(block, area);

    match &panel.content {
        StructureContent::Loading(_) => {
            frame.render_widget(Line::from("Loading…").dim(), inner);
        }
        StructureContent::Failed(error) => {
            let error = Paragraph::new(error_lines(error)).wrap(Wrap { trim: false });
            frame.render_widget(error, inner);
        }
        StructureContent::Loaded(_) => {
            if let Some(grid) = panel.grid_mut() {
                grid::render(grid, is_focused, inner, frame.buffer_mut());
            }
        }
    }
}
