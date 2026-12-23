//! What windows with something to type or a long list share: one line of editable text, and
//! which rows of a list are in sight.

use std::ops::Range;

use ratatui::Frame;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::Line;
use ratatui::widgets::Paragraph;

use super::hits::width;
use super::overlay::Key;

/// One line of text and the cursor in it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Field {
    text: Vec<char>,
    cursor: usize,
    /// All of the text is chosen: what is typed replaces it.
    chosen: bool,
}

impl Field {
    pub fn new(text: &str) -> Field {
        let text: Vec<char> = text.chars().collect();
        let cursor = text.len();
        Field {
            text,
            cursor,
            chosen: false,
        }
    }

    /// The same with all of the text chosen, for a value that is mostly replaced.
    pub fn chosen(text: &str) -> Field {
        let field = Field::new(text);
        let chosen = !field.is_empty();
        Field { chosen, ..field }
    }

    fn clear(&mut self) {
        self.text.clear();
        self.cursor = 0;
        self.chosen = false;
    }

    pub fn value(&self) -> String {
        self.text.iter().collect()
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// Inserts at the cursor; line breaks and other controls are left out.
    pub fn insert(&mut self, text: &str) {
        if std::mem::take(&mut self.chosen) {
            self.clear();
        }
        for c in text.chars().filter(|c| !c.is_control()) {
            self.text.insert(self.cursor, c);
            self.cursor += 1;
        }
    }

    /// Does an editing key; `true` when the text changed.
    pub fn key(&mut self, key: Key) -> bool {
        match key {
            Key::Char(c) => self.insert(c.encode_utf8(&mut [0; 4])),
            Key::Clear => self.clear(),
            Key::Backspace | Key::Delete if self.chosen => self.clear(),
            Key::Backspace if self.cursor > 0 => {
                self.cursor -= 1;
                self.text.remove(self.cursor);
            }
            Key::Delete if self.cursor < self.text.len() => {
                self.text.remove(self.cursor);
            }
            _ => {
                let moves = [Key::Left, Key::Right, Key::Home, Key::End].contains(&key);
                let chosen = moves && std::mem::take(&mut self.chosen);
                self.cursor = match key {
                    // From chosen text an arrow goes to its end on that side.
                    Key::Left if chosen => 0,
                    Key::Left => self.cursor.saturating_sub(1),
                    Key::Right => (self.cursor + 1).min(self.text.len()),
                    Key::Home => 0,
                    Key::End => self.text.len(),
                    _ => self.cursor,
                };
                return false;
            }
        }
        true
    }

    /// Draws the text at `rect` with the cursor; a long one scrolls so that it stays in sight.
    pub fn draw(&self, frame: &mut Frame<'_>, rect: Rect, style: Style) {
        let before = |from: usize| width(&self.text[from..self.cursor].iter().collect::<String>());
        let hidden = (0..self.cursor).find(|from| before(*from) < rect.width);
        let start = hidden.unwrap_or(self.cursor);
        let shown: String = self.text[start..].iter().collect();
        let words = match self.chosen {
            true => Style::default().add_modifier(Modifier::REVERSED),
            false => Style::default(),
        };
        let line = Line::styled(shown, words);
        frame.render_widget(Paragraph::new(line).style(style), rect);
        frame.set_cursor_position(Position::new(rect.x + before(start), rect.y));
    }
}

/// The rows of a list of `count` that are in sight where `room` fit, the selected one last or
/// earlier.
pub fn in_sight(count: usize, selected: Option<usize>, room: usize) -> Range<usize> {
    let first = selected.map_or(0, |s| (s + 1).saturating_sub(room));
    first..count.min(first + room)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_edited_at_the_cursor() {
        let mut field = Field::new("shp");
        assert!(!field.key(Key::Left));
        assert!(field.key(Key::Char('o')));
        assert_eq!(field.value(), "shop");
        assert!(field.key(Key::Delete));
        assert!(!field.key(Key::Delete), "nothing after it");
        assert!(!field.key(Key::Home));
        assert!(!field.key(Key::Backspace), "nothing before it");
        field.insert("ş\r\n");
        assert_eq!(field.value(), "şsho");
    }

    #[test]
    fn the_selected_row_is_always_in_sight() {
        for count in 0..12 {
            for selected in 0..count {
                for room in 1..12 {
                    let rows = in_sight(count, Some(selected), room);
                    assert!(rows.contains(&selected) && rows.len() == room.min(count));
                }
            }
        }
        assert_eq!(in_sight(9, None, 4), 0..4);
    }
}
