//! The row that says a browser is connected (`remote-1` §3.1, §4.2), as the interface draws it.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};

use super::hits::{clip, width};
use super::theme::Theme;
use crate::browsers::{lasted, shown};
use crate::ipc::RemoteConnected;
use crate::messages::Messages;

/// Columns the row needs beside its button to still say something.
const LEAST: u16 = 14;

pub struct Marker {
    row: Rect,
    /// What is connected.
    what: String,
    /// Which browser, and since when.
    which: String,
    cut: String,
    pub button: Rect,
}

impl Marker {
    /// Whether a row of `columns` has room for it.
    pub fn fits(m: &Messages, columns: u16) -> bool {
        columns >= width(&m.get("tui.marker.cut")) + LEAST
    }

    /// The marker for `connected`, the longest connected first, in `row`.
    pub fn new(m: &Messages, connected: &[RemoteConnected], now_ms: i64, row: Rect) -> Marker {
        let cut = format!(" {} ", m.get("tui.marker.cut"));
        let button_width = width(&cut).min(row.width);
        let button = Rect {
            x: row.x + row.width - button_width,
            width: button_width,
            ..row
        };
        let what = clip(
            &format!(" ● {} ", m.get("tui.marker.connected")),
            row.width - button_width,
        );
        let room = (row.width - button_width).saturating_sub(width(&what) + 2);
        let which = connected.first().map_or_else(String::new, |first| {
            let name = shown(&first.label, &first.browser_id);
            let others = match connected.len() - 1 {
                0 => String::new(),
                n => format!(" +{n}"),
            };
            let time = format!(" · {}", lasted(m, now_ms - first.since_ms));
            // The name gives way first, then the time; how many there are stays.
            let rest = width(&others) + width(&time);
            let (rest, name_room) = if room >= rest + 8 {
                (format!("{others}{time}"), room - rest)
            } else {
                (others.clone(), room.saturating_sub(width(&others)))
            };
            format!("{}{rest}", clip(&name, name_room))
        });
        Marker {
            row,
            what,
            which,
            cut,
            button,
        }
    }

    pub fn draw(&self, frame: &mut Frame<'_>, theme: &Theme) {
        // Nothing drawn before shows through.
        frame.render_widget(Clear, self.row);
        frame.buffer_mut().set_style(self.row, theme.raised());
        let light = theme.danger_fill();
        let line = Line::from(vec![
            Span::styled(self.what.as_str(), light),
            Span::raw(" "),
            Span::styled(
                self.which.as_str(),
                Style::default().add_modifier(Modifier::BOLD),
            ),
        ]);
        frame.render_widget(Paragraph::new(line), self.row);
        frame.render_widget(Paragraph::new(self.cut.as_str()).style(light), self.button);
    }
}
