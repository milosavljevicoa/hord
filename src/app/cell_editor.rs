use crossterm::event::KeyEvent;

use super::changes::RowRef;
use super::editor::Editor;
use super::keys::CellEditorAction;
use crate::json;
use crate::ui::viewer::is_json_type;

/// Longer texts get the whole space of the panels.
const MAX_SMALL_LENGTH: usize = 200;

const RETURN_SYMBOL: char = '␍';

/// Edits one cell of a preview.
pub(crate) struct CellEditor {
    pub title: String,
    pub editor: Editor,
    pub is_json: bool,
    /// Why the text cannot be saved.
    pub error: Option<String>,
    target: CellTarget,
    shown: ShownValue,
    /// Whether the text ever differed from the first one. For a cell without a value, this tells an
    /// empty text from no change.
    was_changed: bool,
}

/// The cell to change, and the value it has before.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CellTarget {
    pub row: RowRef,
    pub column: usize,
    /// `None` is `NULL` or no value yet.
    pub value: Option<String>,
}

/// The value as the editor shows it.
struct ShownValue {
    text: String,
    returns: CarriageReturns,
}

/// What stands for the carriage returns of a value, which the editor would draw as nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CarriageReturns {
    Unchanged,
    /// Every line ends with one, so the editor shows none.
    BeforeEveryLineBreak,
    /// `RETURN_SYMBOL` stands for each.
    Marked,
}

pub(crate) enum CellEditorEnd {
    Unchanged,
    Changed { target: CellTarget, new: String },
}

impl CellEditor {
    pub fn new(title: String, type_name: &str, target: CellTarget) -> Self {
        let is_json = is_json_type(type_name);
        let shown = ShownValue::new(target.value.as_deref().unwrap_or_default(), is_json);
        Self {
            title,
            editor: Editor::new(&shown.text),
            is_json,
            error: None,
            target,
            shown,
            was_changed: false,
        }
    }

    pub fn is_large(&self) -> bool {
        self.is_json || self.shown.text.len() > MAX_SMALL_LENGTH || self.shown.text.contains('\n')
    }

    pub fn has_value(&self) -> bool {
        self.target.value.is_some()
    }

    pub fn perform(&mut self, action: CellEditorAction) -> Option<CellEditorEnd> {
        self.error = None;
        match action {
            CellEditorAction::Save => self.save(),
            CellEditorAction::Close => Some(CellEditorEnd::Unchanged),
        }
    }

    pub fn type_key(&mut self, key: KeyEvent) {
        self.error = None;
        self.editor.handle_key(key);
        self.follow_change();
    }

    pub fn paste(&mut self, text: &str) {
        self.editor.paste(text);
        self.follow_change();
    }

    pub fn clipboard_arrived(&mut self, text: &str) {
        self.editor.clipboard_arrived(text);
        self.follow_change();
    }

    /// Only a cell without a value needs this, and its text is short at first.
    fn follow_change(&mut self) {
        self.was_changed =
            self.was_changed || self.has_value() || self.editor.text() != self.shown.text;
    }

    fn save(&mut self) -> Option<CellEditorEnd> {
        let text = self.editor.text();
        if !self.was_changed || self.has_value() && text == self.shown.text {
            return Some(CellEditorEnd::Unchanged);
        }
        if self.is_json
            && let Err(error) = json::validate(&text)
        {
            self.error = Some(format!("Invalid JSON, not saved: {error}"));
            return None;
        }
        Some(CellEditorEnd::Changed {
            target: self.target.clone(),
            new: self.shown.restore_returns(text),
        })
    }
}

