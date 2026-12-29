use std::fs::{self, Permissions};
use std::io::{self, ErrorKind, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use super::StoreError;
use super::files::{PRIVATE_FILE, create_folder_of, private_file, replace};

pub const MAX_ENTRIES: usize = 5_000;
const SECRET_WORD: &str = "PASSWORD";

/// One line of the history file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryEntry {
    /// In UTC, such as `2026-12-28T16:42:00Z`.
    pub at: String,
    #[serde(flatten)]
    pub run: StatementRun,
}

/// What happened to a statement that the user ran from the editor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatementRun {
    pub connection: String,
    pub database: String,
    pub sql: String,
    pub status: RunStatus,
    /// Affected, or else loaded until then.
    pub rows: u64,
    pub ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RunStatus {
    Ok,
    Error,
    Cancelled,
}

/// Skips lines that cannot be read. A missing file means an empty history.
pub fn load(path: &Path) -> Result<Vec<HistoryEntry>, StoreError> {
    let contents = match fs::read(path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(StoreError::read(path, error)),
    };
    Ok(contents
        .split(|&byte| byte == b'\n')
        .rev()
        .filter_map(|line| serde_json::from_slice(line).ok())
        .collect())
}

/// Leaves out statements that can contain a password.
pub fn append(path: &Path, runs: &[StatementRun], at: OffsetDateTime) -> Result<(), StoreError> {
    let write_error = |error| StoreError::write(path, error);
    let mut lines = Vec::new();
    for run in runs.iter().filter(|run| !can_hold_password(&run.sql)) {
        lines.push(line(run, at).map_err(write_error)?);
    }
    if lines.is_empty() {
        return Ok(());
    }
    append_lines(path, &lines).map_err(write_error)
}

fn can_hold_password(sql: &str) -> bool {
    sql.to_ascii_uppercase().contains(SECRET_WORD)
}

fn line(run: &StatementRun, at: OffsetDateTime) -> io::Result<String> {
    let entry = HistoryEntry {
        at: at
            .truncate_to_second()
            .format(&Rfc3339)
            .map_err(io::Error::other)?,
        run: run.clone(),
    };
    Ok(serde_json::to_string(&entry)? + "\n")
}

fn append_lines(path: &Path, lines: &[String]) -> io::Result<()> {
    create_folder_of(path)?;
    // A file of its own, because the history file is replaced while it is locked. The lock ends
    // with the process that holds it.
    let lock = private_file()
        .write(true)
        .open(path.with_extension("lock"))?;
    lock.lock()?;

    let mut file = private_file().read(true).append(true).open(path)?;
    file.set_permissions(Permissions::from_mode(PRIVATE_FILE))?;
    let mut contents = Vec::new();
    file.read_to_end(&mut contents)?;
    let old_length = contents.len();
    if contents.last().is_some_and(|&byte| byte != b'\n') {
        contents.push(b'\n');
    }
    contents.extend(lines.iter().flat_map(|line| line.bytes()));

    match start_of_last_lines(&contents, MAX_ENTRIES) {
        0 => file.write_all(&contents[old_length..]),
        start => replace(path, &contents[start..], PRIVATE_FILE),
    }
}

/// The offset of the last `count` lines. Every line must end with a line break.
fn start_of_last_lines(contents: &[u8], count: usize) -> usize {
    contents
        .iter()
        .enumerate()
        .rev()
        .filter(|(_, byte)| **byte == b'\n')
        .nth(count)
        .map_or(0, |(offset, _)| offset + 1)
}

#[cfg(test)]
mod tests {
    use std::thread;

    use tempfile::TempDir;

    use super::*;

    fn at() -> OffsetDateTime {
        OffsetDateTime::from_unix_timestamp_nanos(1_798_476_120_987_654_321).unwrap()
    }

    fn run(sql: &str) -> StatementRun {
        StatementRun {
            connection: "prod".into(),
            database: "app".into(),
            sql: sql.into(),
            status: RunStatus::Ok,
            rows: 42,
            ms: 18,
        }
    }

    fn folder() -> TempDir {
        tempfile::tempdir().unwrap()
    }

    fn statements(path: &Path) -> Vec<String> {
        let entries = load(path).unwrap();
        entries.into_iter().map(|entry| entry.run.sql).collect()
    }

