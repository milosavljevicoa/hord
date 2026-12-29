use std::io;
use std::time::Duration;

use crossterm::event::EventStream;
use futures_util::StreamExt;
use ratatui::DefaultTerminal;
use tokio::time::{MissedTickBehavior, interval};

use super::{App, AppEvent, ClipboardCommand, ClipboardEvent, Commands};
use crate::clipboard::Clipboard;
use crate::db::{self, DbCommand};
use crate::store::Store;
use crate::ui;

pub const TICK: Duration = Duration::from_millis(100);
const MAX_EVENTS_PER_FRAME: usize = 200;

/// Draws, waits for one event, and lets `App::update` decide what happens next.
pub async fn run(
    terminal: &mut DefaultTerminal,
    mut app: App,
    first_commands: Vec<DbCommand>,
    store: &mut Store,
) -> io::Result<()> {
    let (command_sender, mut db_events) = db::spawn_worker();
    let mut commands = Commands::from(first_commands);
    let mut clipboard = Clipboard::from_environment();
    let mut input = EventStream::new();
    let mut ticks = interval(TICK);
    ticks.set_missed_tick_behavior(MissedTickBehavior::Skip);

    loop {
        for command in commands.db.drain(..) {
            command_sender.send(command).map_err(worker_stopped)?;
        }
        for command in commands.store.drain(..) {
            store.send(command)?;
        }
        if app.should_quit() {
            return Ok(());
        }
        // Before the next key, which must find the text of the clipboard already pasted.
        for command in commands.clipboard.drain(..) {
            let event = match command {
                ClipboardCommand::Copy { text, label } => ClipboardEvent::Copied {
                    label,
                    route: clipboard.copy(text)?,
                },
                ClipboardCommand::Read => ClipboardEvent::Read(clipboard.read()),
            };
            app.update(AppEvent::Clipboard(event));
        }
        terminal.draw(|frame| ui::render(&mut app, frame))?;

        let event = tokio::select! {
            event = input.next() => match event {
                Some(event) => AppEvent::Terminal(event?),
                None => return Ok(()),
            },
            event = db_events.recv() => {
                AppEvent::Db(event.ok_or_else(|| worker_stopped("no more events"))?)
            }
            event = store.next_event() => AppEvent::Store(event?),
            _ = ticks.tick(), if app.is_animating() => AppEvent::Tick,
        };
        commands = app.update(event);
        // A server can send events faster than the screen can show them.
        for _ in 0..MAX_EVENTS_PER_FRAME {
            let Ok(event) = db_events.try_recv() else {
                break;
            };
            commands.extend(app.update(AppEvent::Db(event)));
        }
    }
}

fn worker_stopped(reason: impl ToString) -> io::Error {
    io::Error::other(format!(
        "the database worker stopped: {}",
        reason.to_string()
    ))
}
