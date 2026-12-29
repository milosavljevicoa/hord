use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use thiserror::Error;
use toml::{Table, Value};

use super::ConnectionSpec;
use crate::db::target::ConnectTarget;

const READABLE_BY_OTHERS: u32 = 0o044;

#[derive(Debug, Default, PartialEq)]
pub struct Config {
    /// Sorted by name.
    pub connections: Vec<ConnectionSpec>,
    pub warning: Option<String>,
}

/// Messages name keys but never quote values, because a value can hold a password.
#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("cannot read {}: {source}", .path.display())]
    Read { path: PathBuf, source: io::Error },
    #[error("invalid TOML in {} at line {line}: {message}", .path.display())]
    Syntax {
        path: PathBuf,
        line: usize,
        message: String,
    },
    #[error("invalid configuration in {}: {problem}", .path.display())]
    Invalid { path: PathBuf, problem: String },
}

/// A missing file means no saved connections.
pub fn load(path: &Path) -> Result<Config, ConfigError> {
    let read_error = |source| ConfigError::Read {
        path: path.to_owned(),
        source,
    };
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Config::default()),
        Err(error) => return Err(read_error(error)),
    };
    let table = parse_toml(&text, path)?;
    let entries = parse_connections(table).map_err(|problem| ConfigError::Invalid {
        path: path.to_owned(),
        problem,
    })?;

    let holds_password = entries.iter().any(|entry| entry.target.has_password());
    let mode = fs::metadata(path).map_err(read_error)?.permissions().mode();
    let exposed = holds_password && mode & READABLE_BY_OTHERS != 0;
    Ok(Config {
        connections: entries.into_iter().map(|entry| entry.spec).collect(),
        warning: exposed.then(|| {
            format!(
                "Other users can read a password in {}. Set the file mode to 600.",
                path.display()
            )
        }),
    })
}

/// The `Display` output of a TOML error quotes the source line, so only its message is used.
fn parse_toml(text: &str, path: &Path) -> Result<Table, ConfigError> {
    text.parse::<Table>().map_err(|error| {
        let offset = error.span().map_or(0, |span| span.start);
        ConfigError::Syntax {
            path: path.to_owned(),
            line: line_number(text, offset),
            message: error.message().to_owned(),
        }
    })
}

pub(crate) fn line_number(text: &str, offset: usize) -> usize {
    text.bytes().take(offset).filter(|&b| b == b'\n').count() + 1
}

struct Entry {
    spec: ConnectionSpec,
    target: ConnectTarget,
}

fn parse_connections(root: Table) -> Result<Vec<Entry>, String> {
    let mut connections = Table::new();
    for (key, value) in root {
        match (key.as_str(), value) {
            ("connections", Value::Table(table)) => connections = table,
            ("connections", _) => return Err("`connections` must be a table".to_owned()),
            _ => return Err(format!("unknown key `{key}`; expected `connections`")),
        }
    }
    connections
        .into_iter()
        .map(|(name, value)| parse_entry(name, value))
        .collect()
}

