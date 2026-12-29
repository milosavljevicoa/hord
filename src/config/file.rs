use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use thiserror::Error;
use toml::{Table, Value};
use toml_edit::{DocumentMut, Item};

use super::ConnectionSpec;
use crate::db::target::ConnectTarget;
use crate::store::files::{self, PRIVATE_FILE};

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
    #[error("cannot write {}: {source}", .path.display())]
    Write { path: PathBuf, source: io::Error },
    #[error("a connection named `{name}` already exists in {}", .path.display())]
    NameTaken { name: String, path: PathBuf },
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
    let entries = parse_entries(&text, path)?;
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

/// Saves a new connection and keeps the rest of the file as the user wrote it.
pub fn add(path: &Path, name: &str, url: &str, read_only: bool) -> Result<(), ConfigError> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => String::new(),
        Err(source) => {
            return Err(ConfigError::Read {
                path: path.to_owned(),
                source,
            });
        }
    };
    let saved = parse_entries(&text, path)?;
    if saved
        .iter()
        .any(|entry| entry.spec.name.as_deref() == Some(name))
    {
        return Err(ConfigError::NameTaken {
            name: name.to_owned(),
            path: path.to_owned(),
        });
    }
    let new_text =
        with_connection(&text, name, url, read_only).map_err(|problem| ConfigError::Invalid {
            path: path.to_owned(),
            problem,
        })?;
    // Never replaces a file that works with one that does not.
    let entries = parse_entries(&new_text, path)?;
    let holds_password = entries.iter().any(|entry| entry.target.has_password());
    write(path, &new_text, holds_password).map_err(|source| ConfigError::Write {
        path: path.to_owned(),
        source,
    })
}

fn with_connection(text: &str, name: &str, url: &str, read_only: bool) -> Result<String, String> {
    let mut document: DocumentMut = text
        .parse()
        .map_err(|_| "the file cannot be edited".to_owned())?;
    let mut implicit = toml_edit::Table::new();
    implicit.set_implicit(true);
    let connections = document
        .entry("connections")
        .or_insert(Item::Table(implicit));
    if connections.is_inline_table() {
        *connections = std::mem::take(connections)
            .into_table()
            .map_or(Item::None, Item::Table);
    }
    let connections = connections
        .as_table_mut()
        .ok_or("`connections` must be a table")?;

    let mut entry = toml_edit::Table::new();
    entry["url"] = toml_edit::value(url);
    if read_only {
        entry["read_only"] = toml_edit::value(true);
    }
    if !text.trim().is_empty() {
        entry.decor_mut().set_prefix("\n");
    }
    connections.insert(name, Item::Table(entry));
    Ok(document.to_string())
}

/// A file with a password becomes private. Otherwise it keeps its mode.
fn write(path: &Path, text: &str, holds_password: bool) -> io::Result<()> {
    files::create_folder_of(path)?;
    let mode = match fs::metadata(path) {
        Ok(metadata) if !holds_password => metadata.permissions().mode() & 0o777,
        Ok(_) => PRIVATE_FILE,
        Err(error) if error.kind() == io::ErrorKind::NotFound => PRIVATE_FILE,
        Err(error) => return Err(error),
    };
    files::replace(path, text.as_bytes(), mode)
}

fn parse_entries(text: &str, path: &Path) -> Result<Vec<Entry>, ConfigError> {
    let table = parse_toml(text, path)?;
    parse_connections(table).map_err(|problem| ConfigError::Invalid {
        path: path.to_owned(),
        problem,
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
    fn added_connections_keep_the_rest_of_the_file() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("new/config.toml");
        add(&path, "local", "postgres://me@h/d", false).unwrap();
        let first = "[connections.local]\nurl = \"postgres://me@h/d\"\n";
        assert_eq!(fs::read_to_string(&path).unwrap(), first);

        let commented = format!("# mine\n{first}# end\n");
        fs::write(&path, &commented).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        let mode = || fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        add(&path, "a.b", "postgres://h/d", true).unwrap();
        assert_eq!(mode(), 0o644);
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.starts_with(&format!("# mine\n{first}")), "{text}");
        assert!(text.contains("# end"), "{text}");
        add(&path, "secret", "postgres://me:pw@h/d", false).unwrap();
        assert_eq!(mode(), 0o600);

        let saved: Vec<_> = load(&path)
            .unwrap()
            .connections
            .iter()
            .map(|spec| (spec.label(), spec.read_only))
            .collect();
        let expected = [("a.b", true), ("local", false), ("secret", false)];
        assert_eq!(
            saved,
            expected.map(|(name, read_only)| (name.to_owned(), read_only))
        );
    }

    #[test]
    fn adding_works_for_every_way_to_write_the_table() {
        for text in [
            "connections = { a = { url = 'postgres://h/d' } }",
            "connections.a.url = 'postgres://h/d'",
            "[connections]\na = { url = 'postgres://h/d' }",
        ] {
            let folder = tempfile::tempdir().unwrap();
            let path = folder.path().join("config.toml");
            fs::write(&path, text).unwrap();
            add(&path, "b", "postgres://h/d", false).unwrap();
            assert_eq!(load(&path).unwrap().connections.len(), 2, "{text}");
        }
    }

    #[test]
    fn a_failed_add_leaves_the_file_alone() {
        for text in [
            "[connections.a]\nurl = 'postgres://me:secret@h/d'",
            "[connections.b]\nurl = 1",
            "[connections",
        ] {
            let folder = tempfile::tempdir().unwrap();
            let path = folder.path().join("config.toml");
            fs::write(&path, text).unwrap();
            let error = add(&path, "a", "postgres://h/other", false).unwrap_err();
            assert!(!error.to_string().contains("secret"), "{error}");
            assert_eq!(fs::read_to_string(&path).unwrap(), text);
        }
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
