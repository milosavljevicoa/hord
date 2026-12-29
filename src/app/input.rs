use crossterm::event::{KeyCode, KeyEvent};
use unicode_segmentation::UnicodeSegmentation;

use super::{has_command_modifier, is_ctrl};

/// One line of text that the user edits.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct TextInput {
    text: String,
    /// A byte offset at the start of a character.
    cursor: usize,
}

impl TextInput {
    /// With the cursor at the end.
    pub fn new(text: impl Into<String>) -> Self {
        let text = text.into();
        Self {
            cursor: text.len(),
            text,
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn around_cursor(&self) -> (&str, &str) {
        self.text.split_at(self.cursor)
    }

    /// Ignores keys that mean nothing in a text.
    pub fn handle_key(&mut self, key: KeyEvent) {
        let previous = self.cursor - self.length_before_cursor();
        let next = self.cursor + self.length_after_cursor();
        match key.code {
            KeyCode::Left => self.cursor = previous,
            KeyCode::Right => self.cursor = next,
            KeyCode::Home => self.cursor = 0,
            KeyCode::End => self.cursor = self.text.len(),
            KeyCode::Backspace => {
                self.text.drain(previous..self.cursor);
                self.cursor = previous;
            }
            KeyCode::Delete => {
                self.text.drain(self.cursor..next);
            }
            KeyCode::Char('u') if is_ctrl(key, 'u') => *self = Self::default(),
            KeyCode::Char(character) if !has_command_modifier(key) => self.insert(character),
            _ => {}
        }
    }

    /// Line breaks and tabs become spaces, so that the words around them stay apart.
    pub fn paste(&mut self, text: &str) {
        for character in text.trim_end().replace("\r\n", "\n").chars() {
            if character.is_whitespace() {
                self.insert(' ');
            } else if !character.is_control() {
                self.insert(character);
            }
        }
    }

    fn insert(&mut self, character: char) {
        self.text.insert(self.cursor, character);
        self.cursor += character.len_utf8();
    }

    fn length_before_cursor(&self) -> usize {
        let (before, _) = self.around_cursor();
        before.graphemes(true).next_back().map_or(0, str::len)
    }

    fn length_after_cursor(&self) -> usize {
        let (_, after) = self.around_cursor();
        after.graphemes(true).next().map_or(0, str::len)
    }
}

#[cfg(test)]
mod tests {
    use crossterm::event::KeyModifiers;

    use super::*;

    fn press(input: &mut TextInput, codes: &[KeyCode]) {
        for code in codes {
            input.handle_key(KeyEvent::from(*code));
        }
    }

    #[test]
    fn edits_at_the_cursor_by_whole_characters() {
        let mut input = TextInput::new("a👩‍👩‍👧‍👦c");
        press(&mut input, &[KeyCode::Left, KeyCode::Backspace]);
        assert_eq!(input.around_cursor(), ("a", "c"));
        press(&mut input, &[KeyCode::Char('é'), KeyCode::Delete]);
        assert_eq!(input.around_cursor(), ("aé", ""));
        press(
            &mut input,
            &[KeyCode::Right, KeyCode::Delete, KeyCode::Home],
        );
        press(&mut input, &[KeyCode::Left, KeyCode::Backspace]);
        assert_eq!(input.around_cursor(), ("", "aé"));
        press(&mut input, &[KeyCode::End, KeyCode::Char('u')]);
        assert_eq!(input.text(), "aéu");
        input.handle_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
        assert_eq!(input, TextInput::default());
    }

    #[test]
    fn pasted_lines_become_one() {
        let mut input = TextInput::default();
        input.paste("a = 1\r\n\tand b\x1b = 2\n");
        assert_eq!(input.text(), "a = 1  and b = 2");
    }
}
