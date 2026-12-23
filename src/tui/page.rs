//! Brings a frame to the terminal in one write. The console of Windows takes every write as a
//! round trip to another process, and drawing makes many small ones: on a busy computer a
//! frame took most of a second, and keys waited behind it.

use std::cell::RefCell;
use std::io::{self, Write};
use std::rc::Rc;

/// Collects what is drawn until [`Page::send`].
pub struct Page<W: Write> {
    next: Rc<RefCell<Vec<u8>>>,
    last: Vec<u8>,
    out: W,
}

/// The end the drawing writes to. Its `flush` does nothing: the frame is not complete yet.
pub struct Pen(Rc<RefCell<Vec<u8>>>);

impl<W: Write> Page<W> {
    pub fn new(out: W) -> Page<W> {
        Page {
            next: Rc::default(),
            last: Vec::new(),
            out,
        }
    }

    pub fn pen(&self) -> Pen {
        Pen(Rc::clone(&self.next))
    }

    /// Writes what was drawn. The same bytes a second time change nothing, because a frame
    /// names every place it writes to; they are what is left when only the cursor is placed.
    pub fn send(&mut self) -> io::Result<()> {
        let next = std::mem::take(&mut *self.next.borrow_mut());
        if next == self.last {
            return Ok(());
        }
        self.out.write_all(&next)?;
        self.out.flush()?;
        self.last = next;
        Ok(())
    }
}

impl Write for Pen {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.borrow_mut().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use ratatui::backend::CrosstermBackend;
    use ratatui::layout::{Position, Rect};
    use ratatui::widgets::Paragraph;
    use ratatui::{Terminal, TerminalOptions, Viewport};

    #[derive(Default)]
    struct Writes(Rc<RefCell<Vec<usize>>>);

    impl Write for Writes {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.borrow_mut().push(bytes.len());
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_frame_is_one_write_and_the_same_one_is_none() {
        let writes = Writes::default();
        let seen = Rc::clone(&writes.0);
        let mut page = Page::new(writes);
        let viewport = Viewport::Fixed(Rect::new(0, 0, 80, 24));
        let backend = CrosstermBackend::new(page.pen());
        let mut terminal = Terminal::with_options(backend, TerminalOptions { viewport }).unwrap();
        let mut show = |text: &str, x: u16| {
            terminal
                .draw(|frame| {
                    frame.render_widget(Paragraph::new(text), frame.area());
                    frame.set_cursor_position(Position { x, y: 1 });
                })
                .unwrap();
            page.send().unwrap();
            seen.borrow().len()
        };
        assert_eq!(show("shop-api\nready", 0), 1);
        // The first frame drew text, this one only places the cursor.
        assert_eq!(show("shop-api\nready", 0), 2);
        assert_eq!(show("shop-api\nready", 0), 2);
        assert_eq!(show("shop-api\nready", 1), 3, "the cursor moved");
        assert_eq!(show("shop-api\nready.", 1), 4, "the text changed");
    }
}
