use std::ops::Range;

use ratatui::Frame;
use ratatui::buffer::{Buffer, CellWidth};
use ratatui::layout::Rect;
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::Line;
use unicode_segmentation::UnicodeSegmentation;

use super::grid::NULL;
use super::text::{fit, visible_symbol, with_thousands_separators};
use super::{hints, input, theme};
use crate::app::{Hint, Scroll, Search, SearchState, TextInput};
use crate::json::{self, JsonTokenKind};

const TAB: &str = "    ";

pub fn is_json_type(type_name: &str) -> bool {
    matches!(type_name, "json" | "jsonb")
}

/// The full value of one cell, in lines that fit the screen.
#[derive(Debug)]
pub struct ViewerState {
    title: String,
    text: String,
    kind: Kind,
    /// The part of the text on each line of the screen, for `width`.
    lines: Vec<Range<usize>>,
    width: u16,
    height: u16,
    first_line: usize,
    search: Option<Search>,
    /// Where the search is in the text.
    current_match: Option<Range<usize>>,
}

/// Where a search goes. It continues at the other end of the text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MatchStep {
    Next,
    Previous,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// The text stands for a missing value.
    Placeholder,
    Text,
    Json,
}

impl ViewerState {
    /// Only the type decides whether the value is JSON.
    pub fn new(title: &str, type_name: Option<&str>, value: &Option<String>) -> Self {
        let is_json = type_name.is_some_and(is_json_type);
        let mut title = match type_name {
            Some(type_name) => format!("{title} ({type_name})"),
            None => title.to_owned(),
        };
        let (kind, text) = match value {
            None => (Kind::Placeholder, NULL.to_owned()),
            Some(value) if is_json => match json::format(value) {
                Ok(formatted) => (Kind::Json, formatted),
                Err(error) => {
                    title = format!("{title}, not formatted: {error}");
                    (Kind::Text, displayable(value))
                }
            },
            Some(value) => (Kind::Text, displayable(value)),
        };
        Self::of_kind(kind, title, text)
    }

    /// For a cell that has no value and is not `NULL` either.
    pub fn placeholder(title: &str, text: &str) -> Self {
        Self::of_kind(Kind::Placeholder, title.to_owned(), text.to_owned())
    }

    /// Shows every character of the text.
    pub fn exact(title: String, text: String) -> Self {
        Self::of_kind(Kind::Text, title, text)
    }

    fn of_kind(kind: Kind, title: String, text: String) -> Self {
        Self {
            title,
            text,
            kind,
            lines: Vec::new(),
            width: 0,
            height: 0,
            first_line: 0,
            search: None,
            current_match: None,
        }
    }

    /// Without wrapping.
    pub fn text_line_count(&self) -> usize {
        self.text.split('\n').count()
    }

    pub(crate) fn scroll(&mut self, scroll: Scroll) {
        let page = self.page_height().cast_signed();
        let half_page = (page / 2).max(1);
        match scroll {
            Scroll::LineDown => self.scroll_by(1),
            Scroll::LineUp => self.scroll_by(-1),
            Scroll::HalfPageDown => self.scroll_by(half_page),
            Scroll::HalfPageUp => self.scroll_by(-half_page),
            Scroll::PageDown => self.scroll_by(page),
            Scroll::PageUp => self.scroll_by(-page),
            Scroll::Start => self.first_line = 0,
            Scroll::End => self.first_line = self.last_scroll(),
        }
    }

    /// A positive number of lines scrolls down.
    pub fn scroll_by(&mut self, lines: isize) {
        let line = self.first_line.saturating_add_signed(lines);
        self.first_line = line.min(self.last_scroll());
    }

    pub(crate) fn search(&self) -> Option<&Search> {
        self.search.as_ref()
    }

    pub(crate) fn search_input(&mut self) -> Option<&mut TextInput> {
        self.search.as_mut().map(|search| &mut search.input)
    }

    pub(crate) fn start_search(&mut self) {
        self.current_match = None;
        self.search = Some(Search::default());
    }

    pub(crate) fn end_search(&mut self) {
        self.current_match = None;
        self.search = None;
    }

    /// An empty text ends the search.
    pub(crate) fn accept_search(&mut self) {
        match &mut self.search {
            Some(search) if !search.input.text().is_empty() => {
                search.state = SearchState::Browsing;
            }
            _ => self.end_search(),
        }
    }

