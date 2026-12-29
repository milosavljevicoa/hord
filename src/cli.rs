use std::ffi::OsString;
use std::path::{Path, PathBuf};

use thiserror::Error;

use crate::APP_NAME;
use crate::app::Launch;
use crate::config::{self, ConfigError, ConnectionSpec};
use crate::db::target::{ConnectTarget, TargetError, has_postgres_scheme};

const ADD: &str = "add";

#[derive(Debug, PartialEq)]
pub enum Invocation {
    Help,
    Version,
    Open(Options),
    Add(NewConnection),
}

#[derive(Default, PartialEq)]
pub struct Options {
    pub target: Option<String>,
    pub read_only: bool,
}

impl std::fmt::Debug for Options {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Options")
            .field("target", &self.target.as_deref().map(printable_name))
            .field("read_only", &self.read_only)
            .finish()
    }
}

/// A connection to save, not checked yet.
#[derive(PartialEq)]
pub struct NewConnection {
    pub name: String,
    pub url: String,
    pub read_only: bool,
}

impl std::fmt::Debug for NewConnection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NewConnection")
            .field("name", &printable_name(&self.name))
            .field("read_only", &self.read_only)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Error, PartialEq)]
pub enum ArgsError {
    #[error("unknown option `{0}`")]
    UnknownOption(String),
    #[error("expected at most one connection name or URL")]
    TooManyTargets,
    #[error("`add` needs a name and a URL")]
    AddNeedsNameAndUrl,
    #[error("arguments must be valid UTF-8")]
    NotUtf8,
}

