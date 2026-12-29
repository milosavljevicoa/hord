use std::time::Duration;

use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use hord::app::{App, AppEvent, ClipboardCommand, ClipboardEvent, Launch};
use hord::clipboard::CopyRoute;
use hord::config::ConnectionSpec;
use hord::db::{self, DbCommand, DbEvent};
use hord::store::{Store, StoreCommand, StorePaths};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use tempfile::TempDir;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};
use tokio::time::timeout;

const PATIENCE: Duration = Duration::from_secs(20);

/// Runs the real app, database worker and store without a terminal. The files are in a temporary
/// folder, and the clipboard of the user stays untouched.
pub struct AppDriver {
    app: App,
    commands: UnboundedSender<DbCommand>,
    events: UnboundedReceiver<DbEvent>,
    store: Store,
    folder: TempDir,
    clipboard: String,
}

impl AppDriver {
    pub fn open(spec: ConnectionSpec) -> Self {
        let (app, first_commands) = App::new(Launch {
            open: Some(spec),
            ..Launch::default()
        });
        let (commands, events) = db::spawn_worker();
        let folder = tempfile::tempdir().unwrap();
        let store = Store::open(store_paths(&folder)).unwrap();
        let driver = Self {
            app,
            commands,
            events,
            store,
            folder,
            clipboard: String::new(),
        };
        driver.send(first_commands, Vec::new());
        driver
    }

    pub fn press(&mut self, code: KeyCode) {
        self.press_with(code, KeyModifiers::NONE);
    }

    pub fn press_with(&mut self, code: KeyCode, modifiers: KeyModifiers) {
        self.update(AppEvent::Terminal(Event::Key(KeyEvent::new(
            code, modifiers,
        ))));
    }

    pub fn type_text(&mut self, text: &str) {
        for character in text.chars() {
            self.press(KeyCode::Char(character));
        }
    }

    pub fn paste(&mut self, text: &str) {
        self.update(AppEvent::Terminal(Event::Paste(text.to_owned())));
    }

    pub fn screen(&mut self) -> String {
        let mut terminal = Terminal::new(TestBackend::new(120, 30)).unwrap();
        terminal
            .draw(|frame| hord::ui::render(&mut self.app, frame))
            .unwrap();
        terminal.backend().to_string()
    }

    /// Handles database events until the screen shows the text.
    pub async fn wait_for(&mut self, text: &str) {
        self.wait_until(text, |screen| screen.contains(text)).await;
    }

    /// Handles database events until the tree has the focus and the browse session has no work.
    pub async fn wait_for_free_tree(&mut self) {
        self.wait_until("a free tree", |screen| {
            screen.contains("Enter open") && !screen.contains("Ctrl-C cancel")
        })
        .await;
    }

    async fn wait_until(&mut self, wanted: &str, is_reached: impl Fn(&str) -> bool) {
        while !is_reached(&self.screen()) {
            let next_event = async {
                tokio::select! {
                    event = self.events.recv() => AppEvent::Db(event.expect("the worker is running")),
                    event = self.store.next_event() => AppEvent::Store(event.unwrap()),
                }
            };
            let Ok(event) = timeout(PATIENCE, next_event).await else {
                panic!("never saw {wanted:?}; the screen is:\n{}", self.screen());
            };
            self.update(event);
        }
    }

    fn update(&mut self, event: AppEvent) {
        let commands = self.app.update(event);
        self.send(commands.db, commands.store);
        for command in commands.clipboard {
            let event = match command {
                ClipboardCommand::Copy { text, label } => {
                    self.clipboard = text;
                    let route = CopyRoute::System;
                    ClipboardEvent::Copied { label, route }
                }
                ClipboardCommand::Read => ClipboardEvent::Read(self.clipboard.clone()),
            };
            self.app.update(AppEvent::Clipboard(event));
        }
    }

    /// What the app copied last.
    pub fn clipboard(&self) -> &str {
        &self.clipboard
    }

    fn send(&self, commands: Vec<DbCommand>, store_commands: Vec<StoreCommand>) {
        for command in commands {
            self.commands.send(command).unwrap();
        }
        for command in store_commands {
            self.store.send(command).unwrap();
        }
    }

    /// Ends the program and returns its history file, or nothing if there is none.
    pub fn quit_and_read_history(self) -> String {
        self.store.finish().unwrap();
        std::fs::read_to_string(store_paths(&self.folder).history).unwrap_or_default()
    }
}

fn store_paths(folder: &TempDir) -> StorePaths {
    StorePaths {
        history: folder.path().join("history.jsonl"),
        favorites: folder.path().join("favorites.toml"),
    }
}
