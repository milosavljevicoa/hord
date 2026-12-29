use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Style, Stylize};
use ratatui::text::{Line, Span};

use super::hints::{self, GAP};
use super::text::row_count;
use super::{query_status, theme};
use crate::app::{CommitState, ExecutionState, Hint, Link, Workspace, change_count};
use crate::db::{Outcome, TransactionStatus};

pub fn render(
    label: &str,
    link: &Link,
    workspace: &Workspace,
    hints: &[Hint],
    frame: &mut Frame,
    area: Rect,
) {
    let mut parts = Vec::new();
    // First, so that a narrow terminal never cuts it off.
    if workspace.read_only {
        parts.push(vec![Span::from("READ-ONLY").yellow().bold()]);
    }
    let light = match link {
        Link::Up => Span::from("● ").green(),
        Link::Connecting { .. } | Link::AskingPassword { .. } => Span::from("○ ").yellow(),
        Link::Down(_) => Span::from("○ ").red(),
    };
    parts.push(vec![light, Span::from(label.to_owned())]);
    parts.push(vec![muted(workspace.database.clone())]);
    match link {
        Link::Up => parts.extend(activities(workspace).into_iter().map(|part| vec![part])),
        Link::Connecting { .. } | Link::AskingPassword { .. } => {
            parts.push(vec![Span::from("connecting").yellow()]);
        }
        Link::Down(_) => parts.push(vec![Span::from("disconnected").red()]),
    }

    let mut state = Line::from(" ");
    for part in parts {
        state.extend(part);
        state.push_span(GAP);
    }
    let margin = 1;
    let space = usize::from(area.width).saturating_sub(state.width() + margin);
    let mut hints = hints::line(hints, space);
    hints.push_span(" ");
    let [state_area, hints_area] = Layout::horizontal([
        Constraint::Fill(1),
        Constraint::Length(hints.width() as u16),
    ])
    .areas(area);
    frame.render_widget(state, state_area);
    frame.render_widget(hints, hints_area);
}

fn activities(workspace: &Workspace) -> Vec<Span<'static>> {
    let transaction = match workspace.transaction {
        TransactionStatus::None => None,
        TransactionStatus::Open => Some(Span::from("IN TRANSACTION").yellow().bold()),
        TransactionStatus::Failed => Some(Span::from("TRANSACTION FAILED").red().bold()),
    };
    let pending = workspace
        .pending_changes()
        .map(|changes| Span::from(format!("{} pending", change_count(changes.len()))).yellow());
    let committed = match workspace.commit {
        CommitState::Done { rows } => {
            Some(Span::from(format!("committed, {} affected", row_count(rows))).green())
        }
        CommitState::None | CommitState::Running(_) | CommitState::Failed(_) => None,
    };
    let query =
        query_status::text(workspace).map(|text| Span::styled(text, query_style(workspace)));
    let mut activities = vec![
        workspace.copied.clone().map(muted),
        committed,
        query,
        workspace.activity().map(muted),
    ];
    if activities.iter().all(Option::is_none) {
        activities.push(Some(muted("idle".into())));
    }
    [transaction, pending]
        .into_iter()
        .chain(activities)
        .flatten()
        .collect()
}

fn query_style(workspace: &Workspace) -> Style {
    match workspace
        .execution
        .as_ref()
        .map(|execution| &execution.state)
    {
        Some(ExecutionState::Running) => theme::accent(),
        Some(ExecutionState::Finished(Outcome::Failed(_))) => Style::new().red(),
        _ => theme::muted(),
    }
}

fn muted(text: String) -> Span<'static> {
    Span::styled(text, theme::muted())
}
