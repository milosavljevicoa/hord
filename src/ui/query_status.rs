use std::time::Duration;

use super::text::row_count;
use crate::app::{Execution, ExecutionState, GridContent, QueryResult, Workspace};
use crate::db::Outcome;

/// The state of the latest query, such as `error in statement 3 of 5, 12 ms`.
pub fn text(workspace: &Workspace) -> Option<String> {
    let execution = workspace.execution.as_ref()?;
    let elapsed = elapsed(execution.elapsed);
    let loaded = result_of(workspace, execution)
        .map(|result| format!("{} loaded", row_count(result.grid.rows().len() as u64)));
    let state = match &execution.state {
        ExecutionState::Running => format!("running{}", place(execution, " statement ")),
        ExecutionState::Paused => format!("{}, more available", loaded.unwrap_or_default()),
        ExecutionState::Finished(Outcome::Done { affected }) => {
            let affected = affected.map(|count| format!("{} affected", row_count(count)));
            match affected.or(loaded) {
                Some(rows) => format!("done, {rows}"),
                None => "done".into(),
            }
        }
        ExecutionState::Finished(Outcome::Failed(_)) => {
            format!("error{}", place(execution, " in statement "))
        }
        ExecutionState::Finished(Outcome::Cancelled) => "cancelled".into(),
    };
    Some(format!("{state}, {elapsed}"))
}

fn result_of<'a>(workspace: &'a Workspace, execution: &Execution) -> Option<&'a QueryResult> {
    match &workspace.grid {
        GridContent::Result(result) if result.request == execution.request => Some(result),
        _ => None,
    }
}

/// Nothing if the script has only one statement.
fn place(execution: &Execution, prefix: &str) -> String {
    match execution.script.statements.len() {
        0 | 1 => String::new(),
        count => format!("{prefix}{} of {count}", execution.statement + 1),
    }
}

fn elapsed(duration: Duration) -> String {
    if duration < Duration::from_secs(1) {
        format!("{} ms", duration.as_millis())
    } else {
        format!("{:.1} s", duration.as_secs_f64())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn elapsed_time_is_short() {
        assert_eq!(elapsed(Duration::from_micros(12_900)), "12 ms");
        assert_eq!(elapsed(Duration::from_millis(3_250)), "3.2 s");
        assert_eq!(elapsed(Duration::from_secs(75)), "75.0 s");
    }
}
