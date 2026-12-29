use std::pin::Pin;
use std::time::{Duration, Instant};

use futures_util::{Stream, StreamExt};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::watch;
use tokio::task::JoinSet;
use tokio::time::timeout;
use tokio_postgres::SimpleQueryMessage;

use super::catalog::{TextRow, text_row};
use super::session::{Access, CancelSignal, Session};
use super::{DbError, DbEvent, RequestId, ServerNotice, TransactionStatus};
use crate::sql::{self, StatementFacts, TransactionControl, safety};

/// How many rows of a result load at a time.
pub const RESULT_PAGE_SIZE: usize = 500;
pub const MAX_RESULT_ROWS: usize = 100_000;
pub const MAX_RESULT_MEGABYTES: usize = 256;

const COPY_REFUSED: &str =
    "COPY … FROM STDIN and COPY … TO STDOUT are not supported. The statement was not sent.";
/// The heap gives out memory in steps of this many bytes.
const ALLOCATION_STEP: usize = 16;

#[derive(Debug, Clone, Copy)]
pub struct QueryLimits {
    pub max_rows: usize,
    /// The memory that the rows of one result may use.
    pub max_bytes: usize,
    /// How long a query may stay paused outside a transaction.
    pub max_pause: Duration,
}

impl Default for QueryLimits {
    fn default() -> Self {
        Self {
            max_rows: MAX_RESULT_ROWS,
            max_bytes: MAX_RESULT_MEGABYTES * 1024 * 1024,
            max_pause: Duration::from_secs(5 * 60),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResultColumn {
    pub name: String,
    /// The name in `pg_type`, such as `int4`, `jsonb` or `_text` for an array of `text`.
    pub type_name: Option<String>,
}

/// What happens while the statements of one request run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QueryEvent {
    StatementStarted {
        index: usize,
        transaction: TransactionStatus,
    },
    /// The statement returns rows, which replace those of earlier statements.
    ResultStarted(Vec<ResultColumn>),
    RowsLoaded(Vec<TextRow>),
    /// Missing if the result ends early for another reason than the limit.
    ResultEnded(ResultEnd),
    /// More rows wait on the server.
    Paused {
        elapsed: Duration,
    },
    /// The last event of a request.
    Finished {
        outcome: Outcome,
        /// Without the time that the query was paused.
        elapsed: Duration,
        transaction: TransactionStatus,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResultEnd {
    Complete,
    LimitReached,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// The rows that the last statement changed, if it can change rows.
    Done {
        affected: Option<u64>,
    },
    /// The statement that started last failed.
    Failed(DbError),
    Cancelled,
}

/// Runs the statements that the user types, one after the other on one session.
pub struct QueryRunner {
    commands: UnboundedSender<Command>,
    events: UnboundedReceiver<DbEvent>,
    running: Option<(RequestId, watch::Sender<bool>)>,
    /// Holds the one task, which stops when the runner is dropped.
    task: JoinSet<()>,
}

enum Command {
    Run(Script),
    LoadMore(RequestId),
    Close(RequestId),
}

struct Script {
    request: RequestId,
    statements: Vec<String>,
    /// Includes the time to close a paused query first.
    started: Instant,
    cancel: CancelSignal,
}

impl QueryRunner {
    pub fn new(session: Session, access: Access, limits: QueryLimits) -> Self {
        let (commands, command_receiver) = unbounded_channel();
        let (event_sender, events) = unbounded_channel();
        let task = RunnerTask {
            session,
            access,
            limits,
            commands: command_receiver,
            events: event_sender,
            transaction: TransactionStatus::default(),
        };
        let mut tasks = JoinSet::new();
        tasks.spawn(task.run());
        Self {
            commands,
            events,
            running: None,
            task: tasks,
        }
    }

    /// Closes a paused query first. While another request runs, this would cancel it.
    pub fn run(&mut self, request: RequestId, statements: Vec<String>) {
        let (sender, cancel) = CancelSignal::new();
        self.send(Command::Run(Script {
            request,
            statements,
            started: Instant::now(),
            cancel,
        }));
        self.running = Some((request, sender));
    }

    pub fn load_more(&self, request: RequestId) {
        self.send(Command::LoadMore(request));
    }

    /// Ends a paused query without harm to an open transaction.
    pub fn close(&self, request: RequestId) {
        self.send(Command::Close(request));
    }

    pub fn cancel(&self, request: RequestId) {
        if let Some((running, cancel)) = &self.running
            && *running == request
        {
            cancel.send_replace(true);
            // The query may have paused in the meantime.
            self.close(request);
        }
    }

    pub async fn next_event(&mut self) -> DbEvent {
        tokio::select! {
            Some(event) = self.events.recv() => event,
            stopped = self.task.join_next() => panic!("the query task stopped: {stopped:?}"),
        }
    }

    fn send(&self, command: Command) {
        self.commands
            .send(command)
            .unwrap_or_else(|_| panic!("the query task stopped"));
    }
}

struct RunnerTask {
    session: Session,
    access: Access,
    limits: QueryLimits,
    commands: UnboundedReceiver<Command>,
    events: UnboundedSender<DbEvent>,
    transaction: TransactionStatus,
}

/// How far the reading of a statement came.
enum Progress {
    Ended {
        affected: Option<u64>,
    },
    /// The page is full, and at least one more row exists.
    Paused(OpenResult),
}

enum WakeUp {
    LoadMore,
    Close,
    Run(Script),
    Disconnected,
}

impl RunnerTask {
    async fn run(mut self) {
        let mut interrupting = None;
        loop {
            let script = match interrupting.take() {
                Some(script) => script,
                None => match self.commands.recv().await {
                    Some(Command::Run(script)) => script,
                    // The query ended before the request to load or close arrived.
                    Some(Command::LoadMore(_) | Command::Close(_)) => continue,
                    None => return,
                },
            };
            interrupting = self.run_script(script).await;
        }
    }

    /// Returns the script that closed this one while it was paused.
    async fn run_script(&mut self, mut script: Script) -> Option<Script> {
        let request = script.request;
        let mut started = script.started;
        let mut progress = Ok(Progress::Ended { affected: None });
        for (index, statement) in script.statements.iter().enumerate() {
            if script.cancel.is_requested() {
                progress = Err(DbError::new("cancelled between two statements"));
                break;
            }
            let transaction = self.transaction;
            self.report(request, QueryEvent::StatementStarted { index, transaction });
            let facts = sql::inspect(statement);
            if let Some(refusal) = self.refusal(statement, facts) {
                progress = Err(DbError::new(refusal));
                break;
            }
            // Pausing an earlier statement would keep the later ones from running.
            let may_pause = index + 1 == script.statements.len();
            let statement_started = Instant::now();
            progress = self
                .run_statement(request, statement, facts, may_pause, &mut script.cancel)
                .await;
            let ran = DbEvent::StatementRan {
                request,
                outcome: outcome(&progress, &script.cancel),
                elapsed: statement_started.elapsed(),
            };
            send(&self.events, ran);
            if progress.is_err() {
                break;
            }
        }
        while let Ok(Progress::Paused(mut result)) = progress {
            let elapsed = started.elapsed();
            self.report(request, QueryEvent::Paused { elapsed });
            let paused = Instant::now();
            let wake_up = self.wait_while_paused(request).await;
            started += paused.elapsed();
            progress = match wake_up {
                WakeUp::LoadMore => self.read(result, true, &mut script.cancel).await,
                WakeUp::Close => self
                    .stop_reading(&mut result, true, &mut script.cancel)
                    .await
                    .map(|()| Progress::Ended { affected: None }),
                WakeUp::Run(mut next) => {
                    self.make_way_for(&mut next, result).await;
                    return Some(next);
                }
                WakeUp::Disconnected => return None,
            };
            progress = self.settle(None, progress).await;
        }
        let finished = QueryEvent::Finished {
            outcome: outcome(&progress, &script.cancel),
            elapsed: started.elapsed(),
            transaction: self.transaction,
        };
        self.report(request, finished);
        None
    }

    /// Why the statement may not reach the server.
    fn refusal(&self, statement: &str, facts: StatementFacts) -> Option<String> {
        if facts.copies_over_connection {
            return Some(COPY_REFUSED.to_owned());
        }
        match self.access {
            Access::ReadWrite => None,
            // The interface already checks whole scripts. This keeps a `COMMIT` or `BEGIN` from
            // escaping the read-only transaction, whoever sent it.
            Access::ReadOnly => safety::classify(statement).read_only_refusal(),
        }
    }

    async fn run_statement(
        &mut self,
        request: RequestId,
        statement: &str,
        facts: StatementFacts,
        may_pause: bool,
        cancel: &mut CancelSignal,
    ) -> Result<Progress, DbError> {
        if self.access == Access::ReadOnly {
            self.session.begin_read_only().await?;
        }
        let progress = self
            .send_statement(request, statement, facts, may_pause, cancel)
            .await;
        self.settle(facts.transaction, progress).await
    }

    /// Follows the end of a statement, and ends its read-only transaction. A paused statement still
    /// needs that transaction.
    async fn settle(
        &mut self,
        control: Option<TransactionControl>,
        progress: Result<Progress, DbError>,
    ) -> Result<Progress, DbError> {
        if matches!(progress, Ok(Progress::Paused(_))) {
            return progress;
        }
        self.transaction = self.transaction.after(control, &progress);
        if self.access == Access::ReadWrite {
            return progress;
        }
        let ended = self.session.end_read_only().await;
        let progress = progress?;
        ended?;
        Ok(progress)
    }

    async fn send_statement(
        &mut self,
        request: RequestId,
        statement: &str,
        facts: StatementFacts,
        may_pause: bool,
        cancel: &mut CancelSignal,
    ) -> Result<Progress, DbError> {
        let types = match facts.transaction {
            Some(_) => Ok(Vec::new()),
            None => self.session.column_types(statement, cancel).await,
        };
        if cancel.is_requested() {
            // Keeps an error of the server, because it may have ended the transaction.
            types?;
            return Err(DbError::new("cancelled before the statement was sent"));
        }
        let (types, prepare_error) = match types {
            Ok(types) => (types, None),
            // The server prepares only a single statement, so this also refuses text that it splits
            // differently than the parser, such as with `standard_conforming_strings = off`.
            Err(error) if self.access == Access::ReadOnly => return Err(error),
            Err(error) => (Vec::new(), Some(error)),
        };
        let result = OpenResult {
            stream: Box::pin(self.session.stream(statement).await?),
            request,
            events: self.events.clone(),
            types,
            has_columns: false,
            changes_rows: facts.changes_rows,
            affected: None,
            page: Vec::new(),
            next_row: None,
            row_count: 0,
            byte_count: 0,
            has_discarded_rows: false,
        };
        let progress = self
            .read(result, may_pause && facts.only_reads, cancel)
            .await;
        match (progress, prepare_error) {
            // Preparing the statement already failed the transaction, with the real reason.
            (Err(error), Some(reason)) if error.is_failed_transaction() => Err(reason),
            (progress, _) => progress,
        }
    }

    async fn read(
        &self,
        mut result: OpenResult,
        may_stop: bool,
        cancel: &mut CancelSignal,
    ) -> Result<Progress, DbError> {
        loop {
            let page_end = tokio::select! {
                page_end = result.read_page(&self.limits) => Some(page_end),
                () = cancel.requested() => None,
            };
            result.report_page();
            match page_end {
                Some(Ok(PageEnd::MoreRows)) if may_stop => return Ok(Progress::Paused(result)),
                Some(Ok(PageEnd::MoreRows)) => {}
                Some(Ok(PageEnd::LimitReached)) => {
                    result.report(QueryEvent::ResultEnded(ResultEnd::LimitReached));
                    self.stop_reading(&mut result, may_stop, cancel).await?;
                    return Ok(result.ended());
                }
                Some(Ok(PageEnd::LastRow)) => {
                    if result.has_columns {
                        result.report(QueryEvent::ResultEnded(ResultEnd::Complete));
                    }
                    return Ok(result.ended());
                }
                Some(Err(error)) => {
                    if !error.is_from_server() {
                        // The statement still runs, or the connection is lost and says so itself.
                        let _ = self.stop_reading(&mut result, may_stop, cancel).await;
                    }
                    return Err(error);
                }
                None => {
                    self.session.cancel_until_ended(result.discard()).await?;
                    if result.has_discarded_rows && may_stop {
                        return Err(DbError::new("cancelled while the last rows arrived"));
                    }
                    return Ok(result.ended());
                }
            }
        }
    }

    /// Returns only when the session is free for the next statement.
    async fn stop_reading(
        &self,
        result: &mut OpenResult,
        may_stop: bool,
        cancel: &mut CancelSignal,
    ) -> Result<(), DbError> {
        // Cancelling would abort the transaction of the user, or undo what the statement wrote.
        if !may_stop || self.transaction != TransactionStatus::None {
            return self.session.cancellable(result.discard(), cancel).await;
        }
        match self.session.cancel_until_ended(result.discard()).await {
            Err(error) if error.is_cancelled_statement() => Ok(()),
            ended => ended,
        }
    }

    async fn wait_while_paused(&mut self, request: RequestId) -> WakeUp {
        let commands = &mut self.commands;
        let wake_up = async {
            loop {
                match commands.recv().await {
                    Some(Command::LoadMore(id)) if id == request => return WakeUp::LoadMore,
                    Some(Command::Close(id)) if id == request => return WakeUp::Close,
                    Some(Command::Run(script)) => return WakeUp::Run(script),
                    Some(Command::LoadMore(_) | Command::Close(_)) => {}
                    None => return WakeUp::Disconnected,
                }
            }
        };
        if self.transaction != TransactionStatus::None {
            return wake_up.await;
        }
        timeout(self.limits.max_pause, wake_up)
            .await
            .unwrap_or(WakeUp::Close)
    }

    /// Closes a paused query. `Ctrl-C` belongs to the next script by now.
    async fn make_way_for(&mut self, next: &mut Script, mut paused: OpenResult) {
        let closed = self
            .stop_reading(&mut paused, true, &mut next.cancel)
            .await
            .map(|()| paused.ended());
        let closed = self.settle(None, closed).await;
        if let Err(error) = closed
            && !next.cancel.is_requested()
        {
            let notice = ServerNotice {
                severity: "ERROR".into(),
                message: format!("the previous query failed while it was closed: {error}"),
            };
            send(&self.events, DbEvent::Notice(notice));
        }
    }

    fn report(&self, request: RequestId, event: QueryEvent) {
        send(&self.events, DbEvent::Query { request, event });
    }
}

fn outcome(progress: &Result<Progress, DbError>, cancel: &CancelSignal) -> Outcome {
    match progress {
        Ok(Progress::Ended { affected }) => Outcome::Done {
            affected: *affected,
        },
        Ok(Progress::Paused(_)) => Outcome::Done { affected: None },
        Err(error)
            if cancel.is_requested()
                && (error.is_cancelled_statement() || !error.is_from_server()) =>
        {
            Outcome::Cancelled
        }
        Err(error) => Outcome::Failed(error.clone()),
    }
}

fn send(events: &UnboundedSender<DbEvent>, event: DbEvent) {
    // Fails only while the runner is being dropped, and then nobody wants the event.
    let _ = events.send(event);
}

enum PageEnd {
    MoreRows,
    LimitReached,
    LastRow,
}

/// A statement whose answer is not read to the end yet.
struct OpenResult {
    stream: Pin<Box<dyn Stream<Item = Result<SimpleQueryMessage, tokio_postgres::Error>> + Send>>,
    request: RequestId,
    events: UnboundedSender<DbEvent>,
    types: Vec<String>,
    has_columns: bool,
    changes_rows: bool,
    affected: Option<u64>,
    /// Rows that were read but not reported.
    page: Vec<TextRow>,
    /// The first row of the next page, which was read to learn whether there is one.
    next_row: Option<TextRow>,
    row_count: usize,
    byte_count: usize,
    has_discarded_rows: bool,
}

impl OpenResult {
    /// Loses no rows when it is dropped early: they stay in `page`.
    async fn read_page(&mut self, limits: &QueryLimits) -> Result<PageEnd, DbError> {
        let last_row_of_page = self.row_count + RESULT_PAGE_SIZE;
        loop {
            let row = match self.next_row.take() {
                Some(row) => row,
                None => match self.read_row().await? {
                    Some(row) => row,
                    None => return Ok(PageEnd::LastRow),
                },
            };
            let byte_count = self.byte_count + memory_of(&row);
            if self.row_count == limits.max_rows || byte_count > limits.max_bytes {
                return Ok(PageEnd::LimitReached);
            }
            if self.row_count == last_row_of_page {
                self.next_row = Some(row);
                return Ok(PageEnd::MoreRows);
            }
            self.row_count += 1;
            self.byte_count = byte_count;
            self.page.push(row);
            if self.row_count == last_row_of_page {
                // The next row can take long, so these must not wait for it.
                self.report_page();
            }
        }
    }

    async fn read_row(&mut self) -> Result<Option<TextRow>, DbError> {
        while let Some(message) = self.stream.next().await {
            match message? {
                SimpleQueryMessage::Row(row) => return Ok(Some(text_row(&row)?)),
                SimpleQueryMessage::RowDescription(columns) => {
                    let mut types = std::mem::take(&mut self.types).into_iter();
                    let columns = columns
                        .iter()
                        .map(|column| ResultColumn {
                            name: column.name().to_owned(),
                            type_name: types.next(),
                        })
                        .collect();
                    self.has_columns = true;
                    self.report(QueryEvent::ResultStarted(columns));
                }
                SimpleQueryMessage::CommandComplete(count) => self.completed(count),
                _ => {}
            }
        }
        Ok(None)
    }

    /// Reads to the end without keeping the rows.
    async fn discard(&mut self) -> Result<(), DbError> {
        while let Some(message) = self.stream.next().await {
            match message? {
                SimpleQueryMessage::Row(_) => self.has_discarded_rows = true,
                SimpleQueryMessage::CommandComplete(count) => self.completed(count),
                _ => {}
            }
        }
        Ok(())
    }

    fn completed(&mut self, count: u64) {
        // Zero can also mean that the statement has no count, such as `CREATE TABLE`.
        if self.changes_rows || (count > 0 && !self.has_columns) {
            self.affected = Some(count);
        }
    }

    fn ended(&self) -> Progress {
        Progress::Ended {
            affected: self.affected,
        }
    }

    fn report_page(&mut self) {
        if !self.page.is_empty() {
            let rows = std::mem::take(&mut self.page);
            self.report(QueryEvent::RowsLoaded(rows));
        }
    }

    fn report(&self, event: QueryEvent) {
        let request = self.request;
        send(&self.events, DbEvent::Query { request, event });
    }
}

fn memory_of(row: &TextRow) -> usize {
    let values: usize = row
        .iter()
        .flatten()
        .map(|value| value.len().next_multiple_of(ALLOCATION_STEP))
        .sum();
    size_of::<TextRow>() + size_of_val(row.as_slice()) + values
}