    /// Starts at the current match, or at the top of the screen if that match is not visible.
    /// Ignores case. If nothing matches, the text does not move and the answer is `false`.
    pub(crate) fn go_to_match(&mut self, step: MatchStep) -> bool {
        let wanted = self.wanted();
        let visible = self.visible_text();
        let current = self
            .current_match
            .as_ref()
            .map(|current| current.start)
            .filter(|start| visible.contains(start));
        let end = self.text.len();
        let found = match step {
            MatchStep::Next => {
                let after_current = |start| start + first_char_length(&self.text[start..]);
                let start = current.map_or(visible.start, after_current);
                matches(&self.text, start..end, &wanted)
                    .next()
                    .or_else(|| matches(&self.text, 0..start, &wanted).next())
            }
            MatchStep::Previous => {
                let start = current.unwrap_or(visible.start);
                matches(&self.text, 0..start, &wanted)
                    .next_back()
                    .or_else(|| matches(&self.text, start..end, &wanted).next_back())
            }
        };
        let Some(found) = found else {
            return false;
        };
        if !visible.contains(&found.start) {
            let lines_up_to_match = self.lines.partition_point(|line| line.start <= found.start);
            let line = lines_up_to_match.saturating_sub(1);
            let centered = line.saturating_sub(self.page_height() / 2);
            self.first_line = centered.min(self.last_scroll());
        }
        self.current_match = Some(found);
        true
    }

    /// The characters to search, in lower case. There are none while the user still types.
    fn wanted(&self) -> Vec<char> {
        self.search
            .as_ref()
            .filter(|search| search.state == SearchState::Browsing)
            .map(|search| search.input.text().chars().flat_map(char::to_lowercase))
            .map(Iterator::collect)
            .unwrap_or_default()
    }

    /// The matches on the screen, also those that begin above it.
    fn visible_matches(&self) -> Vec<Range<usize>> {
        let wanted = self.wanted();
        let visible = self.visible_text();
        let start = self.text[..visible.start]
            .char_indices()
            .rev()
            .take(wanted.len())
            .last()
            .map_or(visible.start, |(index, _)| index);
        matches(&self.text, start..visible.end, &wanted).collect()
    }

    fn visible_text(&self) -> Range<usize> {
        match self.visible_lines() {
            [] => 0..0,
            [first, .., last] => first.start..last.end,
            [only] => only.clone(),
        }
    }

    fn page_height(&self) -> usize {
        self.height.max(1).into()
    }

    fn last_scroll(&self) -> usize {
        self.lines.len().saturating_sub(self.page_height())
    }

    /// Keeps the text at the top of the screen there when the width changes.
    fn fit_to(&mut self, area: Rect) {
        self.height = area.height;
        if self.width != area.width {
            let top = self.lines.get(self.first_line).map_or(0, |line| line.start);
            self.width = area.width;
            self.lines = wrap(&self.text, area.width);
            let lines_up_to_top = self.lines.partition_point(|line| line.start <= top);
            self.first_line = lines_up_to_top.saturating_sub(1);
        }
        self.first_line = self.first_line.min(self.last_scroll());
    }

    fn visible_lines(&self) -> &[Range<usize>] {
        let end = (self.first_line + usize::from(self.height)).min(self.lines.len());
        &self.lines[self.first_line..end]
    }

    /// The styles of the visible text, in order. A byte without a style is plain.
    fn styles(&self) -> Vec<(Range<usize>, Style)> {
        let (Some(first), Some(last)) = (self.visible_lines().first(), self.visible_lines().last())
        else {
            return Vec::new();
        };
        match self.kind {
            Kind::Placeholder => vec![(0..self.text.len(), Style::new().dim().italic())],
            Kind::Text => Vec::new(),
            Kind::Json => {
                // No token of formatted JSON contains a line break, so whole lines are enough.
                let start = self.text[..first.start]
                    .rfind('\n')
                    .map_or(0, |index| index + 1);
                let end = self.text[last.end..]
                    .find('\n')
                    .map_or(self.text.len(), |index| last.end + index);
                json::tokenize(&self.text[start..end])
                    .into_iter()
                    .map(|token| (start + token.start..start + token.end, style_of(token.kind)))
                    .collect()
            }
        }
    }
}

