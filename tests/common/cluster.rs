use std::fs;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex, Weak};

use tempfile::TempDir;

pub const USER: &str = "tester";
pub const PASSWORD: &str = "correct-horse";

/// A temporary PostgreSQL server that asks for a password. Dropping it stops and removes it.
///
/// With TLS, its certificate is valid for `localhost` but not for `127.0.0.1`.
pub struct Cluster {
    folder: TempDir,
    port: u16,
}

impl Cluster {
    /// The TLS server, shared by the tests that are running at the same time.
    pub fn shared_with_tls() -> Arc<Self> {
        static SHARED: Mutex<Weak<Cluster>> = Mutex::new(Weak::new());
        let mut shared = SHARED.lock().unwrap_or_else(|error| error.into_inner());
        if let Some(cluster) = shared.upgrade() {
            return cluster;
        }
        let cluster = Arc::new(Self::start(|folder| {
            create_ca(folder, "ca");
            create_ca(folder, "other-ca");
            create_server_certificate(folder);
            format!(
                "ssl = on\nssl_cert_file = '{0}/server.crt'\nssl_key_file = '{0}/server.key'\n",
                folder.display()
            )
        }));
        *shared = Arc::downgrade(&cluster);
        cluster
    }

    pub fn start_without_tls() -> Self {
        Self::start(|_| "ssl = off\n".to_owned())
    }

    fn start(tls_settings: impl FnOnce(&Path) -> String) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let data = folder.path().join("data");
        let password_file = folder.path().join("password");
        fs::write(&password_file, PASSWORD).unwrap();
        run(Command::new("initdb")
            .args(["--username", USER, "--auth", "scram-sha-256", "--no-sync"])
            .args(["--encoding", "UTF8", "--locale", "C"])
            .arg("--pwfile")
            .arg(&password_file)
            .arg("--pgdata")
            .arg(&data));

        let port = free_port();
        let settings = format!(
            "port = {port}\nlisten_addresses = 'localhost'\nunix_socket_directories = ''\n{}",
            tls_settings(folder.path())
        );
        fs::write(data.join("postgresql.auto.conf"), settings).unwrap();

        // Built before the start, so that a failed start is cleaned up too.
        let cluster = Self { folder, port };
        run(Command::new("pg_ctl")
            .args(["start", "--wait", "--silent", "--pgdata"])
            .arg(&data)
            .arg("--log")
            .arg(cluster.file("server.log")));
        cluster
    }

    /// A URL without a password.
    pub fn url(&self, host: &str, query: &str) -> String {
        format!("postgres://{USER}@{host}:{}/postgres?{query}", self.port)
    }

    pub fn url_with_password(&self, host: &str, query: &str) -> String {
        format!(
            "postgres://{USER}:{PASSWORD}@{host}:{}/postgres?{query}",
            self.port
        )
    }

    pub fn ca(&self) -> String {
        self.file("ca.crt").display().to_string()
    }

    /// A CA that did not sign the server's certificate.
    pub fn other_ca(&self) -> String {
        self.file("other-ca.crt").display().to_string()
    }

    fn file(&self, name: &str) -> PathBuf {
        self.folder.path().join(name)
    }
}

impl Drop for Cluster {
    fn drop(&mut self) {
        let stopped = Command::new("pg_ctl")
            .args(["stop", "--mode", "immediate", "--silent", "--pgdata"])
            .arg(self.file("data"))
            .status();
        if !stopped.is_ok_and(|status| status.success()) {
            eprintln!("could not stop the temporary server on port {}", self.port);
        }
    }
}

fn create_ca(folder: &Path, name: &str) {
    run(openssl(folder)
        .args([
            "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "2",
        ])
        .args(["-subj", &format!("/CN=hord test {name}")])
        .args(["-keyout", &format!("{name}.key")])
        .args(["-out", &format!("{name}.crt")]));
}

fn create_server_certificate(folder: &Path) {
    run(openssl(folder)
        .args([
            "req",
            "-newkey",
            "rsa:2048",
            "-nodes",
            "-subj",
            "/CN=localhost",
        ])
        .args(["-keyout", "server.key", "-out", "server.csr"]));
    fs::write(
        folder.join("extensions"),
        "subjectAltName = DNS:localhost\n",
    )
    .unwrap();
    run(openssl(folder)
        .args(["x509", "-req", "-in", "server.csr", "-days", "2"])
        .args(["-CA", "ca.crt", "-CAkey", "ca.key", "-CAcreateserial"])
        .args(["-extfile", "extensions", "-out", "server.crt"]));
    let owner_only = std::os::unix::fs::PermissionsExt::from_mode(0o600);
    fs::set_permissions(folder.join("server.key"), owner_only).unwrap();
}

fn openssl(folder: &Path) -> Command {
    let mut command = Command::new("openssl");
    command.current_dir(folder);
    command
}

/// Output goes to a file and not a pipe, because the server started by `pg_ctl` would keep a pipe
/// open for as long as it runs.
fn run(command: &mut Command) {
    let output = tempfile::NamedTempFile::new().unwrap();
    let status = command
        .stdout(output.reopen().unwrap())
        .stderr(output.reopen().unwrap())
        .status()
        .unwrap_or_else(|error| panic!("cannot run {command:?}: {error}"));
    assert!(
        status.success(),
        "{command:?} failed: {}",
        fs::read_to_string(output.path()).unwrap()
    );
}

fn free_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.local_addr().unwrap().port()
}