fn parse_entry(name: String, value: Value) -> Result<Entry, String> {
    let in_entry = |problem: &str| format!("`connections.{name}` {problem}");

    let Value::Table(fields) = value else {
        return Err(in_entry("must be a table with a `url`"));
    };
    let mut url = None;
    let mut read_only = false;
    for (key, value) in fields {
        match (key.as_str(), value) {
            ("url", Value::String(text)) => url = Some(text),
            ("url", _) => return Err(in_entry("needs a string for `url`")),
            ("read_only", Value::Boolean(flag)) => read_only = flag,
            ("read_only", _) => return Err(in_entry("needs true or false for `read_only`")),
            _ => {
                return Err(in_entry(&format!(
                    "has an unknown key `{key}`; expected `url` or `read_only`"
                )));
            }
        }
    }
    let url = url.ok_or_else(|| in_entry("has no `url`"))?;
    let target = ConnectTarget::parse(&url)
        .map_err(|error| in_entry(&format!("has an invalid URL: {error}")))?;
    Ok(Entry {
        spec: ConnectionSpec {
            name: Some(name),
            url,
            read_only,
        },
        target,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn load_text(text: &str, mode: u32) -> Result<Config, ConfigError> {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("config.toml");
        fs::write(&path, text).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
        load(&path)
    }

    fn error_message(text: &str) -> String {
        let message = load_text(text, 0o600).unwrap_err().to_string();
        assert!(message.contains("config.toml"), "{message}");
        assert!(!message.contains("secret"), "{message}");
        message
    }

    #[test]
    fn reads_connections_sorted_by_name() {
        let config = load_text(
            r#"
            [connections.prod]
            url = "postgres://me@db.example.com/app"
            read_only = true

            [connections.local]
            url = "postgres://me@localhost/app"
            "#,
            0o600,
        )
        .unwrap();
        let summary: Vec<_> = config
            .connections
            .iter()
            .map(|spec| (spec.label(), spec.read_only))
            .collect();
        assert_eq!(summary, [("local".into(), false), ("prod".into(), true)]);
        assert_eq!(config.warning, None);
    }

    #[test]
    fn missing_file_means_no_connections() {
        let config = load(Path::new("/nonexistent/config.toml")).unwrap();
        assert_eq!(config, Config::default());
    }

    #[test]
    fn unreadable_file_is_an_error() {
        let folder = tempfile::tempdir().unwrap();
        let message = load(folder.path()).unwrap_err().to_string();
        assert!(message.contains("cannot read"), "{message}");
    }

    #[test]
    fn invalid_toml_names_the_line_without_quoting_it() {
        let message = error_message("[connections.a]\nurl = \"postgres://me:secret@host");
        assert!(message.contains("line 2"), "{message}");
        error_message("[connections.a]\nurl = postgres://me:secret@host/db");
        error_message("[connections.a]\nurl = \"x\"\nurl = \"postgres://me:secret@host\"");
    }

    #[test]
    fn unknown_keys_are_named() {
        assert!(error_message("[servers.a]\nurl = 'x'").contains("unknown key `servers`"));
        let message = error_message("[connections.a]\nurl = 'postgres://h/d'\nport = 1");
        assert!(message.contains("`connections.a`"), "{message}");
        assert!(message.contains("unknown key `port`"), "{message}");
    }

    #[test]
    fn wrong_types_are_named_without_their_values() {
        assert!(error_message("connections = 'secret'").contains("must be a table"));
        let message = error_message("[connections]\nprod = 'postgres://me:secret@h/d'");
        assert!(message.contains("`connections.prod` must be"), "{message}");
        assert!(error_message("[connections.a]\nurl = 1").contains("string for `url`"));
        let message = error_message("[connections.a]\nurl = 'x'\nread_only = 'secret'");
        assert!(message.contains("true or false"), "{message}");
    }

    #[test]
    fn missing_and_invalid_urls_name_the_connection() {
        assert!(error_message("[connections.a]\nread_only = true").contains("has no `url`"));
        let message = error_message("[connections.a]\nurl = 'mysql://me:secret@h/d'");
        assert!(message.contains("`connections.a` has an invalid URL"));
    }

    #[test]
    fn warns_only_when_others_can_read_a_password() {
        let with_password = "[connections.a]\nurl = 'postgres://me:secret@h/d'";
        let without_password = "[connections.a]\nurl = 'postgres://me@h/d'";
        let warning = |text, mode| load_text(text, mode).unwrap().warning;

        assert!(
            warning(with_password, 0o644)
                .unwrap()
                .contains("config.toml")
        );
        assert!(warning(with_password, 0o640).is_some());
        assert!(warning("[connections.a]\nurl = 'postgres://h/d?password=x'", 0o604).is_some());
        assert_eq!(warning(with_password, 0o600), None);
        assert_eq!(warning(without_password, 0o644), None);
    }
}
