//! What the tests of the interface share.
#![allow(clippy::unwrap_used)]

use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Cell;
use ratatui::layout::Rect;
use weavr_types::SessionId;

use super::app::App;
use super::keys::{MouseButton, MouseEvent, MouseKind};
use super::view;

pub(super) fn sid(c: char) -> SessionId {
    SessionId::parse(&format!("ses_{}", c.to_string().repeat(32))).unwrap()
}

/// The screen of this size, row by row.
pub(super) fn rows(app: &App, (width, height): (u16, u16)) -> Vec<String> {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal.draw(|f| view::render(app, f)).unwrap();
    let cells = terminal.backend().buffer().content();
    let row = |r: &[Cell]| r.iter().map(Cell::symbol).collect();
    cells.chunks(usize::from(width)).map(row).collect()
}

pub(super) fn whole((width, height): (u16, u16)) -> Rect {
    Rect::new(0, 0, width, height)
}

/// The left button goes down there.
pub(super) fn press(col: u16, row: u16) -> MouseEvent {
    MouseEvent {
        kind: MouseKind::Press(MouseButton::Left),
        col,
        row,
        mods: 0,
    }
}
