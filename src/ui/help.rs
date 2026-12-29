use ratatui::Frame;
use ratatui::layout::{Constraint, Rect};
use ratatui::widgets::Clear;

use super::viewer::{self, ViewerState};
use crate::app::Hint;

const WIDTH: u16 = 90;
const BORDERS: usize = 2;

pub fn render(help: &mut ViewerState, hints: &[Hint], frame: &mut Frame, area: Rect) {
    let height = u16::try_from(help.text_line_count() + BORDERS).unwrap_or(u16::MAX);
    let area = area.centered(Constraint::Max(WIDTH), Constraint::Max(height));
    frame.render_widget(Clear, area);
    viewer::render(help, hints, frame, area);
}
