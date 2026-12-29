use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use edtui::actions::{DeleteChar, InsertChar, SwitchMode};
use edtui::clipboard::ClipboardTrait;
use edtui::{EditorEventHandler, EditorMode, EditorState, Index2, Lines, RowIndex};
use ratatui::layout::Position;

use super::copy::ClipboardCommand;
use super::has_command_modifier;
use crate::sql::{StatementSpan, split_statements, statement_at};

/// A text that the user edits as in Vim.
pub(crate) struct Editor {
    pub state: EditorState,
    events: EditorEventHandler,
    sequence: KeySequence,
    clipboard: SharedText,
    /// A key that pastes, until the text of the clipboard arrives.
    paste_key: Option<KeyEvent>,
}

/// Stands between `edtui`, which wants the clipboard at once, and the commands of `App`.
#[derive(Clone, Default)]
struct SharedText(Rc<RefCell<ClipboardText>>);

#[derive(Default)]
struct ClipboardText {
    text: String,
    is_new: bool,
}

impl ClipboardTrait for SharedText {
    fn set_text(&mut self, text: String) {
        let is_new = true;
        *self.0.borrow_mut() = ClipboardText { text, is_new };
    }

    fn get_text(&mut self) -> String {
        self.0.borrow().text.clone()
    }
}

impl Default for Editor {
    fn default() -> Self {
        Self::new("")
    }
}

/// Statements to run, and the text of the editor in which they stand.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Script {
    pub text: String,
    pub statements: Vec<StatementSpan>,
}

impl Script {
    pub fn statement_texts(&self) -> impl Iterator<Item = &str> {
        self.statements
            .iter()
            .map(|span| &self.text[span.start..span.end])
    }
}

impl Editor {
    /// Keeps every character of the text, unlike `load`.
    pub fn new(text: &str) -> Self {
        let lines: Vec<Vec<char>> = text
            .split('\n')
            .map(|line| line.chars().collect())
            .collect();
        let clipboard = SharedText::default();
        let mut state = EditorState::new(Lines::new(lines));
        state.set_clipboard(clipboard.clone());
        Self {
            state,
            events: EditorEventHandler::default(),
            sequence: KeySequence::default(),
            clipboard,
            paste_key: None,
        }
    }

    pub fn mode(&self) -> EditorMode {
        self.state.mode
    }

    /// Whether the next key belongs to the editor, whatever it means elsewhere.
    pub fn is_typing(&self) -> bool {
        self.state.mode != EditorMode::Normal || self.sequence != KeySequence::Complete
    }

    pub fn handle_key(&mut self, key: KeyEvent) {
        let can_paste = matches!(self.state.mode, EditorMode::Normal | EditorMode::Visual);
        let is_paste = matches!(key.code, KeyCode::Char('p' | 'P')) && !has_command_modifier(key);
        if can_paste && is_paste {
            self.paste_key = Some(key);
        } else {
            self.apply_key(key);
        }
    }

    /// What the last key asks of the clipboard.
    pub fn take_clipboard_command(&mut self) -> Option<ClipboardCommand> {
        if self.paste_key.is_some() {
            return Some(ClipboardCommand::Read);
        }
        let mut clipboard = self.clipboard.0.borrow_mut();
        if !std::mem::take(&mut clipboard.is_new) {
            return None;
        }
        Some(ClipboardCommand::Copy {
            label: size_label(&clipboard.text),
            text: with_line_break_at_end(&clipboard.text),
        })
    }

    /// Finishes the key that waits for the clipboard.
    pub fn clipboard_arrived(&mut self, text: &str) {
        let Some(key) = self.paste_key.take() else {
            return;
        };
        *self.clipboard.0.borrow_mut() = ClipboardText {
            text: with_line_break_at_start(&with_unix_line_ends(text)),
            is_new: false,
        };
        self.apply_key(key);
    }

    fn apply_key(&mut self, key: KeyEvent) {
        self.sequence = match self.state.mode {
            EditorMode::Normal => self.sequence.followed_by(key),
            EditorMode::Insert | EditorMode::Visual | EditorMode::Search => KeySequence::Complete,
        };
        self.events.on_key_event(key, &mut self.state);
    }

    /// Moves the cursor to the character under the pointer, and ends a selection.
    pub fn click(&mut self, position: Position) {
        self.forget_unfinished_command();
        self.send_mouse(MouseEventKind::Down(MouseButton::Left), position);
        // `edtui` stops at the last character, but new text belongs after the end of the line.
        if self.state.mode == EditorMode::Insert && self.is_after_the_line(position) {
            self.state.cursor.col += 1;
        }
    }

