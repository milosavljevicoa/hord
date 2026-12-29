use ratatui::style::Stylize;
use ratatui::text::Line;

use super::text::fit;
use crate::db::{CommitError, DbError};

const ROLLED_BACK: &str = "Nothing was committed, and all changes are still pending.";
/// How much of a failed statement the message repeats, in terminal cells.
const STATEMENT_WIDTH: u16 = 300;

pub fn error_lines(error: &DbError) -> Vec<Line<'static>> {
    let sqlstate = error.sqlstate.iter().map(|code| format!(" ({code})"));
    let message = error.message.clone() + &sqlstate.collect::<String>();
    let mut lines: Vec<_> = message
        .lines()
        .map(|line| Line::from(line.to_owned()).red())
        .collect();
    let extras = [("Detail", &error.detail), ("Hint", &error.hint)];
    for (title, text) in extras {
        if let Some(text) = text {
            lines.extend(
                format!("{title}: {text}")
                    .lines()
                    .map(|line| Line::from(line.to_owned())),
            );
        }
    }
    lines
}

pub fn commit_error_lines(error: &CommitError) -> Vec<Line<'static>> {
    match error {
        CommitError::Cancelled => {
            vec![Line::from(format!("The commit was cancelled. {ROLLED_BACK}")).yellow()]
        }
        CommitError::Statement { statement, error } => {
            let mut lines = error_lines(error);
            lines.extend([statement_line(statement), Line::from(ROLLED_BACK)]);
            lines
        }
        CommitError::WrongRowCount { statement, rows } => {
            let is_insert = statement.starts_with("INSERT");
            let reason = match rows {
                0 if !is_insert => "The row was changed or deleted by someone else.".to_owned(),
                rows => format!("A statement affected {rows} rows instead of 1."),
            };
            vec![
                Line::from(reason).red(),
                statement_line(statement),
                Line::from(ROLLED_BACK),
            ]
        }
        CommitError::OutcomeUnknown(error) => vec![
            Line::from(
                "The connection was lost during the commit, so its outcome is unknown. Check the \
                 rows before you commit the changes again.",
            )
            .red(),
            Line::from(error.message.clone()),
        ],
    }
}

fn statement_line(statement: &str) -> Line<'static> {
    Line::from(format!(
        "Statement: {}",
        fit(statement, STATEMENT_WIDTH).text
    ))
}
