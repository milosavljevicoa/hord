use std::io::{self, Write, stdout};
use std::panic;
use std::process;

use crossterm::cursor::Show;
use crossterm::event::{DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste};
use crossterm::execute;
use crossterm::style::Print;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::DefaultTerminal;
use ratatui::backend::CrosstermBackend;

/// Clicks and the wheel, in coordinates of any size. `EnableMouseCapture` also reports every movement
/// of the pointer, and each report would draw the screen again.
const REPORT_MOUSE_BUTTONS: &str = "\x1b[?1000h\x1b[?1006h";
const PANIC_EXIT_CODE: i32 = 101;

pub fn init() -> io::Result<DefaultTerminal> {
    install_panic_hook();
    enter().inspect_err(|_| restore())
}

fn enter() -> io::Result<DefaultTerminal> {
    enable_raw_mode()?;
    // Otherwise pasted text arrives as keys, which the editor would read as commands.
    execute!(
        stdout(),
        EnterAlternateScreen,
        EnableBracketedPaste,
        Print(REPORT_MOUSE_BUTTONS)
    )?;
    DefaultTerminal::new(CrosstermBackend::new(stdout()))
}

/// Attempts every step even if an earlier one fails, because a half-restored terminal is unusable.
pub fn restore() {
    let results = [
        disable_raw_mode(),
        execute!(
            stdout(),
            DisableMouseCapture,
            DisableBracketedPaste,
            LeaveAlternateScreen,
            Show
        ),
        stdout().flush(),
    ];
    for error in results.into_iter().filter_map(Result::err) {
        eprintln!("could not restore the terminal: {error}");
    }
}

/// Tokio catches panics in background tasks, so without the exit the interface would keep running
/// on a terminal that the hook has already restored.
fn install_panic_hook() {
    let print_panic = panic::take_hook();
    panic::set_hook(Box::new(move |info| {
        restore();
        print_panic(info);
        process::exit(PANIC_EXIT_CODE);
    }));
}