    /// Whether the place next to the pointer already belongs to the last character of the line.
    fn is_after_the_line(&mut self, position: Position) -> bool {
        let cursor = self.state.cursor;
        let length = self.state.lines.len_col(cursor.row).unwrap_or(0);
        let is_at_last_character = cursor.col + 1 == length;
        let Some(x) = position.x.checked_sub(1).filter(|_| is_at_last_character) else {
            return false;
        };
        self.send_mouse(
            MouseEventKind::Down(MouseButton::Left),
            Position { x, ..position },
        );
        let neighbor = std::mem::replace(&mut self.state.cursor, cursor);
        neighbor == cursor
    }

    /// The cursor moves only when its line leaves the view.
    pub fn scroll_by(&mut self, lines: isize) {
        let kind = if lines > 0 {
            MouseEventKind::ScrollDown
        } else {
            MouseEventKind::ScrollUp
        };
        let Some(position) = self.state.cursor_screen_position() else {
            return;
        };
        for _ in 0..lines.unsigned_abs() {
            self.send_mouse(kind, position);
        }
    }

    fn send_mouse(&mut self, kind: MouseEventKind, position: Position) {
        let event = MouseEvent {
            kind,
            column: position.x,
            row: position.y,
            modifiers: KeyModifiers::NONE,
        };
        self.events.on_mouse_event(event, &mut self.state);
    }

    /// Inserts the text without reading it as commands, and returns to the current mode.
    pub fn paste(&mut self, text: &str) {
        let mode = self.state.mode;
        if mode == EditorMode::Search {
            return;
        }
        if mode != EditorMode::Insert {
            self.leave_visual_mode();
            self.state.execute(SwitchMode(EditorMode::Insert));
        }
        self.insert(&with_unix_line_ends(text));
        if mode != EditorMode::Insert {
            self.state.execute(SwitchMode(EditorMode::Normal));
        }
    }

    /// Replaces the whole text in normal mode. One undo brings the old text back.
    pub fn load(&mut self, text: &str) {
        if self.state.mode != EditorMode::Normal {
            self.handle_key(KeyCode::Esc.into());
        }
        self.forget_unfinished_command();
        self.state.capture();
        self.state.lines = with_unix_line_ends(text).as_str().into();
        self.state.cursor = Index2::new(0, 0);
    }

    /// Works in insert mode, and leaves the cursor after the new text.
    pub fn replace(&mut self, range: Range<usize>, replacement: &str) {
        let old_length = self.text()[range.clone()].chars().count();
        self.move_cursor_to(range.end);
        if old_length > 0 {
            self.state.execute(DeleteChar(old_length));
        }
        self.insert(replacement);
    }

    fn insert(&mut self, text: &str) {
        for character in text.chars() {
            self.state.execute(InsertChar(character));
        }
    }

    pub fn cursor_offset(&self) -> usize {
        self.offset_of(self.state.cursor)
    }

    pub fn text(&self) -> String {
        self.state.lines.to_string()
    }

    pub fn statement_under_cursor(&self) -> Script {
        let text = self.text();
        let statement = statement_at(&text, self.cursor_offset());
        Script {
            text,
            statements: statement.into_iter().collect(),
        }
    }

    pub fn whole_text(&self) -> Script {
        let text = self.text();
        Script {
            statements: split_statements(&text),
            text,
        }
    }

    /// The statements in the selection, which ends as it does in Vim after a command.
    pub fn take_selection(&mut self) -> Script {
        let text = self.text();
        let range = self.take_selected_range(&text);
        let statements = split_statements(&text[range.clone()])
            .into_iter()
            .map(|span| StatementSpan {
                start: range.start + span.start,
                end: range.start + span.end,
            })
            .collect();
        Script { text, statements }
    }

    /// The selection, or the whole text if nothing is selected.
    pub fn take_text_to_save(&mut self) -> String {
        let text = self.text();
        if self.state.mode != EditorMode::Visual {
            return text;
        }
        let range = self.take_selected_range(&text);
        text[range].to_owned()
    }

    /// Does nothing while the user selects or searches, because both depend on the cursor.
    pub fn move_cursor_to(&mut self, offset: usize) {
        let text = self.text();
        let before = &text[..offset];
        let line_start = before.rfind('\n').map_or(0, |index| index + 1);
        let row = before.matches('\n').count();
        let column = before[line_start..].chars().count();
        let last_column = match self.state.mode {
            EditorMode::Normal => self.state.lines.len_col(row).unwrap_or(0).saturating_sub(1),
            EditorMode::Insert => column,
            EditorMode::Visual | EditorMode::Search => return,
        };
        self.state.cursor = Index2::new(row, column.min(last_column));
    }

