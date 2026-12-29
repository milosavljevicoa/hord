use std::future::pending;

use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::task::JoinSet;

use super::browse::BrowseQueue;
use super::query::{QueryLimits, QueryRunner};
use super::session::{OpenError, SessionEvent, SessionKind, Sessions};
use super::{AttemptId, DbCommand, DbError, DbEvent};

/// Starts the task that owns both sessions. It stops when the interface drops either channel.
pub fn spawn_worker() -> (UnboundedSender<DbCommand>, UnboundedReceiver<DbEvent>) {
    spawn_worker_with(QueryLimits::default())
}

pub fn spawn_worker_with(
    limits: QueryLimits,
) -> (UnboundedSender<DbCommand>, UnboundedReceiver<DbEvent>) {
    let (command_sender, commands) = unbounded_channel();
    let (events, event_receiver) = unbounded_channel();
    tokio::spawn(run(Worker::new(limits), commands, events));
    (command_sender, event_receiver)
}

async fn run(
    mut worker: Worker,
    mut commands: UnboundedReceiver<DbCommand>,
    events: UnboundedSender<DbEvent>,
) {
    loop {
        tokio::select! {
            command = commands.recv() => match command {
                Some(command) => worker.handle(command),
                None => return,
            },
            event = worker.next_event() => {
                if events.send(event).is_err() {
                    return;
                }
            }
        }
    }
}

struct Worker {
    limits: QueryLimits,
    /// Holds at most one attempt.
    attempts: JoinSet<(AttemptId, Result<Sessions, OpenError>)>,
    current: Option<OpenConnection>,
}

struct OpenConnection {
    attempt: AttemptId,
    sessions: Sessions,
    browse: BrowseQueue,
    query: QueryRunner,
    /// Why a session ended, until a running commit is answered.
    lost: Option<DbError>,
}

impl Worker {
    fn new(limits: QueryLimits) -> Self {
        Self {
            limits,
            attempts: JoinSet::new(),
            current: None,
        }
    }

    /// Never waits, so that `CancelConnect` is always handled at once.
    fn handle(&mut self, command: DbCommand) {
        match command {
            DbCommand::Connect {
                attempt,
                spec,
                password,
            } => {
                self.current = None;
                self.cancel_attempt();
                self.attempts.spawn(async move {
                    (attempt, Sessions::open(&spec, password.as_ref()).await)
                });
            }
            DbCommand::CancelConnect => self.cancel_attempt(),
            request => {
                // Without a connection, the interface learns from `ConnectionLost` that no reply
                // comes.
                if let Some(connection) = &mut self.current {
                    connection.handle(request);
                }
            }
        }
    }

    fn cancel_attempt(&mut self) {
        self.attempts = JoinSet::new();
    }

    async fn next_event(&mut self) -> DbEvent {
        tokio::select! {
            Some(finished) = self.attempts.join_next() => {
                let (attempt, result) = finished.expect("a connection attempt panicked");
                self.finish_attempt(attempt, result)
            }
            event = connection_event(&mut self.current) => {
                if matches!(event, DbEvent::ConnectionLost { .. }) {
                    self.current = None;
                }
                event
            }
        }
    }

    fn finish_attempt(
        &mut self,
        attempt: AttemptId,
        result: Result<Sessions, OpenError>,
    ) -> DbEvent {
        match result {
            Ok(sessions) => {
                let database = sessions.database().to_owned();
                self.current = Some(OpenConnection {
                    attempt,
                    browse: BrowseQueue::new(sessions.session(SessionKind::Browse).clone()),
                    query: QueryRunner::new(
                        sessions.session(SessionKind::Editor).clone(),
                        sessions.access(),
                        self.limits,
                    ),
                    sessions,
                    lost: None,
                });
                DbEvent::Connected { attempt, database }
            }
            Err(OpenError::PasswordRequired) => DbEvent::PasswordRequired { attempt },
            Err(OpenError::Failed(error)) => DbEvent::ConnectFailed { attempt, error },
        }
    }
}

impl OpenConnection {
    fn handle(&mut self, request: DbCommand) {
        match request {
            DbCommand::Browse { request, query } => self.browse.push(request, query),
            DbCommand::RunQuery {
                request,
                statements,
            } => self.query.run(request, statements),
            DbCommand::LoadMoreRows(request) => self.query.load_more(request),
            DbCommand::CloseQuery(request) => self.query.close(request),
            DbCommand::CancelRequest(request) => {
                self.browse.cancel(request);
                self.query.cancel(request);
            }
            DbCommand::Connect { .. } | DbCommand::CancelConnect => {
                unreachable!("the worker handles connecting")
            }
        }
    }
}

async fn connection_event(current: &mut Option<OpenConnection>) -> DbEvent {
    let Some(connection) = current else {
        return pending().await;
    };
    connection.next_event().await
}

impl OpenConnection {
    /// Answers a running commit before it reports a lost connection, because only the commit knows
    /// whether its changes can be in the database.
    async fn next_event(&mut self) -> DbEvent {
        loop {
            if let Some(error) = &self.lost
                && !self.browse.has_commit()
            {
                return DbEvent::ConnectionLost {
                    attempt: self.attempt,
                    error: error.clone(),
                };
            }
            tokio::select! {
                event = self.sessions.next_event(), if self.lost.is_none() => match event {
                    SessionEvent::Notice(notice) => return DbEvent::Notice(notice),
                    SessionEvent::Lost(error) => self.lost = Some(error),
                },
                event = self.browse.next_event() => return event,
                event = self.query.next_event() => return event,
            }
        }
    }
}
