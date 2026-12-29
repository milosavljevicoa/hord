use std::fs;
use std::process::{Command, Output};

use tempfile::TempDir;

struct ConfigHome(TempDir);

impl ConfigHome {
    fn empty() -> Self {
        Self(tempfile::tempdir().unwrap())
    }

    fn with_config(text: &str) -> Self {
        let home = Self::empty();
        let folder = home.0.path().join("hord");
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("config.toml"), text).unwrap();
        home
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_hord"))
            .args(args)
            .env("XDG_CONFIG_HOME", self.0.path())
            .env("XDG_STATE_HOME", self.0.path())
            .output()
            .unwrap()
    }

    /// Runs `hord`, checks that it failed without opening the interface, and returns the error.
    fn error(&self, args: &[&str]) -> String {
        let output = self.run(args);
        assert!(!output.status.success());
        assert!(output.stdout.is_empty(), "the interface must not open");
        let error = String::from_utf8(output.stderr).unwrap();
        assert!(!error.contains("secret"), "{error}");
        error
    }
}

fn assert_contains(text: &str, parts: &[&str]) {
    for part in parts {
        assert!(text.contains(part), "missing {part:?} in: {text}");
    }
}

#[test]
fn without_connections_prints_usage_and_a_sample() {
    let homes = [
        ConfigHome::empty(),
        ConfigHome::with_config(""),
        ConfigHome::with_config("[connections]"),
    ];
    for home in homes {
        let output = home.run(&[]);
        assert_eq!(output.status.code(), Some(1));
        let error = String::from_utf8(output.stderr).unwrap();
        let expected = ["no saved connections", "Usage:", "[connections.local]"];
        assert_contains(&error, &expected);
    }
}

#[test]
fn unknown_name_lists_the_known_names() {
    let home = ConfigHome::with_config(
        "[connections.local]\nurl = 'postgres://h/d'\n[connections.prod]\nurl = 'postgres://h/d'",
    );
    assert_contains(&home.error(&["nope"]), &["`nope`", "local, prod"]);
    assert_contains(
        &ConfigHome::empty().error(&["nope"]),
        &["`nope`", "no saved connections"],
    );
}

#[test]
fn every_config_error_names_the_file_and_the_problem() {
    let cases = [
        ("[connections.a", "invalid TOML"),
        ("[connections.a]\nurl = 'postgres://u:secret@h", "line 2"),
        ("colour = 'secret'", "unknown key `colour`"),
        (
            "[connections.a]\nurl = 'postgres://h/d'\nport = 1",
            "unknown key `port`",
        ),
        ("[connections.a]\nread_only = true", "has no `url`"),
        (
            "[connections.a]\nurl = 'http://u:secret@h/d'",
            "must start with postgres://",
        ),
        (
            "[connections.a]\nurl = 'postgres://u:secret@h/d?sslmode=maybe'",
            "sslmode must be",
        ),
    ];
    for (config, problem) in cases {
        let home = ConfigHome::with_config(config);
        for args in [vec![], vec!["a"]] {
            assert_contains(&home.error(&args), &["hord/config.toml", problem]);
        }
    }
}

#[test]
fn invalid_urls_and_arguments_are_errors() {
    let home = ConfigHome::empty();
    let error = home.error(&["postgres://u:secret@h:port/d"]);
    assert_contains(&error, &["invalid connection URL", "port"]);
    assert_contains(&home.error(&["mysql://u:secret@h/d"]), &["must start with"]);
    assert_contains(&home.error(&["--nope"]), &["`--nope`", "Usage:"]);
}