    fn take_selected_range(&mut self, text: &str) -> Range<usize> {
        let range = self.selected_range(text);
        self.leave_visual_mode();
        range
    }

    fn selected_range(&self, text: &str) -> Range<usize> {
        let Some(selection) = &self.state.selection else {
            return 0..0;
        };
        let (first, last) = (selection.start(), selection.end());
        let start = self.offset_of(first);
        let last_character = self.offset_of(last);
        let end = text[last_character..]
            .chars()
            .next()
            .map_or(last_character, |character| {
                last_character + character.len_utf8()
            });
        start..end
    }

    fn leave_visual_mode(&mut self) {
        if self.state.mode == EditorMode::Visual {
            self.state.execute(SwitchMode(EditorMode::Normal));
            self.forget_unfinished_command();
        }
    }

    fn forget_unfinished_command(&mut self) {
        self.events = EditorEventHandler::default();
        self.sequence = KeySequence::Complete;
    }

    fn offset_of(&self, position: Index2) -> usize {
        let length = |line: &[char]| line.iter().map(|character| character.len_utf8()).sum();
        let lines_before: usize = (0..position.row)
            .filter_map(|row| self.state.lines.get(RowIndex::new(row)))
            .map(|line| length(line) + "\n".len())
            .sum();
        let line = self.state.lines.get(RowIndex::new(position.row));
        let line_before = line.map_or(0, |line| length(&line[..position.col.min(line.len())]));
        lines_before + line_before
    }
}

/// `edtui` marks copied lines with a line break in front, but other programs expect it at the end.
fn with_line_break_at_end(text: &str) -> String {
    match text.strip_prefix('\n') {
        Some(lines) => format!("{lines}\n"),
        None => text.to_owned(),
    }
}

fn with_line_break_at_start(text: &str) -> String {
    match text.strip_suffix('\n') {
        Some(lines) => format!("\n{lines}"),
        None => text.to_owned(),
    }
}

fn size_label(text: &str) -> String {
    let (count, unit) = match text.matches('\n').count() {
        0 => (text.chars().count(), "character"),
        breaks if text.starts_with('\n') => (breaks, "line"),
        breaks => (breaks + 1, "line"),
    };
    let plural = if count == 1 { "" } else { "s" };
    format!("{count} {unit}{plural}")
}

fn with_unix_line_ends(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

/// Follows commands of several keys in normal mode, such as `dt1` and `ciw`. `edtui` does not tell
/// that it waits for another key, and `1` or `q` must not leave the editor then.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum KeySequence {
    #[default]
    Complete,
    AfterOperator,
    BeforeLastKey,
}