#[derive(Debug, Error)]
pub enum LaunchError {
    #[error(transparent)]
    Config(#[from] ConfigError),
    #[error("no saved connections in {}\n\n{}\n\n{}", .path.display(), usage(), sample_config(.path))]
    NoConnections { path: PathBuf },
    #[error("unknown connection `{name}`; {}", known_names(.known, .path))]
    UnknownConnection {
        name: String,
        known: Vec<String>,
        path: PathBuf,
    },
    #[error("invalid connection URL: {0}")]
    InvalidUrl(#[from] TargetError),
    #[error("invalid connection name: {0}")]
    InvalidName(&'static str),
}

pub fn parse_args(args: impl IntoIterator<Item = OsString>) -> Result<Invocation, ArgsError> {
    let mut read_only = false;
    let mut words = Vec::new();
    for arg in args {
        let arg = arg.into_string().map_err(|_| ArgsError::NotUtf8)?;
        match arg.as_str() {
            "-h" | "--help" => return Ok(Invocation::Help),
            "-V" | "--version" => return Ok(Invocation::Version),
            "--read-only" => read_only = true,
            option if option.starts_with('-') => return Err(ArgsError::UnknownOption(arg)),
            _ => words.push(arg),
        }
    }
    let mut words = words.into_iter();
    let target = words.next();
    if target.as_deref() == Some(ADD) {
        let (Some(name), Some(url), None) = (words.next(), words.next(), words.next()) else {
            return Err(ArgsError::AddNeedsNameAndUrl);
        };
        return Ok(Invocation::Add(NewConnection {
            name,
            url,
            read_only,
        }));
    }
    if words.next().is_some() {
        return Err(ArgsError::TooManyTargets);
    }
    Ok(Invocation::Open(Options { target, read_only }))
}

/// Saves a connection without connecting to it.
pub fn add(new: &NewConnection, config_path: &Path) -> Result<(), LaunchError> {
    check_name(&new.name)?;
    ConnectTarget::parse(&new.url)?;
    config::add(config_path, &new.name, &new.url, new.read_only)?;
    Ok(())
}

/// Refuses the names that `hord <name>` could not open.
fn check_name(name: &str) -> Result<(), LaunchError> {
    let problem = if name.trim().is_empty() {
        "it is empty"
    } else if name == ADD {
        "`add` is a command"
    } else if looks_like_url(name) {
        "it looks like a URL; the name comes first"
    } else if name.contains(char::is_control) {
        "it has a control character"
    } else {
        return Ok(());
    };
    Err(LaunchError::InvalidName(problem))
}

/// Decides what to open. Every problem that can be found before connecting is reported here, so
/// that the interface never opens only to show a configuration error.
pub fn resolve(options: Options, config_path: &Path) -> Result<Launch, LaunchError> {
    if let Some(target) = options.target.as_deref()
        && looks_like_url(target)
    {
        ConnectTarget::parse(target)?;
        let spec = ConnectionSpec {
            name: None,
            url: target.to_owned(),
            read_only: options.read_only,
        };
        return Ok(Launch {
            saved: Vec::new(),
            open: Some(spec),
            warning: None,
        });
    }

    let mut config = config::load(config_path)?;
    for spec in &mut config.connections {
        spec.read_only |= options.read_only;
    }
    let open = match options.target {
        Some(name) => Some(find_connection(&config.connections, name, config_path)?),
        None if config.connections.is_empty() => {
            return Err(LaunchError::NoConnections {
                path: config_path.to_owned(),
            });
        }
        None => None,
    };
    Ok(Launch {
        saved: config.connections,
        open,
        warning: config.warning,
    })
}

fn find_connection(
    saved: &[ConnectionSpec],
    name: String,
    config_path: &Path,
) -> Result<ConnectionSpec, LaunchError> {
    saved
        .iter()
        .find(|spec| spec.name.as_ref() == Some(&name))
        .cloned()
        .ok_or_else(|| LaunchError::UnknownConnection {
            name,
            known: saved.iter().filter_map(|spec| spec.name.clone()).collect(),
            path: config_path.to_owned(),
        })
}

/// A mistyped URL is treated as a URL too, because "unknown connection" would echo its password.
fn looks_like_url(target: &str) -> bool {
    has_postgres_scheme(target) || target.contains("://") || target.contains('@')
}

fn printable_name(target: &str) -> &str {
    if looks_like_url(target) {
        "<url>"
    } else {
        target
    }
}

fn known_names(known: &[String], path: &Path) -> String {
    if known.is_empty() {
        return format!("there are no saved connections in {}", path.display());
    }
    format!("saved connections: {}", known.join(", "))
}

pub fn usage() -> String {
    format!(
        "\
Usage:
  {APP_NAME}                      pick from saved connections
  {APP_NAME} local                open a saved connection
  {APP_NAME} postgres://…         open a URL (also postgresql://)
  {APP_NAME} local --read-only    force read-only
  {APP_NAME} add local <url>      save a connection"
    )
}

fn sample_config(path: &Path) -> String {
    format!(
        "\
Sample {}:

[connections.local]
url = \"postgres://user@localhost:5432/app\"

[connections.reporting]
url = \"postgres://readonly:secret@db.example.com/app?sslmode=verify-full\"
read_only = true",
        path.display()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Invocation, ArgsError> {
        parse_args(args.iter().map(OsString::from))
    }

    fn open(target: Option<&str>, read_only: bool) -> Result<Invocation, ArgsError> {
        Ok(Invocation::Open(Options {
            target: target.map(str::to_owned),
            read_only,
        }))
    }

    #[test]
    fn parses_every_documented_form() {
        assert_eq!(parse(&[]), open(None, false));
        assert_eq!(parse(&["prod"]), open(Some("prod"), false));
        assert_eq!(parse(&["prod", "--read-only"]), open(Some("prod"), true));
        assert_eq!(parse(&["--read-only", "prod"]), open(Some("prod"), true));
        assert_eq!(parse(&["--help"]), Ok(Invocation::Help));
        assert_eq!(parse(&["--version"]), Ok(Invocation::Version));
    }

    #[test]
    fn rejects_unknown_options_and_extra_targets() {
        assert_eq!(
            parse(&["--readonly"]),
            Err(ArgsError::UnknownOption("--readonly".into()))
        );
        assert_eq!(parse(&["a", "b"]), Err(ArgsError::TooManyTargets));
    }

    #[test]
    fn add_takes_a_name_and_a_url() {
        let url = "postgres://me:secret@h/d";
        let invocation = parse(&["add", "prod", url, "--read-only"]).unwrap();
        assert!(!format!("{invocation:?}").contains("secret"));
        let expected = NewConnection {
            name: "prod".into(),
            url: url.into(),
            read_only: true,
        };
        assert_eq!(invocation, Invocation::Add(expected));
        for args in [&["add"][..], &["add", "prod"], &["add", "a", "b", "c"]] {
            assert_eq!(parse(args), Err(ArgsError::AddNeedsNameAndUrl));
        }
    }

    #[test]
    fn add_saves_only_what_can_be_opened() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("config.toml");
        let save = |name: &str, url: &str| {
            let new = NewConnection {
                name: name.into(),
                url: url.into(),
                read_only: false,
            };
            add(&new, &path)
        };
        let url = "postgres://me:secret@h/d";
        for (name, url) in [("", url), ("add", url), (url, "prod"), ("a", "me:secret@h")] {
            let error = save(name, url).unwrap_err().to_string();
            assert!(!error.contains("secret"), "{error}");
        }
        assert!(!path.exists());

        save("prod", url).unwrap();
        let options = Options {
            target: Some("prod".into()),
            read_only: false,
        };
        assert_eq!(resolve(options, &path).unwrap().open.unwrap().url, url);
        assert!(save("prod", url).is_err());
    }

    #[test]
    fn the_config_or_the_option_turns_read_only_mode_on() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("config.toml");
        let config = "[connections.prod]\nurl = 'postgres://h/d'\nread_only = true\n\
                      [connections.local]\nurl = 'postgres://h/d'";
        std::fs::write(&path, config).unwrap();
        let is_read_only = |target: &str, read_only| {
            let options = Options {
                target: Some(target.into()),
                read_only,
            };
            resolve(options, &path).unwrap().open.unwrap().read_only
        };
        for target in ["prod", "local", "postgres://h/d"] {
            assert!(is_read_only(target, true), "{target}");
            assert_eq!(is_read_only(target, false), target == "prod");
        }
    }

    #[test]
    fn debug_output_hides_the_url() {
        let invocation = parse(&["postgres://me:secret@host/db"]).unwrap();
        assert!(!format!("{invocation:?}").contains("secret"));
    }

    #[test]
    fn mistyped_urls_never_echo_the_password() {
        for url in ["postgress://me:secret@host/db", "me:secret@host/db"] {
            let options = Options {
                target: Some(url.into()),
                read_only: false,
            };
            let error = resolve(options, Path::new("/nonexistent")).unwrap_err();
            assert!(matches!(error, LaunchError::InvalidUrl(_)), "{error}");
            assert!(!error.to_string().contains("secret"), "{error}");
        }
    }
}
