mod file;

use std::env;
use std::ffi::OsString;
use std::fmt;
use std::path::PathBuf;

use crate::APP_NAME;
use crate::db::target::ConnectTarget;

pub(crate) use file::line_number;
pub use file::{Config, ConfigError, add, load};

/// How to reach one PostgreSQL database.
#[derive(Clone, PartialEq, Eq)]
pub struct ConnectionSpec {
    pub name: Option<String>,
    pub url: String,
    pub read_only: bool,
}

impl ConnectionSpec {
    /// The connection name, or `host:port` for a connection opened from a URL.
    pub fn label(&self) -> String {
        self.name.clone().unwrap_or_else(|| self.address())
    }

    fn address(&self) -> String {
        match ConnectTarget::parse(&self.url) {
            Ok(target) => target.address(),
            Err(_) => "<invalid url>".to_owned(),
        }
    }
}

impl fmt::Debug for ConnectionSpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ConnectionSpec")
            .field("name", &self.name)
            .field("address", &self.address())
            .field("read_only", &self.read_only)
            .finish_non_exhaustive()
    }
}

/// The folders where `hord` keeps its files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Folders {
    pub config: PathBuf,
    pub state: PathBuf,
}

impl Folders {
    pub fn from_environment() -> Self {
        Self::new(|name| env::var_os(name))
    }

    /// The same on every platform, macOS included, unless an `XDG_*` variable replaces them.
    fn new(variable: impl Fn(&str) -> Option<OsString>) -> Self {
        let folder = |xdg_variable, default| {
            let base = match variable(xdg_variable).filter(|value| !value.is_empty()) {
                Some(directory) => PathBuf::from(directory),
                None => PathBuf::from(variable("HOME").unwrap_or_default()).join(default),
            };
            base.join(APP_NAME)
        };
        Self {
            config: folder("XDG_CONFIG_HOME", ".config"),
            state: folder("XDG_STATE_HOME", ".local/state"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(url: &str) -> ConnectionSpec {
        ConnectionSpec {
            name: None,
            url: url.into(),
            read_only: false,
        }
    }

    #[test]
    fn debug_output_hides_the_password() {
        for url in [
            "postgres://me:secret@host/db",
            "postgres://me@host/db?password=secret",
            "postgres://me:p@secret@host/db",
        ] {
            let debug = format!("{:?}", spec(url));
            assert!(!debug.contains("secret"), "{debug}");
        }
    }

    #[test]
    fn label_prefers_the_name_over_the_address() {
        let mut spec = spec("postgres://me@host:6000/db");
        assert_eq!(spec.label(), "host:6000");
        spec.name = Some("prod".into());
        assert_eq!(spec.label(), "prod");
    }

    #[test]
    fn xdg_variables_replace_the_default_folders() {
        let folders = |xdg: Option<&str>| {
            Folders::new(|name| match name {
                "HOME" => Some("/home/me".into()),
                _ => Some(format!("{}/{name}", xdg?).into()),
            })
        };
        let default = Folders {
            config: "/home/me/.config/hord".into(),
            state: "/home/me/.local/state/hord".into(),
        };
        assert_eq!(folders(None), default);
        let empty = |name: &str| Some(if name == "HOME" { "/home/me" } else { "" }.into());
        assert_eq!(Folders::new(empty), default);
        let replaced = Folders {
            config: "/xdg/XDG_CONFIG_HOME/hord".into(),
            state: "/xdg/XDG_STATE_HOME/hord".into(),
        };
        assert_eq!(folders(Some("/xdg")), replaced);
    }
}