impl ShownValue {
    fn new(value: &str, is_json: bool) -> Self {
        let formatted = is_json.then(|| json::format(value).ok()).flatten();
        let text = formatted.unwrap_or_else(|| value.to_owned());
        if !text.contains('\r') {
            return Self {
                text,
                returns: CarriageReturns::Unchanged,
            };
        }
        let unix = text.replace("\r\n", "\n");
        if unix.replace('\n', "\r\n") == text {
            return Self {
                text: unix,
                returns: CarriageReturns::BeforeEveryLineBreak,
            };
        }
        if text.contains(RETURN_SYMBOL) {
            return Self {
                text,
                returns: CarriageReturns::Unchanged,
            };
        }
        Self {
            text: text.replace('\r', &RETURN_SYMBOL.to_string()),
            returns: CarriageReturns::Marked,
        }
    }

    fn restore_returns(&self, text: String) -> String {
        match self.returns {
            CarriageReturns::Unchanged => text,
            CarriageReturns::BeforeEveryLineBreak => text.replace('\n', "\r\n"),
            CarriageReturns::Marked => text.replace(RETURN_SYMBOL, "\r"),
        }
    }
}

#[cfg(test)]
mod tests {
    use crossterm::event::{KeyCode, KeyModifiers};

    use super::*;

    fn cell_editor(type_name: &str, value: Option<&str>) -> CellEditor {
        let target = CellTarget {
            row: RowRef::New(0),
            column: 0,
            value: value.map(str::to_owned),
        };
        CellEditor::new("t.c".into(), type_name, target)
    }

    fn type_keys(editor: &mut CellEditor, keys: &str) {
        for key in keys.chars() {
            let code = match key {
                '\x1b' => KeyCode::Esc,
                '\x08' => KeyCode::Backspace,
                key => KeyCode::Char(key),
            };
            let modifiers = if key.is_uppercase() {
                KeyModifiers::SHIFT
            } else {
                KeyModifiers::NONE
            };
            editor.type_key(KeyEvent::new(code, modifiers));
        }
    }

    /// The new value, or nothing if the cell stays as it is.
    fn saved(editor: &mut CellEditor) -> Option<String> {
        let end = editor.perform(CellEditorAction::Save);
        match end.expect("the text can be saved") {
            CellEditorEnd::Unchanged => None,
            CellEditorEnd::Changed { new, .. } => Some(new),
        }
    }

    #[test]
    fn unchanged_text_is_no_change_even_after_formatting() {
        for (type_name, value) in [
            ("jsonb", Some(r#"{"a":1}"#)),
            ("json", Some("null")),
            ("json", None),
            ("text", None),
            ("text", Some("a\r\nb\n\rc")),
        ] {
            assert_eq!(saved(&mut cell_editor(type_name, value)), None);
        }
    }

    #[test]
    fn line_ends_stay_as_they_were() {
        for (value, expected) in [
            ("a\r\nb\r\n", "!a\r\nb\r\n"),
            ("a\nb\n", "!a\nb\n"),
            ("a\r\nb\nc\rd", "!a\r\nb\nc\rd"),
            ("a\r\nb\n␍", "!a\r\nb\n␍"),
        ] {
            let mut editor = cell_editor("text", Some(value));
            type_keys(&mut editor, "i!");
            assert_eq!(saved(&mut editor).as_deref(), Some(expected));
        }
    }

    #[test]
    fn null_becomes_an_empty_text_only_on_purpose() {
        let mut editor = cell_editor("text", None);
        type_keys(&mut editor, "ix\x08");
        assert_eq!(saved(&mut editor).as_deref(), Some(""));
        let mut editor = cell_editor("text", Some("x"));
        type_keys(&mut editor, "x");
        assert_eq!(saved(&mut editor).as_deref(), Some(""));
    }

    #[test]
    fn invalid_json_keeps_the_text_and_names_the_place() {
        let mut editor = cell_editor("jsonb", Some(r#"{"a":1}"#));
        type_keys(&mut editor, "jA,\x1b");
        assert!(editor.save().is_none());
        assert_eq!(editor.editor.text(), "{\n  \"a\": 1,\n}");
        let error = editor.error.clone().unwrap();
        assert!(error.contains("line 3, column 1"), "{error}");
        type_keys(&mut editor, "x");
        assert_eq!(
            saved(&mut editor),
            None,
            "the comma is gone again, so nothing changed"
        );
    }
}
