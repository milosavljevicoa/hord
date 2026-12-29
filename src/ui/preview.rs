use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Stylize;
use ratatui::text::Line;
use ratatui::widgets::{Block, Paragraph, Wrap};

use super::message::error_lines;
use super::text::{fit, with_thousands_separators};
use super::{grid, input, structure};
use crate::app::{LoadedPage, Preview, TextInput};
use crate::db::PAGE_SIZE;

const FILTER_PREFIX: &str = "Filter: ";
const ERROR_HEIGHT: u16 = 4;
const UNITS: [(u64, char); 3] = [(1_000_000_000, 'B'), (1_000_000, 'M'), (1_000, 'K')];

pub fn render(
    preview: &mut Preview,
    is_focused: bool,
    block: Block,
    frame: &mut Frame,
    area: Rect,
) {
    if let Some(panel) = &mut preview.structure {
        return structure::render(panel, &preview.table, is_focused, block, frame, area);
    }
    let title = format!(" {} ", preview.table);
    let mut block = block.title(fit(&title, area.width).text);
    if let Some(page) = &preview.page {
        let position = position(page, preview.exact_total());
        block = block.title_bottom(Line::from(format!(" {position} ")).dim().right_aligned());
    }
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let error = preview.error.as_ref().map(error_lines).unwrap_or_default();
    let error_height = match (&preview.page, error.is_empty()) {
        (_, true) => 0,
        (Some(_), false) => ERROR_HEIGHT,
        (None, false) => inner.height,
    };
    let filter = filter_line(preview, inner.width);
    let [filter_area, error_area, rows_area] = Layout::vertical([
        Constraint::Length(filter.is_some().into()),
        Constraint::Length(error_height),
        Constraint::Fill(1),
    ])
    .areas(inner);
    frame.render_widget(filter, filter_area);
    frame.render_widget(Paragraph::new(error).wrap(Wrap { trim: false }), error_area);
    match &mut preview.page {
        Some(page) => grid::render(&mut page.grid, is_focused, rows_area, frame.buffer_mut()),
        None if preview.loading.is_some() => {
            frame.render_widget(Line::from("Loading…").dim(), rows_area);
        }
        None => {}
    }
}

/// The text that the user typed last, or else the active filter.
fn filter_line(preview: &Preview, width: u16) -> Option<Line<'static>> {
    if let Some(draft) = &preview.filter_draft {
        let line = input::line(FILTER_PREFIX, &draft.input, draft.is_editing, width);
        return Some(line);
    }
    let active = preview.page.as_ref()?.options.filter.as_ref()?;
    let text = TextInput::new(active.text());
    Some(input::line(FILTER_PREFIX, &text, false, width))
}

fn position(page: &LoadedPage, exact_total: Option<u64>) -> String {
    let row_count = page.row_count() as u64;
    if row_count == 0 {
        return "0 rows".into();
    }
    let rows_before = page.number * PAGE_SIZE;
    let last = rows_before + row_count;
    let total = match (exact_total, page.estimated_total) {
        (Some(total), _) => with_thousands_separators(total),
        // An old estimate can be lower than the number of rows already seen.
        (None, Some(estimate)) => format!("~{}", shortened(estimate.max(last))),
        (None, None) => "?".into(),
    };
    format!("{}–{last} of {total}", rows_before + 1)
}

fn shortened(count: u64) -> String {
    let Some((size, letter)) = UNITS.into_iter().find(|(size, _)| count >= *size) else {
        return count.to_string();
    };
    let whole = count / size;
    match count % size / (size / 10) {
        0 => format!("{whole}{letter}"),
        tenths => format!("{whole}.{tenths}{letter}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{PreviewOptions, PreviewPage};

    fn page(number: u64, row_count: usize, estimated_total: Option<u64>) -> LoadedPage {
        let page = PreviewPage {
            number,
            columns: Vec::new(),
            rows: vec![Vec::new(); row_count],
            has_next: false,
            estimated_total,
        };
        LoadedPage::new(page, PreviewOptions::default())
    }

    #[test]
    fn position_shows_the_best_known_total() {
        assert_eq!(
            position(&page(0, 200, Some(1_234_567)), None),
            "1–200 of ~1.2M"
        );
        assert_eq!(position(&page(0, 200, None), None), "1–200 of ?");
        assert_eq!(
            position(&page(1, 150, Some(5)), Some(1_234_567)),
            "201–350 of 1,234,567"
        );
        assert_eq!(position(&page(1, 150, Some(5)), None), "201–350 of ~350");
        assert_eq!(position(&page(0, 0, Some(0)), None), "0 rows");
    }

    #[test]
    fn estimates_are_short() {
        let cases = [
            (0, "0"),
            (999, "999"),
            (1_000, "1K"),
            (999_999, "999.9K"),
            (1_000_000, "1M"),
            (2_500_000_000, "2.5B"),
        ];
        for (count, expected) in cases {
            assert_eq!(shortened(count), expected);
        }
    }
}