/// The colors come from the theme of the terminal.
pub(super) fn style_of(kind: JsonTokenKind) -> Style {
    match kind {
        JsonTokenKind::Key => Style::new().fg(Color::Cyan),
        JsonTokenKind::String => Style::new().fg(Color::Green),
        JsonTokenKind::Number => Style::new().fg(Color::Yellow),
        JsonTokenKind::Literal => Style::new().fg(Color::Magenta),
        JsonTokenKind::Punctuation => Style::new().dim(),
        JsonTokenKind::Invalid => Style::new().fg(Color::Red),
    }
}

/// Every match that starts in this part of the text. `wanted` must be in lower case, and nothing
/// matches if it is empty.
fn matches<'a>(
    text: &'a str,
    starts: Range<usize>,
    wanted: &'a [char],
) -> impl DoubleEndedIterator<Item = Range<usize>> + 'a {
    let first = starts.start;
    text[starts].char_indices().filter_map(move |(index, _)| {
        let start = first + index;
        let length = match_length(&text[start..], wanted)?;
        Some(start..start + length)
    })
}

/// How much of the start of the text matches. Compares without a copy, because the lower case of a
/// character can have another length.
fn match_length(text: &str, wanted: &[char]) -> Option<usize> {
    let mut rest = wanted.iter();
    for (index, character) in text.char_indices() {
        if rest.as_slice().is_empty() {
            break;
        }
        for lowercase in character.to_lowercase() {
            if rest.next().is_some_and(|wanted| *wanted != lowercase) {
                return None;
            }
        }
        if rest.as_slice().is_empty() {
            return Some(index + character.len_utf8());
        }
    }
    None
}

fn first_char_length(text: &str) -> usize {
    text.chars().next().map_or(0, char::len_utf8)
}

fn displayable(value: &str) -> String {
    value.replace("\r\n", "\n").replace('\t', TAB)
}

fn wrap(text: &str, width: u16) -> Vec<Range<usize>> {
    if width == 0 {
        return Vec::new();
    }
    let mut lines = Vec::new();
    let mut start = 0;
    for line in text.split('\n') {
        let end = start + line.len();
        loop {
            let length = wrapped_length(&text[start..end], width);
            lines.push(start..start + length);
            start += length;
            if start == end {
                break;
            }
        }
        start = end + 1;
    }
    lines
}

/// How much of the line fits, preferably up to a space. A space at the end may stick out. At least
/// one character counts as fitting.
fn wrapped_length(line: &str, width: u16) -> usize {
    let window = &line.as_bytes()[..line.len().min(usize::from(width) + 1)];
    let fitting = if window.iter().all(|byte| matches!(byte, b' '..=b'~')) {
        usize::from(width).min(line.len())
    } else {
        let mut space = width;
        let fitting: usize = line
            .graphemes(true)
            .map_while(|grapheme| {
                space = space.checked_sub(visible_symbol(grapheme).cell_width())?;
                Some(grapheme.len())
            })
            .sum();
        fitting.max(line.graphemes(true).next().map_or(0, str::len))
    };
    if fitting == line.len() {
        return fitting;
    }
    if line[fitting..].starts_with(' ') {
        return fitting + 1;
    }
    match line[..fitting].rfind(' ') {
        // A break after the indentation alone would leave an empty line.
        Some(space) if !line[..space].trim_start().is_empty() => space + 1,
        _ => fitting,
    }
}

/// The hints stand below the text.
pub(crate) fn render(viewer: &mut ViewerState, hints: &[Hint], frame: &mut Frame, area: Rect) {
    let block = theme::block(true);
    let inner = block.inner(area);
    viewer.fit_to(inner);
    let title = fit(&format!(" {} ", viewer.title), area.width).text;
    let position = format!(" {} ", position(viewer));
    let borders_and_spaces = 4;
    let taken = position.chars().count() + borders_and_spaces;
    let mut keys = hints::line(hints, usize::from(area.width).saturating_sub(taken));
    if !keys.spans.is_empty() {
        keys.spans.insert(0, " ".into());
        keys.push_span(" ");
    }
    let mut block = block.title(theme::title(title, true));
    if let Some(search) = &viewer.search {
        block = block.title_bottom(input::search_line(search, area.width / 2));
    }
    let block = block
        .title_bottom(keys)
        .title_bottom(Line::from(position).dim().right_aligned());
    frame.render_widget(block, area);

    let styles = viewer.styles();
    let matches = viewer.visible_matches();
    for (row, line) in inner.rows().zip(viewer.visible_lines()) {
        render_line(&viewer.text, line, &styles, row, frame.buffer_mut());
        for found in &matches {
            highlight(
                &viewer.text,
                line,
                found,
                theme::search_match(),
                row,
                frame.buffer_mut(),
            );
        }
        // Last, because matches can overlap.
        if let Some(current) = &viewer.current_match {
            highlight(
                &viewer.text,
                line,
                current,
                theme::selected_range(),
                row,
                frame.buffer_mut(),
            );
        }
    }
}

