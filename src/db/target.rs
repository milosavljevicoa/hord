use std::path::PathBuf;
use std::str::Utf8Error;

use percent_encoding::percent_decode_str;
use thiserror::Error;
use tokio_postgres::Config;
use tokio_postgres::config::{Host, SslMode};

const SCHEMES: [&str; 2] = ["postgres://", "postgresql://"];
const DEFAULT_PORT: u16 = 5432;

/// How to check the server's certificate. The driver has no such setting, so the TLS connector
/// does it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CertificateCheck {
    None,
    Chain(CaSource),
    ChainAndHostName(CaSource),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CaSource {
    System,
    File(PathBuf),
}

/// A connection URL, split into what the driver understands and what we must handle.
#[derive(Debug, Clone)]
pub struct ConnectTarget {
    pub config: Config,
    pub certificate_check: CertificateCheck,
}

/// Messages never quote the URL, because any part of a malformed URL can be the password.
#[derive(Debug, Error, PartialEq)]
pub enum TargetError {
    #[error("the URL must start with postgres:// or postgresql://")]
    Scheme,
    #[error("the URL has more than one `@`; write `@` inside a name or password as %40")]
    AmbiguousAt,
    #[error("the URL has no host")]
    NoHost,
    #[error("a URL parameter has no value")]
    ParameterWithoutValue,
    #[error("the URL contains an invalid percent-encoding")]
    Encoding(#[from] Utf8Error),
    #[error("sslmode must be disable, prefer, require, verify-ca or verify-full")]
    SslMode,
    #[error("{0}")]
    Driver(String),
}

pub fn has_postgres_scheme(text: &str) -> bool {
    SCHEMES.iter().any(|scheme| text.starts_with(scheme))
}

impl ConnectTarget {
    pub fn parse(url: &str) -> Result<Self, TargetError> {
        if !has_postgres_scheme(url) {
            return Err(TargetError::Scheme);
        }
        if url.matches('@').count() > 1 {
            return Err(TargetError::AmbiguousAt);
        }
        let query_start = find_query(url);
        let (base, query) = match query_start {
            Some(index) => (&url[..index], &url[index + 1..]),
            None => (url, ""),
        };

        let mut ssl_mode = None;
        let mut root_certificate = None;
        let mut driver_parameters = Vec::new();
        for parameter in query.split('&').filter(|parameter| !parameter.is_empty()) {
            let (key, value) = parameter
                .split_once('=')
                .ok_or(TargetError::ParameterWithoutValue)?;
            match percent_decode_str(key).decode_utf8()?.as_ref() {
                "sslmode" => ssl_mode = Some(percent_decode_str(value).decode_utf8()?.into_owned()),
                "sslrootcert" => {
                    let path = percent_decode_str(value).decode_utf8()?.into_owned();
                    root_certificate = Some(PathBuf::from(path));
                }
                _ => driver_parameters.push(parameter),
            }
        }

        let mut config = format!("{base}?{}", driver_parameters.join("&"))
            .parse::<Config>()
            .map_err(driver_error)?;
        if config.get_hosts().is_empty() && config.get_hostaddrs().is_empty() {
            return Err(TargetError::NoHost);
        }

        let ca = root_certificate.map_or(CaSource::System, CaSource::File);
        let (driver_mode, certificate_check) =
            tls_settings(ssl_mode.as_deref().unwrap_or("prefer"), ca)?;
        config.ssl_mode(driver_mode);
        Ok(Self {
            config,
            certificate_check,
        })
    }

    pub fn has_password(&self) -> bool {
        self.config.get_password().is_some()
    }

