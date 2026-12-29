use std::future::poll_fn;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::watch;
use tokio::task::JoinSet;
use tokio::time::{sleep, timeout};
use tokio_postgres::tls::MakeTlsConnect;
use tokio_postgres::{
    AsyncMessage, Client, Config, Connection, SimpleQueryMessage, SimpleQueryStream, Socket,
};
use tokio_postgres_rustls::MakeRustlsConnect;

use super::target::ConnectTarget;
use super::{DbError, Password, ServerNotice, tls};
use crate::APP_NAME;
use crate::config::ConnectionSpec;

/// Moves the bytes of one session.
type ServerConnection = Connection<Socket, <MakeRustlsConnect as MakeTlsConnect<Socket>>::Stream>;

/// The driver reports a missing password only through this message.
const PASSWORD_MISSING: &str = "password missing";

/// Which of the two PostgreSQL sessions does the work.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionKind {
    /// Runs what the user types.
    Editor,
    /// Runs the tree, previews and commits.
    Browse,
}

/// What the statements of the user may do on a connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    ReadWrite,
    ReadOnly,
}

impl SessionKind {
    fn application_name(self) -> String {
        match self {
            Self::Editor => format!("{APP_NAME} editor"),
            Self::Browse => format!("{APP_NAME} browse"),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum OpenError {
    PasswordRequired,
    Failed(DbError),
}

impl From<DbError> for OpenError {
    fn from(error: DbError) -> Self {
        Self::Failed(error)
    }
}

impl From<tokio_postgres::Error> for OpenError {
    fn from(error: tokio_postgres::Error) -> Self {
        let error = DbError::from(error);
        if error.sqlstate.is_none() && error.message.ends_with(PASSWORD_MISSING) {
            return Self::PasswordRequired;
        }
        Self::Failed(error)
    }
}

/// How long to wait before asking the server again to cancel a statement that keeps running.
const CANCEL_RETRY: Duration = Duration::from_secs(2);
/// How long a cancel request may still be on its way after its statement ended by itself.
const LATE_CANCEL_WINDOW: Duration = Duration::from_millis(250);

/// Tells the statements of one request to stop.
#[derive(Clone)]
pub struct CancelSignal(watch::Receiver<bool>);

impl CancelSignal {
    pub fn new() -> (watch::Sender<bool>, Self) {
        let (sender, receiver) = watch::channel(false);
        (sender, Self(receiver))
    }

    pub fn is_requested(&self) -> bool {
        *self.0.borrow()
    }

    /// Also completes when the sender is gone, because nobody waits for the statement then.
    pub async fn requested(&mut self) {
        let _ = self.0.wait_for(|requested| *requested).await;
    }
}

/// One PostgreSQL session whose running statement can be cancelled.
#[derive(Clone)]
pub struct Session {
    client: Arc<Client>,
    connector: MakeRustlsConnect,
}

impl Session {
    /// Runs one statement. It returns only when the session is free for the next one.
    pub async fn query(
        &self,
        sql: &str,
        cancel: &mut CancelSignal,
    ) -> Result<Vec<SimpleQueryMessage>, DbError> {
        if cancel.is_requested() {
            return Err(DbError::new("cancelled before the statement was sent"));
        }
        self.send(sql, cancel).await
    }

    /// Like `query`, but it always sends the statement, so that every error comes from after that.
    pub async fn send(
        &self,
        sql: &str,
        cancel: &mut CancelSignal,
    ) -> Result<Vec<SimpleQueryMessage>, DbError> {
        self.cancellable(self.client.simple_query(sql), cancel)
            .await
    }

    /// Sends one statement. Rows wait on the server until the stream is read, and the session is
    /// free for the next statement only when the stream has ended.
    pub async fn stream(&self, sql: &str) -> Result<SimpleQueryStream, DbError> {
        Ok(self.client.simple_query_raw(sql).await?)
    }

    /// The type names of the columns that a statement returns. It does not run the statement.
    pub async fn column_types(
        &self,
        sql: &str,
        cancel: &mut CancelSignal,
    ) -> Result<Vec<String>, DbError> {
        let prepared = self.cancellable(self.client.prepare(sql), cancel).await?;
        let columns = prepared.columns().iter();
        Ok(columns
            .map(|column| column.type_().name().to_owned())
            .collect())
    }

    /// Waits for the session, and cancels what it runs when the signal comes. It returns only when
    /// the session is free for the next statement.
    pub async fn cancellable<T, E>(
        &self,
        work: impl Future<Output = Result<T, E>>,
        cancel: &mut CancelSignal,
    ) -> Result<T, DbError>
    where
        DbError: From<E>,
    {
        tokio::pin!(work);
        tokio::select! {
            result = &mut work => return result.map_err(DbError::from),
            () = cancel.requested() => {}
        }
        self.cancel_until_ended(work).await
    }

    /// Cancels what the session runs. `work` must end when the statement ends.
    pub async fn cancel_until_ended<T, E>(
        &self,
        work: impl Future<Output = Result<T, E>>,
    ) -> Result<T, DbError>
    where
        DbError: From<E>,
    {
        tokio::pin!(work);
        let mut is_first_request = true;
        loop {
            // A failure needs no handling: either the statement still ends, or the session is lost
            // and the statement reports it.
            let _ = self
                .client
                .cancel_token()
                .cancel_query(self.connector.clone())
                .await;
            let Ok(result) = timeout(CANCEL_RETRY, &mut work).await else {
                is_first_request = false;
                continue;
            };
            let result = result.map_err(DbError::from);
            // The server ignores a cancel request while the session is idle. Without this pause, a
            // late one would hit the next statement.
            let has_used_every_request =
                is_first_request && matches!(&result, Err(error) if error.is_cancelled_statement());
            if !has_used_every_request {
                sleep(LATE_CANCEL_WINDOW).await;
            }
            return result;
        }
    }

    /// Makes a backslash in a quoted literal an ordinary character.
    pub async fn use_standard_strings(&self) -> Result<(), DbError> {
        let sql = "SET standard_conforming_strings = on";
        Ok(self.client.batch_execute(sql).await?)
    }

    pub async fn begin_read_only(&self) -> Result<(), DbError> {
        Ok(self.client.batch_execute("BEGIN READ ONLY").await?)
    }

    /// Rolls back, because that also undoes settings that a query changed with `set_config`.
    pub async fn end_read_only(&self) -> Result<(), DbError> {
        self.roll_back().await
    }

    pub async fn roll_back(&self) -> Result<(), DbError> {
        Ok(self.client.batch_execute("ROLLBACK").await?)
    }

    /// Runs the work in a read-only transaction, which ends even if the work fails.
    pub async fn read_only<T>(
        &self,
        work: impl Future<Output = Result<T, DbError>>,
    ) -> Result<T, DbError> {
        self.begin_read_only().await?;
        let result = work.await;
        let ended = self.end_read_only().await;
        let value = result?;
        ended?;
        Ok(value)
    }
}

/// Both sessions of one connection. Dropping it closes them.
pub struct Sessions {
    editor: Session,
    browse: Session,
    database: String,
    access: Access,
    /// Each task moves the bytes of one session, and ends only when that session ends.
    drivers: JoinSet<Result<(), tokio_postgres::Error>>,
    /// What the server says to the editor session.
    notices: UnboundedReceiver<ServerNotice>,
}

pub enum SessionEvent {
    Notice(ServerNotice),
    /// The server or the network closed either session.
    Lost(DbError),
}

impl Sessions {
    pub async fn open(
        spec: &ConnectionSpec,
        password: Option<&Password>,
    ) -> Result<Self, OpenError> {
        let mut target = ConnectTarget::parse(&spec.url)
            .map_err(|error| DbError::new(format!("invalid connection URL: {error}")))?;
        if let Some(password) = password {
            target.config.password(password.expose());
        }
        let connector = tls::connector(&target.certificate_check)?;

        // One after the other, so that a wrong password counts as one failed login, not two.
        let mut drivers = JoinSet::new();
        let (notice_sender, notices) = unbounded_channel();
        let open_session = async |kind| open_session(&target.config, &connector, kind).await;
        let (editor, connection) = open_session(SessionKind::Editor).await?;
        drivers.spawn(drive_with_notices(connection, notice_sender));
        let (browse, connection) = open_session(SessionKind::Browse).await?;
        drivers.spawn(connection);
        let database = active_database(&browse.client).await?;
        Ok(Self {
            editor,
            browse,
            database,
            access: if spec.read_only {
                Access::ReadOnly
            } else {
                Access::ReadWrite
            },
            drivers,
            notices,
        })
    }

    pub fn session(&self, kind: SessionKind) -> &Session {
        match kind {
            SessionKind::Editor => &self.editor,
            SessionKind::Browse => &self.browse,
        }
    }

    pub fn client(&self, kind: SessionKind) -> &Client {
        &self.session(kind).client
    }

    /// The name of the active database, as the server reports it.
    pub fn database(&self) -> &str {
        &self.database
    }

    pub fn access(&self) -> Access {
        self.access
    }

    pub async fn next_event(&mut self) -> SessionEvent {
        let ended = tokio::select! {
            Some(notice) = self.notices.recv() => return SessionEvent::Notice(notice),
            ended = self.drivers.join_next() => ended,
        };
        SessionEvent::Lost(match ended {
            Some(Ok(Err(error))) => error.into(),
            Some(Err(error)) => DbError::new(format!("the session task failed: {error}")),
            Some(Ok(Ok(()))) | None => DbError::new("the server closed the connection"),
        })
    }
}

async fn open_session(
    config: &Config,
    connector: &MakeRustlsConnect,
    kind: SessionKind,
) -> Result<(Session, ServerConnection), OpenError> {
    let mut config = config.clone();
    if config.get_application_name().is_none() {
        config.application_name(kind.application_name());
    }
    let (client, connection) = config.connect(connector.clone()).await?;
    let session = Session {
        client: Arc::new(client),
        connector: connector.clone(),
    };
    Ok((session, connection))
}

/// Polled as a future, a connection only logs the notices.
async fn drive_with_notices(
    mut connection: ServerConnection,
    notices: UnboundedSender<ServerNotice>,
) -> Result<(), tokio_postgres::Error> {
    while let Some(message) = poll_fn(|context| connection.poll_message(context)).await {
        if let AsyncMessage::Notice(notice) = message? {
            // Fails only while the sessions are being dropped.
            let _ = notices.send(ServerNotice {
                severity: notice.severity().to_owned(),
                message: notice.message().to_owned(),
            });
        }
    }
    Ok(())
}

async fn active_database(client: &Client) -> Result<String, OpenError> {
    let messages = client.simple_query("select current_database()").await?;
    messages
        .iter()
        .find_map(|message| match message {
            SimpleQueryMessage::Row(row) => row.get(0).map(str::to_owned),
            _ => None,
        })
        .ok_or_else(|| DbError::new("the server did not name the active database").into())
}
