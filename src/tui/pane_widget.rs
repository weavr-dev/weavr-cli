//! Draws a session's screen (kept by a vt100 parser) into a ratatui buffer, cell by cell.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};

/// Copies the visible part of `screen` into `area` of `buf`.
pub fn draw_screen(screen: &vt100::Screen, area: Rect, buf: &mut Buffer) {
    for row in 0..area.height {
        for col in 0..area.width {
            let Some(cell) = screen.cell(row, col) else {
                continue;
            };
            if cell.is_wide_continuation() {
                continue;
            }
            let Some(target) = buf.cell_mut((area.x + col, area.y + row)) else {
                continue;
            };
            let contents = cell.contents();
            target.set_symbol(if contents.is_empty() { " " } else { contents });
            target.set_style(cell_style(cell));
        }
    }
}

pub fn color(c: vt100::Color) -> Color {
    match c {
        vt100::Color::Default => Color::Reset,
        vt100::Color::Idx(i) => Color::Indexed(i),
        vt100::Color::Rgb(r, g, b) => Color::Rgb(r, g, b),
    }
}

pub fn cell_style(cell: &vt100::Cell) -> Style {
    let mut modifier = Modifier::empty();
    for (on, m) in [
        (cell.bold(), Modifier::BOLD),
        (cell.italic(), Modifier::ITALIC),
        (cell.underline(), Modifier::UNDERLINED),
        (cell.inverse(), Modifier::REVERSED),
    ] {
        if on {
            modifier |= m;
        }
    }
    Style::default()
        .fg(color(cell.fgcolor()))
        .bg(color(cell.bgcolor()))
        .add_modifier(modifier)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use std::num::NonZeroU16;

    use super::*;

    fn parser(rows: u16, cols: u16) -> vt100::Parser {
        vt100::Parser::new(
            NonZeroU16::new(rows).unwrap(),
            NonZeroU16::new(cols).unwrap(),
            0,
        )
    }

    #[test]
    fn text_lands_inside_the_area() {
        let mut p = parser(3, 10);
        p.process("ab\r\nçğ".as_bytes());
        let mut buf = Buffer::empty(Rect::new(0, 0, 14, 5));
        draw_screen(p.screen(), Rect::new(2, 1, 10, 3), &mut buf);
        assert_eq!(buf[(2, 1)].symbol(), "a");
        assert_eq!(buf[(3, 1)].symbol(), "b");
        assert_eq!(buf[(2, 2)].symbol(), "ç");
        assert_eq!(buf[(3, 2)].symbol(), "ğ");
        assert_eq!(buf[(0, 0)].symbol(), " ");
    }

    #[test]
    fn colors_and_bold_are_kept() {
        let mut p = parser(1, 10);
        p.process(b"\x1b[1;31mR\x1b[0m\x1b[38;2;1;2;3mG");
        let mut buf = Buffer::empty(Rect::new(0, 0, 10, 1));
        draw_screen(p.screen(), Rect::new(0, 0, 10, 1), &mut buf);
        assert_eq!(buf[(0, 0)].fg, Color::Indexed(1));
        assert!(buf[(0, 0)].modifier.contains(Modifier::BOLD));
        assert_eq!(buf[(1, 0)].fg, Color::Rgb(1, 2, 3));
    }

    #[test]
    fn a_smaller_area_clips_the_screen() {
        let mut p = parser(5, 20);
        p.process(b"0123456789\r\nline2\r\nline3");
        let mut buf = Buffer::empty(Rect::new(0, 0, 4, 2));
        draw_screen(p.screen(), Rect::new(0, 0, 4, 2), &mut buf);
        assert_eq!(buf[(3, 0)].symbol(), "3");
        assert_eq!(buf[(0, 1)].symbol(), "l");
    }
}
