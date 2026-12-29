use std::borrow::Cow;
use std::time::Duration;

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Stylize;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Clear, Paragraph, Wrap};

use super::message::error_lines;
use super::text::fit;
use super::viewer;
use super::{above_last_line, hints};
use crate::app::{DangerousScript, Hint, KeyContext, Leaving, LeavingQuestion, Question};
use crate::db::{DbError, Password};

pub(super) const WIDTH: u16 = 70;
const HEIGHT: u16 = 10;
/// For SQL, which is hard to read in short lines.
const WIDE_WIDTH: u16 = 100;
const MAX_MASK_LENGTH: usize = 40;
const MAX_NAME_WIDTH: u16 = 120;

pub fn connecting(label: &str, elapsed: Duration, hints: &[Hint], frame: &mut Frame, area: Rect) {
    let mut lines = vec![
        Line::from(format!("Connecting to {label}… {}s", elapsed.as_secs())),
        Line::default(),
    ];
    lines.extend(keys_lines(hints, area));
    render("Connecting", lines, frame, area);
}

pub fn failed(label: &str, error: &DbError, hints: &[Hint], frame: &mut Frame, area: Rect) {
    let mut lines = vec![Line::from(format!("Not connected to {label}."))];
    lines.extend(error_lines(error));
    lines.push(Line::default());
    lines.extend(keys_lines(hints, area));
    render("Connection failed", lines, frame, area);
}

pub fn password(
    label: &str,
    input: &Password,
    error: Option<&DbError>,
    frame: &mut Frame,
    area: Rect,
) {
    let mask = "•".repeat(input.char_count().min(MAX_MASK_LENGTH));
    let mut lines = error.map(error_lines).unwrap_or_default();
    lines.extend([
        Line::from(vec![
            Span::from(format!("Password for {label}: ")),
            Span::from(mask),
            Span::from(" ").reversed(),
        ]),
        Line::default(),
    ]);
    lines.extend(keys_lines(&KeyContext::Password.hints(None), area));
    render("Password", lines, frame, area);
}

pub fn question(question: &mut Question, frame: &mut Frame, area: Rect) {
    let hints = question.key_context().hints(None);
    let (title, reason): (_, Cow<str>) = match question {
        Question::RunDangerous(script) => return dangerous_script(script, &hints, frame, area),
        Question::LeaveChanges(question) => return leave_changes(question, &hints, frame, area),
        Question::ReviewChanges(review) => {
            let area = above_last_line(area);
            frame.render_widget(Clear, area);
            return viewer::render(&mut review.view, &hints, frame, area);
        }
        Question::QuitDuringCommit => (
            "Quit?",
            "The changes are being committed. If you quit now, you will not know whether that \
             succeeded."
                .into(),
        ),
        Question::Quit => (
            "Quit?",
            "A transaction is open. If you quit, its changes are lost.".into(),
        ),
        Question::Reconnect => (
            "Reconnect?",
            "The connection was lost while a transaction was open. After you reconnect, its \
             uncommitted changes are gone."
                .into(),
        ),
        Question::OverwriteFavorite { name } => (
            "Overwrite?",
            format!("A favorite named \"{}\" already exists.", short(name)).into(),
        ),
        Question::DeleteFavorite { name } => (
            "Delete?",
            format!("The favorite \"{}\" will be deleted.", short(name)).into(),
        ),
    };
    let mut lines = vec![Line::from(reason), Line::default()];
    lines.extend(keys_lines(&hints, area));
    render(title, lines, frame, area);
}

fn leave_changes(question: &LeavingQuestion, hints: &[Hint], frame: &mut Frame, area: Rect) {
    let title = match question.leaving {
        Leaving::Quit => "Quit?",
        Leaving::OpenTable(_) => "Open another table?",
        Leaving::Reconnect => "Reconnect?",
    };
    let mut reason = format!("Not committed yet: {}.", question.changes);
    if !question.can_commit {
        reason += " Reconnect with R to commit.";
    }
    let mut lines = vec![Line::from(reason), Line::default()];
    lines.extend(keys_lines(hints, area));
    render(title, lines, frame, area);
}

fn short(name: &str) -> String {
    fit(name, MAX_NAME_WIDTH).text
}

/// Shows whole statements, because a part that the user cannot see could be the dangerous one.
fn dangerous_script(script: &mut DangerousScript, hints: &[Hint], frame: &mut Frame, area: Rect) {
    let mut lines = Vec::new();
    for statement in &script.statements {
        lines.extend(statement.dangers.iter().map(|danger| {
            let reason = danger.to_string().replace('\n', " ");
            Line::from(reason).yellow()
        }));
        lines.extend(statement.text.lines().map(|line| {
            // The terminal library drops tabs, which would join words.
            Line::from(format!("  {}", line.replace('\t', "    ")))
        }));
        lines.push(Line::default());
    }
    let body = Paragraph::new(lines).wrap(Wrap { trim: false });

    let block_height = 2;
    let answers_height = 1;
    let width = area.width.min(WIDE_WIDTH);
    let body_height = u16::try_from(body.line_count(width.saturating_sub(2))).unwrap_or(u16::MAX);
    let height = body_height.saturating_add(block_height + answers_height);
    let area = area.centered(Constraint::Length(width), Constraint::Max(height));
    let title = match script.statements.len() {
        1 => " Run a dangerous statement? ".to_owned(),
        count => format!(" Run {count} dangerous statements? "),
    };
    let block = Block::bordered().title(title);
    let [body_area, answers_area] =
        Layout::vertical([Constraint::Fill(1), Constraint::Length(answers_height)])
            .areas(block.inner(area));

    let last_scroll = body_height.saturating_sub(body_area.height);
    script.scroll = script.scroll.min(last_scroll);
    let answers = hints::line(hints, answers_area.width.into());
    frame.render_widget(Clear, area);
    frame.render_widget(block, area);
    frame.render_widget(body.scroll((script.scroll, 0)), body_area);
    frame.render_widget(Line::from(answers).dim(), answers_area);
}

/// In the small popup that `render` draws on this area.
pub(super) fn keys_lines(hints: &[Hint], area: Rect) -> impl Iterator<Item = Line<'static>> {
    let width = area.width.min(WIDTH).saturating_sub(2);
    let lines = hints::lines(hints, width.into());
    lines.into_iter().map(|line| Line::from(line).dim())
}

pub(super) fn render(title: &str, lines: Vec<Line>, frame: &mut Frame, area: Rect) {
    let area = area.centered(Constraint::Max(WIDTH), Constraint::Max(HEIGHT));
    let block = Block::bordered().title(format!(" {title} "));
    frame.render_widget(Clear, area);
    frame.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .block(block),
        area,
    );
}
