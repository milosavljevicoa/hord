use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Style, Stylize};
use ratatui::text::Line;
use ratatui::widgets::{Clear, Paragraph, Wrap};

use super::hints;
use super::input;
use super::popup;
use super::text::fit;
use super::theme;
use crate::app::{DraftState, Entry, EntryList, FavoriteDraft, Hint, RecallPopup};
use crate::store::{Favorite, HistoryEntry, RunStatus};

const LIST_WIDTH: u16 = 116;
const ROWS_AROUND_LIST: u16 = 2;
const MESSAGE_HEIGHT: u16 = 3;
const CONNECTION_WIDTH: usize = 24;
const FAVORITE_NAME_WIDTH: usize = 30;
/// Such as `2026-12-28 16:42`.
const MINUTE_LENGTH: usize = 16;

pub fn render(recall: &mut RecallPopup, frame: &mut Frame, area: Rect) {
    let hints = recall.key_context().hints(None);
    match recall {
        RecallPopup::History(list) => {
            let texts = ListTexts {
                title: " History (times in UTC) ",
                empty: "No statement ran yet.",
            };
            entry_list(list, &texts, history_row, &hints, frame, area);
        }
        RecallPopup::Favorites(list) => {
            let texts = ListTexts {
                title: " Favorites ",
                empty: "No favorites yet. Ctrl-S in the editor saves one.",
            };
            entry_list(list, &texts, favorite_row, &hints, frame, area);
        }
        RecallPopup::SaveFavorite(draft) => favorite_name(draft, &hints, frame, area),
    }
}

struct ListTexts {
    title: &'static str,
    empty: &'static str,
}

fn entry_list<T: Entry>(
    list: &mut EntryList<T>,
    texts: &ListTexts,
    row_text: fn(&T) -> String,
    hints: &[Hint],
    frame: &mut Frame,
    area: Rect,
) {
    let height = area.height.saturating_sub(2 * ROWS_AROUND_LIST);
    let area = area.centered(Constraint::Max(LIST_WIDTH), Constraint::Length(height));
    let block = theme::block(true).title(theme::title(texts.title, true));
    let message = message(list, texts.empty);
    let message_height = if message.is_some() { MESSAGE_HEIGHT } else { 0 };
    let is_filtered = list.filter.is_editing || !list.filter.input.text().is_empty();
    let [rows_area, message_area, filter_area, hints_area] = Layout::vertical([
        Constraint::Fill(1),
        Constraint::Length(message_height),
        Constraint::Length(is_filtered.into()),
        Constraint::Length(1),
    ])
    .areas(block.inner(area));
    frame.render_widget(Clear, area);
    frame.render_widget(block, area);

    let selected = list.selected();
    list.view.show(rows_area, selected, list.match_count());
    let visible = list.matching_entries().enumerate().skip(list.view.offset);
    for (line, (index, entry)) in rows_area.rows().zip(visible) {
        let text = fit(&row_text(entry), line.width).text;
        let style = if index == selected {
            theme::selected(true)
        } else {
            Style::new()
        };
        frame.render_widget(Line::from(text).style(style), line);
    }
    if let Some(message) = message {
        frame.render_widget(
            Paragraph::new(message).wrap(Wrap { trim: false }),
            message_area,
        );
    }
    if is_filtered {
        let filter = &list.filter;
        let line = input::line("/", &filter.input, filter.is_editing, filter_area.width);
        frame.render_widget(line, filter_area);
    }
    let hints = hints::line(hints, hints_area.width.into());
    frame.render_widget(hints, hints_area);
}

fn message<T: Entry>(list: &EntryList<T>, empty: &'static str) -> Option<Line<'static>> {
    if let Some(error) = &list.error {
        return Some(Line::from(error.clone()).red());
    }
    let text = if list.is_loading {
        "Loading…"
    } else if !list.has_entries() {
        empty
    } else if list.match_count() == 0 {
        "Nothing matches."
    } else {
        return None;
    };
    Some(Line::from(text).dim())
}

fn history_row(entry: &HistoryEntry) -> String {
    let run = &entry.run;
    let minute: String = entry.at.chars().take(MINUTE_LENGTH).collect();
    let status = match run.status {
        RunStatus::Ok => "ok",
        RunStatus::Error => "error",
        RunStatus::Cancelled => "cancelled",
    };
    let place = column(
        &format!("{}/{}", run.connection, run.database),
        CONNECTION_WIDTH,
    );
    let minute = minute.replace('T', " ");
    format!("{minute}  {place}  {status:<9}  {}", run.sql)
}

fn favorite_row(favorite: &Favorite) -> String {
    let name = column(&favorite.name, FAVORITE_NAME_WIDTH);
    format!("{name}  {}", favorite.sql)
}

/// Cut or filled to exactly this width.
fn column(text: &str, width: usize) -> String {
    let fitted = fit(text, width as u16);
    let missing = width - usize::from(fitted.width);
    fitted.text + &" ".repeat(missing)
}

fn favorite_name(draft: &FavoriteDraft, hints: &[Hint], frame: &mut Frame, area: Rect) {
    let prefix = "Name: ";
    let mut lines = vec![input::line(
        prefix,
        &draft.name,
        draft.state != DraftState::Saving,
        area.width.min(popup::WIDTH).saturating_sub(2),
    )];
    if let DraftState::Refused(reason) = &draft.state {
        lines.push(Line::from(reason.clone()).red());
    }
    lines.push(Line::default());
    lines.extend(popup::keys_lines(hints, area));
    popup::render("Save as favorite", lines, frame, area);
}
