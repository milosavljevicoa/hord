use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Stylize;
use ratatui::text::Line;

use super::text::row_count;
use super::{hints, query_status};
use crate::app::{CommitState, Hint, Link, Workspace, change_count};
use crate::db::TransactionStatus;

const SEPARATOR: &str = " │ ";

pub fn render(
    label: &str,
    link: &Link,
    workspace: &Workspace,
    hints: &[Hint],
    frame: &mut Frame,
    area: Rect,
) {
    // First, so that a narrow terminal never cuts it off.
    let mode = workspace.read_only.then(|| "READ-ONLY".to_owned());
    let mut parts: Vec<_> = mode.into_iter().collect();
    parts.extend([label.to_owned(), workspace.database.clone()]);
    match link {
        Link::Up => parts.extend(activities(workspace)),
        Link::Connecting { .. } | Link::AskingPassword { .. } => parts.push("connecting".into()),
        Link::Down(_) => parts.push("disconnected".into()),
    }
    let state = format!(" {}{SEPARATOR}", parts.join(SEPARATOR));
    let space = usize::from(area.width).saturating_sub(Line::from(state.as_str()).width());
    let line = Line::from(state + &hints::line(hints, space));
    frame.render_widget(line.reversed(), area);
}

fn activities(workspace: &Workspace) -> Vec<String> {
    let transaction = match workspace.transaction {
        TransactionStatus::None => None,
        TransactionStatus::Open => Some("IN TRANSACTION".to_owned()),
        TransactionStatus::Failed => Some("TRANSACTION FAILED".to_owned()),
    };
    let committed = match workspace.commit {
        CommitState::Done { rows } => Some(format!("committed, {} affected", row_count(rows))),
        CommitState::None | CommitState::Running(_) | CommitState::Failed(_) => None,
    };
    let mut activities = vec![
        workspace.copied.clone(),
        committed,
        query_status::text(workspace),
        workspace.activity(),
    ];
    if activities.iter().all(Option::is_none) {
        activities.push(Some("idle".into()));
    }
    let pending = workspace
        .pending_changes()
        .map(|changes| format!("{} pending", change_count(changes.len())));
    [transaction, pending]
        .into_iter()
        .chain(activities)
        .flatten()
        .collect()
}