fn position(viewer: &ViewerState) -> String {
    let first = viewer.first_line as u64;
    let shown = viewer.visible_lines().len() as u64;
    let total = viewer.lines.len() as u64;
    format!(
        "lines {}–{} of {}",
        with_thousands_separators(first + 1),
        with_thousands_separators(first + shown),
        with_thousands_separators(total)
    )
}

fn render_line(
    text: &str,
    line: &Range<usize>,
    styles: &[(Range<usize>, Style)],
    area: Rect,
    buffer: &mut Buffer,
) {
    let mut x = area.x;
    let mut draw = |part: Range<usize>, style: Style| {
        let symbols: String = text[part].graphemes(true).map(visible_symbol).collect();
        let space = usize::from(area.right() - x);
        (x, _) = buffer.set_stringn(x, area.y, symbols, space, style);
    };
    let mut position = line.start;
    let first = styles.partition_point(|(range, _)| range.end <= line.start);
    for (range, style) in &styles[first..] {
        if range.start >= line.end {
            break;
        }
        let start = range.start.max(position);
        let end = range.end.min(line.end);
        draw(position..start, Style::new());
        draw(start..end, *style);
        position = end;
    }
    draw(position..line.end, Style::new());
}

/// Colors the part of a drawn line that is in the range.
fn highlight(
    text: &str,
    line: &Range<usize>,
    range: &Range<usize>,
    style: Style,
    area: Rect,
    buffer: &mut Buffer,
) {
    let start = range.start.max(line.start);
    let end = range.end.min(line.end);
    if start >= end {
        return;
    }
    let width_of = |part: Range<usize>| -> u16 {
        let graphemes = text[part].graphemes(true);
        graphemes
            .map(|grapheme| visible_symbol(grapheme).cell_width())
            .sum()
    };
    let part = Rect {
        x: area.x + width_of(line.start..start),
        width: width_of(start..end),
        ..area
    };
    buffer.set_style(part.intersection(area), Style::reset().patch(style));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wrapped(text: &str, width: u16) -> Vec<&str> {
        wrap(text, width)
            .into_iter()
            .map(|line| &text[line])
            .collect()
    }

    fn viewer(type_name: &str, value: &str) -> ViewerState {
        ViewerState::new("c", Some(type_name), &Some(value.to_owned()))
    }

    #[test]
    fn long_lines_wrap_at_spaces_when_there_are_any() {
        assert_eq!(wrapped("ab cde fgh", 6), ["ab cde ", "fgh"]);
        assert_eq!(wrapped("ab cde fgh", 5), ["ab ", "cde ", "fgh"]);
        assert_eq!(wrapped("abcdefgh", 3), ["abc", "def", "gh"]);
        assert_eq!(wrapped("    abcdefgh", 6), ["    ab", "cdefgh"]);
        assert_eq!(wrapped("a\n\nb\n", 5), ["a", "", "b", ""]);
        assert_eq!(wrapped("", 5), [""]);
    }

    #[test]
    fn wide_characters_wrap_by_their_width() {
        assert_eq!(wrapped("日本語", 5), ["日本", "語"]);
        assert_eq!(wrapped("日本", 1), ["日", "本"]);
        assert_eq!(wrapped("👩‍👩‍👧‍👦👩‍👩‍👧‍👦", 3), ["👩‍👩‍👧‍👦", "👩‍👩‍👧‍👦"]);
        assert_eq!(wrapped("ab", 0), Vec::<&str>::new());
    }

    #[test]
    fn only_the_type_makes_a_value_json() {
        let json = r#"{"a":1}"#;
        assert_eq!(viewer("json", json).text, "{\n  \"a\": 1\n}");
        assert_eq!(viewer("jsonb", json).kind, Kind::Json);
        for type_name in ["text", "_jsonb", "json[]"] {
            let viewer = viewer(type_name, json);
            assert_eq!((viewer.kind, viewer.text.as_str()), (Kind::Text, json));
        }
    }

    #[test]
    fn half_pages_scroll_by_half_the_height_and_at_least_one_line() {
        let text = "line\n".repeat(100);
        for (height, half) in [(10, 5), (7, 3), (1, 1)] {
            let mut viewer = viewer("text", &text);
            viewer.fit_to(Rect::new(0, 0, 40, height));
            viewer.scroll(Scroll::HalfPageDown);
            viewer.scroll(Scroll::HalfPageDown);
            assert_eq!(viewer.first_line, 2 * half);
            viewer.scroll(Scroll::HalfPageUp);
            assert_eq!(viewer.first_line, half);
        }
    }

    fn searching(text: &str, wanted: &str, height: u16) -> ViewerState {
        let mut viewer = viewer("text", text);
        viewer.fit_to(Rect::new(0, 0, 40, height));
        viewer.start_search();
        viewer.search_input().unwrap().paste(wanted);
        viewer.accept_search();
        viewer
    }

    #[test]
    fn search_ignores_case_and_continues_at_the_other_end() {
        let mut viewer = searching("ÄPFEL İx äpfel", "äpfel", 5);
        let mut go = |step| {
            assert!(viewer.go_to_match(step));
            viewer.current_match.clone().unwrap().start
        };
        assert_eq!(go(MatchStep::Next), 0);
        assert_eq!(go(MatchStep::Next), 11);
        assert_eq!(go(MatchStep::Next), 0);
        assert_eq!(go(MatchStep::Previous), 11);
        assert_eq!(go(MatchStep::Previous), 0);
        assert!(!searching("abc", "abcd", 5).go_to_match(MatchStep::Next));
        assert!(!searching("", "a", 5).go_to_match(MatchStep::Previous));
    }

    #[test]
    fn search_scrolls_to_the_match_and_starts_where_the_user_is() {
        let text: String = (0..100).map(|n| format!("line {n}.\n")).collect();
        let mut viewer = searching(&text, "5.", 10);
        let line_of_match = |viewer: &mut ViewerState, step| {
            assert!(viewer.go_to_match(step));
            let start = viewer.current_match.clone().unwrap().start;
            assert!(viewer.visible_text().contains(&start));
            text[..start].matches('\n').count()
        };
        assert_eq!(line_of_match(&mut viewer, MatchStep::Next), 5);
        assert_eq!(viewer.first_line, 0, "it was visible");
        assert_eq!(line_of_match(&mut viewer, MatchStep::Next), 15);
        assert_eq!(viewer.first_line, 10);
        viewer.scroll_by(40);
        assert_eq!(line_of_match(&mut viewer, MatchStep::Next), 55);
        viewer.scroll(Scroll::Start);
        assert_eq!(line_of_match(&mut viewer, MatchStep::Previous), 95);
    }

    #[test]
    fn matches_that_wrap_are_visible_from_both_sides() {
        let mut viewer = searching("abcdef", "cd", 1);
        viewer.fit_to(Rect::new(0, 0, 3, 1));
        assert_eq!(viewer.visible_matches(), vec![2..4; 1]);
        viewer.scroll_by(1);
        assert_eq!(viewer.visible_matches(), vec![2..4; 1]);
    }

    #[test]
    fn changing_the_width_keeps_the_top_line() {
        let text: String = (0..500).map(|n| format!("line number {n}\n")).collect();
        let mut viewer = viewer("text", &text);
        viewer.fit_to(Rect::new(0, 0, 40, 10));
        viewer.scroll_by(100);
        viewer.fit_to(Rect::new(0, 0, 8, 10));
        let top = viewer.visible_lines()[0].clone();
        assert!(text[top.start..].starts_with("line number 100\n"));
        viewer.fit_to(Rect::new(0, 0, 40, 10));
        assert_eq!(viewer.first_line, 100);
        viewer.scroll(Scroll::End);
        assert_eq!(viewer.visible_lines().last().unwrap().end, text.len());
    }
}
