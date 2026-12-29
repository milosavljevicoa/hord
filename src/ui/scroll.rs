use ratatui::layout::{Position, Rect};

/// Where a list with a selected item is on the screen, and which part of it shows.
#[derive(Debug, Clone, Copy, Default)]
pub struct ListView {
    /// Set while drawing.
    pub area: Rect,
    /// The first visible item.
    pub offset: usize,
}

impl ListView {
    /// Moves the offset as little as possible, so that the selected item is visible and no space is
    /// wasted after the last item.
    pub fn show(&mut self, area: Rect, selected: usize, count: usize) {
        self.area = area;
        self.offset = self
            .offset
            .min(count.saturating_sub(self.height()))
            .min(selected)
            .max((selected + 1).saturating_sub(self.height()));
    }

    /// Scrolls, and returns the item to select: the old one, unless it leaves the view.
    pub fn scroll_by(&mut self, lines: isize, selected: usize, count: usize) -> usize {
        let last_offset = count.saturating_sub(self.height());
        self.offset = self.offset.saturating_add_signed(lines).min(last_offset);
        selected.clamp(self.offset, self.offset + self.height() - 1)
    }

    pub fn item_at(&self, position: Position, count: usize) -> Option<usize> {
        if !self.area.contains(position) {
            return None;
        }
        let item = self.offset + usize::from(position.y - self.area.y);
        (item < count).then_some(item)
    }

    fn height(&self) -> usize {
        self.area.height.max(1).into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(offset: usize, height: u16) -> ListView {
        let area = Rect::new(2, 1, 20, height);
        ListView { area, offset }
    }

    fn offset_showing(offset: usize, selected: usize, count: usize, height: u16) -> usize {
        let mut view = view(offset, height);
        view.show(view.area, selected, count);
        view.offset
    }

    #[test]
    fn moves_only_when_the_selection_leaves_the_view() {
        assert_eq!(offset_showing(5, 7, 100, 10), 5);
        assert_eq!(offset_showing(5, 3, 100, 10), 3);
        assert_eq!(offset_showing(5, 15, 100, 10), 6);
    }

    #[test]
    fn fills_the_view_after_the_list_shrinks_or_the_view_grows() {
        assert_eq!(offset_showing(90, 95, 100, 30), 70);
        assert_eq!(offset_showing(5, 2, 3, 10), 0);
        assert_eq!(offset_showing(0, 0, 0, 0), 0);
    }

    #[test]
    fn scrolling_takes_the_selection_along_only_at_the_edge() {
        let scrolled = |lines, selected| {
            let mut view = view(50, 10);
            let selected = view.scroll_by(lines, selected, 100);
            (view.offset, selected)
        };
        assert_eq!(scrolled(3, 55), (53, 55));
        assert_eq!(scrolled(3, 50), (53, 53));
        assert_eq!(scrolled(-3, 59), (47, 56));
        assert_eq!(scrolled(-99, 55), (0, 9));
        assert_eq!(scrolled(99, 55), (90, 90));
        assert_eq!(view(0, 10).scroll_by(3, 1, 2), 1, "a short list stays");
        assert_eq!(view(0, 10).scroll_by(3, 0, 0), 0);
    }

    #[test]
    fn only_lines_with_an_item_have_one() {
        let at = |x, y| view(5, 10).item_at(Position::new(x, y), 8);
        assert_eq!(at(2, 1), Some(5));
        assert_eq!(at(21, 3), Some(7));
        assert_eq!(at(21, 4), None, "after the last item");
        assert_eq!(at(2, 0), None, "above the list");
        assert_eq!(at(1, 1), None, "beside the list");
    }
}