impl KeySequence {
    fn followed_by(self, key: KeyEvent) -> Self {
        let KeyCode::Char(character) = key.code else {
            return Self::Complete;
        };
        match (self, character) {
            _ if has_command_modifier(key) => Self::Complete,
            (Self::Complete, 'c' | 'd') => Self::AfterOperator,
            (Self::Complete, 'f' | 't' | 'g' | 'y') => Self::BeforeLastKey,
            (Self::AfterOperator, 'f' | 't' | 'i') => Self::BeforeLastKey,
            _ => Self::Complete,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn editor(text: &str) -> Editor {
        Editor::new(text)
    }

    fn press(editor: &mut Editor, keys: &str) {
        for key in keys.chars() {
            // As terminals report capitals.
            let modifiers = if key.is_uppercase() {
                KeyModifiers::SHIFT
            } else {
                KeyModifiers::NONE
            };
            editor.handle_key(KeyEvent::new(KeyCode::Char(key), modifiers));
        }
    }

    fn statements(script: &Script) -> Vec<&str> {
        let statements = script.statements.iter();
        statements
            .map(|span| &script.text[span.start..span.end])
            .collect()
    }

    #[test]
    fn cursor_and_offsets_agree_after_wide_characters() {
        let text = "select '日本🎉';\n\nselect 'é', 2";
        let mut editor = editor(text);
        for (offset, _) in text.char_indices().filter(|(_, found)| *found != '\n') {
            editor.move_cursor_to(offset);
            assert_eq!(editor.offset_of(editor.state.cursor), offset);
        }
        editor.move_cursor_to(text.len());
        assert_eq!(
            editor.state.cursor,
            Index2::new(2, 12),
            "the last character"
        );
    }

    #[test]
    fn replacing_counts_characters_and_can_be_undone() {
        let text = "日本 cus\n;";
        let mut editor = editor(text);
        press(&mut editor, "i");
        let start = text.find("cus").unwrap();
        editor.replace(start..start + 3, "\"é\"");
        assert_eq!(editor.text(), "日本 \"é\"\n;");
        assert_eq!(editor.state.cursor, Index2::new(0, 6));

        editor.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        press(&mut editor, "u");
        assert_eq!(editor.text(), text);
    }

    #[test]
    fn loading_replaces_the_text_in_every_mode_and_can_be_undone() {
        for keys in ["", "i", "v", "V", "/", "d", "iyx"] {
            let mut editor = editor("select 1;\nselect 2");
            press(&mut editor, keys);
            let old_text = editor.text();
            editor.load("a\r\nb");
            assert_eq!(editor.text(), "a\nb", "{keys:?}");
            assert!(!editor.is_typing(), "{keys:?}");
            press(&mut editor, "u");
            assert_eq!(editor.text(), old_text, "{keys:?}");
        }
    }

    #[test]
    fn selection_runs_only_what_is_selected() {
        let mut editor = editor("select 1, 2; select 3");
        press(&mut editor, "v");
        for _ in 0..7 {
            press(&mut editor, "l");
        }
        assert_eq!(statements(&editor.take_selection()), ["select 1"]);
        assert_eq!(editor.mode(), EditorMode::Normal);

        press(&mut editor, "V");
        let script = editor.take_selection();
        assert_eq!(statements(&script), ["select 1, 2", "select 3"]);
    }

    #[test]
    fn selection_can_run_backwards_and_over_lines() {
        let mut editor = editor("select\n  '日', 1");
        press(&mut editor, "jlllvkhhh");
        assert_eq!(statements(&editor.take_selection()), ["select\n  '日"]);
    }

    #[test]
    fn commands_of_several_keys_own_the_app_keys() {
        for unfinished in ["f", "t", "df", "ci", "di", "d", "g", "y"] {
            let mut editor = editor("select q1");
            press(&mut editor, unfinished);
            assert!(editor.is_typing(), "{unfinished}");
            press(&mut editor, "q");
            assert!(!editor.is_typing(), "{unfinished}q");
        }
        let mut editor = editor("select q1");
        press(&mut editor, "dtq");
        assert_eq!(editor.text(), "q1");
    }

    #[test]
    fn copied_lines_reach_other_programs_as_lines_and_come_back() {
        let mut editor = editor("one\ntwo");
        press(&mut editor, "yy");
        let copied = ClipboardCommand::Copy {
            text: "one\n".into(),
            label: "1 line".into(),
        };
        assert_eq!(editor.take_clipboard_command(), Some(copied));
        assert_eq!(editor.take_clipboard_command(), None);

        press(&mut editor, "p");
        assert_eq!(
            editor.take_clipboard_command(),
            Some(ClipboardCommand::Read)
        );
        assert_eq!(editor.text(), "one\ntwo");
        editor.clipboard_arrived("from\r\noutside\r\n");
        assert_eq!(editor.text(), "one\nfrom\noutside\ntwo");
        assert_eq!(editor.take_clipboard_command(), None);
    }

    #[test]
    fn pasting_replaces_a_selection_and_the_old_text_stays_out_of_the_clipboard() {
        let mut editor = editor("select 1");
        press(&mut editor, "vlllll");
        press(&mut editor, "p");
        editor.clipboard_arrived("delete");
        assert_eq!(editor.text(), "delete 1");
        assert_eq!(editor.mode(), EditorMode::Normal);
        assert_eq!(editor.take_clipboard_command(), None);
    }

    #[test]
    fn a_new_editor_keeps_every_character() {
        for text in ["", "\n", "a\r\nb\rc\n\n", "\ttab\n"] {
            assert_eq!(Editor::new(text).text(), text);
        }
    }

    #[test]
    fn pasted_text_is_never_a_command() {
        for (mode, expected) in [("", "ddq\nx;a"), ("i", "ddq\nx;a"), ("v", "ddq\nx;a")] {
            let mut editor = editor("a");
            press(&mut editor, mode);
            editor.paste("ddq\r\nx;");
            assert_eq!(editor.text(), expected, "{mode:?}");
        }
    }
}
