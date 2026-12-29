//! What `hord` remembers between runs, in files that the user can read and edit.

mod favorites;
pub(crate) mod files;
mod history;

use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use thiserror::Error;
use time::OffsetDateTime;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

use crate::config::Folders;

pub use favorites::{Favorite, IfExists, SaveOutcome};
pub use history::{HistoryEntry, MAX_ENTRIES, RunStatus, StatementRun};

/// How long quitting may wait for the last lines of the history.
const MAX_FINISH_TIME: Duration = Duration::from_secs(2);
const FINISH_CHECK_INTERVAL: Duration = Duration::from_millis(2);

#[derive(Debug, Clone)]
pub struct StorePaths {
    pub history: PathBuf,
    pub favorites: PathBuf,
}

impl StorePaths {
    pub fn in_folders(folders: &Folders) -> Self {
        Self {
            history: folders.state.join("history.jsonl"),
            favorites: folders.config.join("favorites.toml"),
        }
    }
}

#[derive(Debug, Error)]
pub enum StoreError {
    #[error("cannot read {}: {source}", .path.display())]
    Read { path: PathBuf, source: io::Error },
    #[error("cannot write {}: {source}", .path.display())]
    Write { path: PathBuf, source: io::Error },
    #[error("invalid favorites in {}: {problem}", .path.display())]
    InvalidFavorites { path: PathBuf, problem: String },
    #[error("the history was still being written after {} seconds", MAX_FINISH_TIME.as_secs())]
    Unfinished,
}

impl StoreError {
    fn read(path: &Path, source: io::Error) -> Self {
        Self::Read {
            path: path.to_owned(),
            source,
        }
    }

    fn write(path: &Path, source: io::Error) -> Self {
        Self::Write {
            path: path.to_owned(),
            source,
        }
    }
}

/// Work with the files that the interface asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoreCommand {
    Record(StatementRun),
    LoadHistory,
    LoadFavorites,
    SaveFavorite {
        favorite: Favorite,
        if_exists: IfExists,
    },
    DeleteFavorite {
        name: String,
    },
}

#[derive(Debug)]
pub enum StoreEvent {
    /// Newest first.
    HistoryLoaded(Result<Vec<HistoryEntry>, StoreError>),
    HistoryNotSaved(StoreError),
    /// Sorted by name.
    FavoritesLoaded(Result<Vec<Favorite>, StoreError>),
    FavoriteSaved {
        name: String,
        result: Result<SaveOutcome, StoreError>,
    },
    FavoriteDeleted {
        name: String,
        result: Result<(), StoreError>,
    },
}

/// Does the work on a thread of its own, so that a slow disk delays neither the interface nor
/// queries.
pub struct Store {
    commands: Sender<StoreCommand>,
    events: UnboundedReceiver<StoreEvent>,
    thread: JoinHandle<()>,
}

impl Store {
    pub fn open(paths: StorePaths) -> io::Result<Self> {
        let (commands, command_receiver) = channel();
        let (event_sender, events) = unbounded_channel();
        let thread = thread::Builder::new()
            .name("store".into())
            .spawn(move || run(&paths, &command_receiver, &event_sender))?;
        Ok(Self {
            commands,
            events,
            thread,
        })
    }

    pub fn send(&self, command: StoreCommand) -> io::Result<()> {
        self.commands.send(command).map_err(|_| stopped())
    }

    pub async fn next_event(&mut self) -> io::Result<StoreEvent> {
        self.events.recv().await.ok_or_else(stopped)
    }

    /// Waits until everything is written. Reports a failure that the interface did not show.
    pub fn finish(self) -> Result<(), StoreError> {
        let Self {
            commands,
            mut events,
            thread,
        } = self;
        drop(commands);
        let deadline = Instant::now() + MAX_FINISH_TIME;
        while !thread.is_finished() {
            if Instant::now() > deadline {
                return Err(StoreError::Unfinished);
            }
            thread::sleep(FINISH_CHECK_INTERVAL);
        }
        while let Ok(event) = events.try_recv() {
            if let StoreEvent::HistoryNotSaved(error) = event {
                return Err(error);
            }
        }
        Ok(())
    }
}

fn stopped() -> io::Error {
    io::Error::other("the thread for history and favorites stopped")
}

fn run(
    paths: &StorePaths,
    commands: &Receiver<StoreCommand>,
    events: &UnboundedSender<StoreEvent>,
) {
    let mut waiting = None;
    while let Some(command) = waiting.take().or_else(|| commands.recv().ok()) {
        let event = match command {
            StoreCommand::Record(first) => {
                // Writes the statements of a long script together.
                let mut runs = vec![first];
                while let Ok(next) = commands.try_recv() {
                    match next {
                        StoreCommand::Record(run) => runs.push(run),
                        other => {
                            waiting = Some(other);
                            break;
                        }
                    }
                }
                match history::append(&paths.history, &runs, OffsetDateTime::now_utc()) {
                    Ok(()) => continue,
                    Err(error) => StoreEvent::HistoryNotSaved(error),
                }
            }
            StoreCommand::LoadHistory => StoreEvent::HistoryLoaded(history::load(&paths.history)),
            StoreCommand::LoadFavorites => {
                StoreEvent::FavoritesLoaded(favorites::load(&paths.favorites))
            }
            StoreCommand::SaveFavorite {
                favorite,
                if_exists,
            } => StoreEvent::FavoriteSaved {
                result: favorites::save(&paths.favorites, &favorite, if_exists),
                name: favorite.name,
            },
            StoreCommand::DeleteFavorite { name } => StoreEvent::FavoriteDeleted {
                result: favorites::delete(&paths.favorites, &name),
                name,
            },
        };
        // Fails only while the program ends, and then nobody waits for the answer.
        let _ = events.send(event);
    }
}
