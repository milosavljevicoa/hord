use std::env;
use std::io::{self, stdout};

use crossterm::clipboard::CopyToClipboard;
use crossterm::execute;

const SSH_VARIABLES: [&str; 3] = ["SSH_CONNECTION", "SSH_CLIENT", "SSH_TTY"];

/// How a text left the program.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopyRoute {
    System,
    /// The OSC 52 sequence. Terminals do not tell whether they accepted it.
    Terminal,
}

/// The clipboard of the user, which is behind the terminal when `hord` runs over SSH.
pub struct Clipboard {
    is_remote: bool,
    /// Must stay open, because on Linux the program that copied a text also has to hand it out.
    system: Option<arboard::Clipboard>,
    /// What went through the terminal, because it cannot be read back from there.
    sent_to_terminal: Option<String>,
}

impl Clipboard {
    pub fn from_environment() -> Self {
        Self {
            is_remote: SSH_VARIABLES.iter().any(|name| env::var_os(name).is_some()),
            system: None,
            sent_to_terminal: None,
        }
    }

    pub fn copy(&mut self, text: String) -> io::Result<CopyRoute> {
        if let Some(system) = self.system()
            && system.set_text(text.as_str()).is_ok()
        {
            self.sent_to_terminal = None;
            return Ok(CopyRoute::System);
        }
        execute!(stdout(), CopyToClipboard::to_clipboard_from(&text))?;
        self.sent_to_terminal = Some(text);
        Ok(CopyRoute::Terminal)
    }

    /// Empty if there is no text to read.
    pub fn read(&mut self) -> String {
        if let Some(text) = &self.sent_to_terminal {
            return text.clone();
        }
        self.system()
            .and_then(|system| system.get_text().ok())
            .unwrap_or_default()
    }

    fn system(&mut self) -> Option<&mut arboard::Clipboard> {
        if self.is_remote {
            return None;
        }
        if self.system.is_none() {
            self.system = arboard::Clipboard::new().ok();
        }
        self.system.as_mut()
    }
}