    #[test]
    fn a_line_has_exactly_the_documented_format() {
        let folder = folder();
        let path = folder.path().join("new/folder/history.jsonl");
        append(&path, &[run("SELECT * FROM users")], at()).unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "{\"at\":\"2026-12-28T16:42:00Z\",\"connection\":\"prod\",\"database\":\"app\",\
             \"sql\":\"SELECT * FROM users\",\"status\":\"ok\",\"rows\":42,\"ms\":18}\n"
        );
    }

    #[test]
    fn every_entry_reads_back_newest_first() {
        let folder = folder();
        let path = folder.path().join("history.jsonl");
        assert_eq!(load(&path).unwrap(), []);
        let runs = [RunStatus::Ok, RunStatus::Error, RunStatus::Cancelled].map(|status| {
            let sql = "select '\"\\',\n\t'日本 \u{1}'";
            StatementRun { status, ..run(sql) }
        });
        append(&path, &runs[..1], at()).unwrap();
        append(&path, &runs[1..], at()).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        for (line, status) in text.lines().zip(["ok", "error", "cancelled"]) {
            assert!(line.contains(&format!("\"status\":\"{status}\"")), "{line}");
        }
        let loaded: Vec<_> = load(&path).unwrap().into_iter().map(|e| e.run).collect();
        assert_eq!(loaded, runs.into_iter().rev().collect::<Vec<_>>());
    }

    #[test]
    fn statements_with_a_password_are_left_out() {
        let folder = folder();
        let path = folder.path().join("history.jsonl");
        append(&path, &[run("alter role me PassWord 'x'")], at()).unwrap();
        assert!(!path.exists());
        let runs = [
            "create role a password 'x'",
            "select 1",
            "-- PASSWORD\nselect 2",
        ]
        .map(run);
        append(&path, &runs, at()).unwrap();
        assert_eq!(statements(&path), ["select 1"]);
    }

    #[test]
    fn only_the_last_entries_are_kept() {
        let folder = folder();
        let path = folder.path().join("history.jsonl");
        let runs: Vec<_> = (1..MAX_ENTRIES).map(|n| run(&n.to_string())).collect();
        append(&path, &runs, at()).unwrap();
        append(&path, &[run("a")], at()).unwrap();
        assert_eq!(statements(&path).len(), MAX_ENTRIES);
        append(&path, &[run("b"), run("c")], at()).unwrap();

        let kept = statements(&path);
        assert_eq!(kept.len(), MAX_ENTRIES);
        assert_eq!(kept[..3], ["c", "b", "a"]);
        assert_eq!(kept.last().unwrap(), "3");
        assert_eq!(mode(&path), PRIVATE_FILE);
    }

    fn mode(path: &Path) -> u32 {
        fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn only_the_user_can_read_the_file() {
        let folder = folder();
        let path = folder.path().join("hord/history.jsonl");
        append(&path, &[run("select 1")], at()).unwrap();
        assert_eq!(mode(&path), 0o600);
        fs::set_permissions(&path, Permissions::from_mode(0o644)).unwrap();
        append(&path, &[run("select 2")], at()).unwrap();
        assert_eq!(mode(&path), 0o600);
    }

    #[test]
    fn unreadable_lines_are_skipped_and_never_joined_with_a_new_one() {
        let folder = folder();
        let path = folder.path().join("history.jsonl");
        append(&path, &[run("select 1")], at()).unwrap();
        let mut contents = fs::read(&path).unwrap();
        contents.extend(b"\n{}\nnot json\n\xff\xfe\n{\"at\":\"2026-12-28T16:4");
        fs::write(&path, contents).unwrap();
        append(&path, &[run("select 2")], at()).unwrap();
        assert_eq!(statements(&path), ["select 2", "select 1"]);
    }

    #[test]
    fn unreadable_and_read_only_files_are_errors() {
        let folder = folder();
        let error = load(folder.path()).unwrap_err().to_string();
        assert!(error.contains("cannot read"), "{error}");

        let path = folder.path().join("history.jsonl");
        append(&path, &[run("select 1")], at()).unwrap();
        fs::set_permissions(&path, Permissions::from_mode(0o400)).unwrap();
        let error = append(&path, &[run("select 2")], at()).unwrap_err();
        let error = error.to_string();
        assert!(error.contains("cannot write") && error.contains("history.jsonl"));
        assert_eq!(statements(&path), ["select 1"]);
    }

    #[test]
    fn writers_at_the_same_time_lose_nothing_while_the_file_is_cut() {
        let folder = folder();
        let path = folder.path().join("history.jsonl");
        let old: Vec<_> = (0..MAX_ENTRIES - 50).map(|_| run("old")).collect();
        append(&path, &old, at()).unwrap();
        thread::scope(|scope| {
            for writer in ["a", "b"] {
                let path = &path;
                scope.spawn(move || {
                    for number in 0..50 {
                        append(path, &[run(&format!("{writer}{number}"))], at()).unwrap();
                    }
                });
            }
        });
        let kept = statements(&path);
        assert_eq!(kept.len(), MAX_ENTRIES);
        for writer in ["a", "b"] {
            let own: Vec<_> = kept.iter().filter(|sql| sql.starts_with(writer)).collect();
            let expected: Vec<_> = (0..50).rev().map(|n| format!("{writer}{n}")).collect();
            assert_eq!(own, expected.iter().collect::<Vec<_>>());
        }
    }
}