    /// `host:port`, with commas between several hosts.
    pub fn address(&self) -> String {
        let hosts: Vec<String> = if self.config.get_hosts().is_empty() {
            let addresses = self.config.get_hostaddrs().iter();
            addresses.map(ToString::to_string).collect()
        } else {
            self.config.get_hosts().iter().map(host_name).collect()
        };
        let ports = self.config.get_ports();
        hosts
            .iter()
            .enumerate()
            .map(|(index, host)| {
                let port = ports.get(index).or(ports.first()).unwrap_or(&DEFAULT_PORT);
                if host.contains(':') {
                    format!("[{host}]:{port}")
                } else {
                    format!("{host}:{port}")
                }
            })
            .collect::<Vec<_>>()
            .join(",")
    }
}

/// The driver reads everything before `@` as credentials, so a `?` there is part of the password.
fn find_query(url: &str) -> Option<usize> {
    let location_start = url.find('@').unwrap_or(0);
    url[location_start..]
        .find('?')
        .map(|index| location_start + index)
}

fn tls_settings(ssl_mode: &str, ca: CaSource) -> Result<(SslMode, CertificateCheck), TargetError> {
    Ok(match ssl_mode {
        "disable" => (SslMode::Disable, CertificateCheck::None),
        "prefer" => (SslMode::Prefer, CertificateCheck::None),
        "require" => (SslMode::Require, CertificateCheck::None),
        "verify-ca" => (SslMode::Require, CertificateCheck::Chain(ca)),
        "verify-full" => (SslMode::Require, CertificateCheck::ChainAndHostName(ca)),
        _ => return Err(TargetError::SslMode),
    })
}

fn driver_error(error: tokio_postgres::Error) -> TargetError {
    let message = match error.into_source() {
        Some(source) => source.to_string(),
        None => "the URL is not valid".to_owned(),
    };
    TargetError::Driver(message)
}

fn host_name(host: &Host) -> String {
    match host {
        Host::Tcp(name) => name.clone(),
        Host::Unix(path) => path.display().to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(url: &str) -> ConnectTarget {
        ConnectTarget::parse(url).unwrap()
    }

    fn tls(query: &str) -> (SslMode, CertificateCheck) {
        let target = parse(&format!("postgres://me@host/db{query}"));
        (target.config.get_ssl_mode(), target.certificate_check)
    }

    #[test]
    fn maps_every_ssl_mode() {
        use CertificateCheck::{Chain, ChainAndHostName, None};
        let file = || CaSource::File("/my ca.pem".into());

        assert_eq!(tls(""), (SslMode::Prefer, None));
        assert_eq!(tls("?sslmode=disable"), (SslMode::Disable, None));
        assert_eq!(tls("?sslmode=prefer"), (SslMode::Prefer, None));
        assert_eq!(tls("?sslmode=require"), (SslMode::Require, None));
        assert_eq!(
            tls("?sslmode=verify-ca&sslrootcert=/my%20ca.pem"),
            (SslMode::Require, Chain(file()))
        );
        assert_eq!(
            tls("?sslrootcert=/my%20ca.pem&sslmode=verify-full"),
            (SslMode::Require, ChainAndHostName(file()))
        );
        assert_eq!(
            tls("?sslmode=verify-full"),
            (SslMode::Require, ChainAndHostName(CaSource::System))
        );
    }

    #[test]
    fn keeps_the_parameters_that_the_driver_understands() {
        let target = parse("postgresql://me@host/db?application_name=x&sslmode=require&port=6000");
        assert_eq!(target.config.get_application_name(), Some("x"));
        assert_eq!(target.config.get_dbname(), Some("db"));
    }

    #[test]
    fn question_mark_in_the_password_does_not_start_the_query() {
        let target = parse("postgres://me:a?b=c@host/db?sslmode=disable");
        assert_eq!(target.config.get_password(), Some(b"a?b=c".as_slice()));
        assert_eq!(target.config.get_ssl_mode(), SslMode::Disable);
    }

    #[test]
    fn formats_addresses() {
        assert_eq!(parse("postgres://me@host/db").address(), "host:5432");
        assert_eq!(parse("postgres://[::1]:6000/db").address(), "[::1]:6000");
        assert_eq!(parse("postgres://a:1,b:2/db").address(), "a:1,b:2");
        assert_eq!(parse("postgres:///db?host=/tmp").address(), "/tmp:5432");
    }

    #[test]
    fn rejects_invalid_urls_without_quoting_the_password() {
        let cases = [
            ("mysql://me:secret@host/db", TargetError::Scheme),
            ("postgres://me:p@secret@host/db", TargetError::AmbiguousAt),
            ("postgres:///db", TargetError::NoHost),
            (
                "postgres://host/db?secret",
                TargetError::ParameterWithoutValue,
            ),
            ("postgres://host/db?sslmode=secret", TargetError::SslMode),
            (
                "postgres://me:secret@host:nope/db",
                TargetError::Driver("invalid value for option `port`".into()),
            ),
            (
                "postgres://host/db?colour=secret",
                TargetError::Driver("unknown option `colour`".into()),
            ),
        ];
        for (url, expected) in cases {
            let error = ConnectTarget::parse(url).unwrap_err();
            assert!(!error.to_string().contains("secret"), "{error}");
            assert_eq!(error, expected);
        }
    }
}
