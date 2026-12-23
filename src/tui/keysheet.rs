//! The keys after `Ctrl+B`, from the one table: as a sheet when the person stops after the
//! prefix, and as the help.

use std::time::{Duration, Instant};

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::Line;
use ratatui::widgets::{Block, Clear, Paragraph};

use super::app::{App, Effect};
use super::hits::{clip, contains, width};
use super::keymap::{self, Group, ROWS};
use super::keys::{KeyInput, MouseButton, TuiCommand};
use super::overlay::{Action, Item, Key, decode, key_in, title, wrap};
use super::theme::Theme;

/// Whoever knows the key has pressed it by then and never sees the sheet.
pub const SHEET_AFTER: Duration = Duration::from_millis(400);
/// Widest a key gets with its text.
const CELL: u16 = 23;
/// Below this width the sheet has fewer columns, and what belongs to the whole program is in one
/// of them.
const SHEET_WIDE: u16 = 80;
const SHEET_LEAST_ROWS: u16 = 16;
const HELP_WIDTH: u16 = 80;

const WIDE: &[&[Group]] = &[&[
    Group::Terminals,
    Group::Panes,
    Group::Tabs,
    Group::Go,
    Group::Team,
]];
const NARROW: &[&[Group]] = &[
    &[Group::Terminals, Group::Panes, Group::Go],
    &[Group::Tabs, Group::Team, Group::Weavr],
];
const PAIRS: &[&[Group]] = &[
    &[Group::Terminals, Group::Panes],
    &[Group::Go, Group::Team],
    &[Group::Tabs, Group::Weavr],
];
const SINGLE: &[&[Group]] = &[
    &[Group::Terminals],
    &[Group::Panes],
    &[Group::Tabs],
    &[Group::Go],
    &[Group::Team],
    &[Group::Weavr],
];

const SIGNS: &str = "tui.signs";
const MOUSE: [&str; 8] = [
    "tui.mouse.click",
    "tui.mouse.buttons",
    "tui.mouse.drag",
    "tui.mouse.double",
    "tui.mouse.right",
    "tui.mouse.link",
    "tui.mouse.wheel",
    SIGNS,
];

/// Like [`wrap`], for a list with commas: a row breaks between two parts of it, so a sign
/// stays beside its meaning.
fn wrap_list(text: &str, limit: u16) -> Vec<String> {
    const KEPT: &str = "\u{a0}";
    let parts: Vec<String> = text.split(", ").map(|p| p.replace(' ', KEPT)).collect();
    if parts.iter().any(|part| width(part) >= limit) {
        return wrap(text, limit);
    }
    let rows = wrap(&parts.join(", "), limit).into_iter();
    rows.map(|row| row.replace(KEPT, " ")).collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Look {
    Heading,
    Key,
    Text,
}

/// A word somewhere in a block of rows, and what a click on it does.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Piece {
    x: u16,
    y: u16,
    text: String,
    look: Look,
    command: Option<TuiCommand>,
}

/// Which page of the help is open and how far it is scrolled.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HelpAt {
    mouse: bool,
    scroll: usize,
}

struct Help {
    outer: Rect,
    /// Where its rows are, above the line that says what the keys do.
    body: Rect,
    pieces: Vec<Piece>,
    rows: usize,
}

impl App {
    /// A row of the table at (`x`, `y`): its keys, each on its own, then what they do.
    fn key_row(&self, row: &keymap::Row, x: u16, y: u16) -> Vec<Piece> {
        let mut pieces = Vec::new();
        let mut at = x;
        let mut put = |text: &str, look, command| {
            let piece = Piece {
                x: at,
                y,
                text: text.to_owned(),
                look,
                command,
            };
            at += width(text);
            pieces.push(piece);
        };
        if let Some(key) = row.fixed {
            put(key, Look::Key, None);
        }
        for (i, id) in row.commands.iter().enumerate() {
            let key = keymap::key_of(*id);
            // `Ctrl+←↑↓→`: what they share is said once.
            let key = match key.strip_prefix("Ctrl+") {
                Some(rest) if i > 0 => rest,
                _ => key,
            };
            if i > 0 && key.is_ascii() {
                put(" ", Look::Key, None);
            }
            put(key, Look::Key, Some(*id));
        }
        put("  ", Look::Text, None);
        let one = match row.commands {
            [one] => Some(*one),
            _ => None,
        };
        let text = self.texts.get(&format!("tui.sheet.{}", row.name));
        put(&text, Look::Text, one);
        pieces
    }

    /// The groups in columns of `wide`, band under band, and how many rows that takes.
    fn key_block(&self, bands: &[&[Group]], wide: u16, headings: bool) -> (Vec<Piece>, u16) {
        let mut pieces = Vec::new();
        let mut top = 0;
        for band in bands {
            let mut end = top;
            for (x, group) in (0..).step_by(usize::from(wide.max(1))).zip(*band) {
                let mut y = top;
                if headings {
                    pieces.push(Piece {
                        x,
                        y,
                        text: self.texts.get(group.key()),
                        look: Look::Heading,
                        command: None,
                    });
                    y += 1;
                }
                for row in ROWS.iter().filter(|r| r.group == *group) {
                    pieces.extend(self.key_row(row, x, y));
                    y += 1;
                }
                end = end.max(y);
            }
            top = end + u16::from(headings);
        }
        (pieces, top.saturating_sub(u16::from(headings)))
    }

    /// Something happened, or a moment passed: the sheet comes when the prefix waits too long.
    pub fn tick(&mut self, now: Instant) {
        self.tell_of_answers();
        self.age_toasts(now);
        self.look_at_ended(now);
        let window = self.overlay.is_some() || self.help;
        self.questions.cover(window, now);
        self.settle_find(now);
        let waited = self.armed_since.is_some_and(|s| now >= s + SHEET_AFTER);
        self.sheet = waited && self.overlay.is_none() && !self.help;
    }

    /// Notes when the prefix began to wait; `typed` when a key was finished in between.
    pub(super) fn note_prefix(&mut self, now: Instant, typed: bool) {
        self.armed_since = match self.prefix_armed() {
            true => self.armed_since.filter(|_| !typed).or(Some(now)),
            false => None,
        };
    }

    /// The sheet's frame and words, while it is shown; `area` is the whole terminal.
    fn sheet_parts(&self, area: Rect) -> Option<(Rect, Vec<Piece>)> {
        if area.height < SHEET_LEAST_ROWS || !self.sheet || !self.prefix_armed() {
            return None;
        }
        let whole = area.width >= SHEET_WIDE;
        // The status bar stays free, with or without the marker above it.
        let bottom = self.window_area(area).bottom().min(area.bottom() - 1);
        let area = Rect {
            height: bottom - area.y,
            ..area
        };
        let inner = area.width.saturating_sub(2);
        let (mut pieces, rows) = if inner >= CELL * 5 {
            self.key_block(WIDE, inner / 5, true)
        } else if !whole {
            let (bands, across) = match inner / CELL {
                0 | 1 => (SINGLE, 1),
                2 => (PAIRS, 2),
                _ => (NARROW, 3),
            };
            let block = self.key_block(bands, inner / across, false);
            // Half of the keys would look like all of them.
            if block.1 + 2 > area.height {
                return None;
            }
            block
        } else {
            let bands = [NARROW[0], &NARROW[1][..2]];
            self.key_block(&bands, inner / 3, false)
        };
        let high = (rows + 2).min(area.height);
        let outer = Rect {
            y: area.bottom() - high,
            height: high,
            ..area
        };
        for piece in &mut pieces {
            piece.x += outer.x + 2;
            piece.y += outer.y + 1;
        }
        pieces.retain(|p| p.y + 1 < outer.bottom());
        // What belongs to the whole program stands in the lower border.
        let mut x = outer.x + 2;
        for row in ROWS
            .iter()
            .filter(|r| whole && r.group == Group::Weavr && r.fixed != Some("Ctrl+B"))
        {
            let mut words = self.key_row(row, x, outer.bottom() - 1);
            words.retain(|p| p.text != "  ");
            if let [key, text] = &mut words[..] {
                text.x = key.x + width(&key.text) + 1;
                x = text.x + width(&text.text) + 3;
            }
            pieces.extend(words);
        }
        pieces.retain(|p| p.x + width(&p.text) < outer.right());
        Some((outer, pieces))
    }

    /// A press while the prefix waits: it no longer does. The sheet takes the press.
    pub(super) fn press_on_sheet(
        &mut self,
        button: MouseButton,
        (col, row): (u16, u16),
        area: Rect,
        effects: &mut Vec<Effect>,
    ) -> bool {
        let sheet = self.sheet_parts(area);
        let left = button == MouseButton::Left;
        // The status bar says something else once the prefix is over, and its buttons move.
        let bar = left && row + 1 == area.bottom() && self.overlay.is_none() && !self.help;
        let button = bar.then(|| self.target_at(area, col, row)).flatten();
        self.keys.disarm();
        self.armed_since = None;
        if let Some(target) = button {
            self.selection = None;
            self.notice = None;
            self.on_target(target, area, effects);
            return true;
        }
        let Some((_, pieces)) = sheet else {
            return false;
        };
        let there = |p: &&Piece| contains(Rect::new(p.x, p.y, width(&p.text), 1), col, row);
        if let Some(command) = pieces.iter().find(there).and_then(|p| p.command)
            && left
        {
            self.command(command, area, effects);
        }
        true
    }

    pub(super) fn render_sheet(&self, frame: &mut Frame<'_>, area: Rect) {
        let Some((outer, pieces)) = self.sheet_parts(area) else {
            return;
        };
        let block = Block::bordered()
            .title(title(&self.texts.get("tui.sheet.title"), &self.theme))
            .border_style(self.theme.focus());
        frame.render_widget(Clear, outer);
        frame.render_widget(block.style(self.theme.raised()), outer);
        let last = outer.bottom() - 1;
        let bottom = pieces.iter().filter(|p| p.y == last);
        let end = bottom.map(|p| p.x + width(&p.text)).max().unwrap_or(0);
        let words = Rect::new(outer.x + 1, last, end.saturating_sub(outer.x), 1);
        let blank = " ".repeat(usize::from(words.width));
        frame.render_widget(Paragraph::new(blank).style(self.theme.raised()), words);
        for piece in &pieces {
            draw(frame, piece, outer, &self.theme);
        }
    }

    // --- the help ---

    pub(super) fn open_help(&mut self) {
        self.help = true;
        self.help_at = HelpAt::default();
    }

    /// The help at its second page.
    pub(super) fn open_mouse_help(&mut self) {
        self.open_help();
        self.help_at.mouse = true;
    }

    fn help_parts(&self, area: Rect) -> Help {
        let wide = HELP_WIDTH.min(area.width);
        let inner = wide.saturating_sub(2);
        let room = inner.saturating_sub(2);
        let mut pieces = Vec::new();
        let mut rows = 0;
        let line = |text: String, y| Piece {
            x: 0,
            y,
            text,
            look: Look::Text,
            command: None,
        };
        if self.help_at.mouse {
            for key in MOUSE {
                let text = self.texts.get(key);
                let texts = match key {
                    SIGNS => wrap_list(&text, room),
                    _ => wrap(&text, room),
                };
                for text in texts {
                    pieces.push(line(text, rows));
                    rows += 1;
                }
                rows += 1;
            }
            rows -= 1;
        } else {
            for text in wrap(&self.texts.get("tui.sheet.intro"), room) {
                pieces.push(line(text, rows));
                rows += 1;
            }
            rows += 1;
            let bands = match room >= CELL * 3 {
                true => NARROW,
                false => SINGLE,
            };
            let across = u16::try_from(bands[0].len()).unwrap_or(1);
            let (block, high) = self.key_block(bands, inner / across, true);
            pieces.extend(block.into_iter().map(|p| Piece { y: p.y + rows, ..p }));
            rows += high;
        }
        let high = (rows + 4).min(area.height);
        let outer = Rect {
            x: area.x + (area.width - wide) / 2,
            y: area.y + (area.height - high) / 2,
            width: wide,
            height: high,
        };
        let body = Rect {
            x: outer.x + 2,
            y: outer.y + 1,
            width: room,
            // The blank row above the last one goes first.
            height: high.saturating_sub(3).min(rows),
        };
        Help {
            outer,
            body,
            pieces,
            rows: usize::from(rows),
        }
    }

    pub(super) fn render_help(&self, frame: &mut Frame<'_>, area: Rect) {
        let help = self.help_parts(area);
        let theme = &self.theme;
        let page = if self.help_at.mouse { "2/2" } else { "1/2" };
        let block = Block::bordered()
            .title(title(&self.texts.get("tui.help_title"), theme))
            .title(Line::from(format!(" {page} ")).right_aligned())
            .border_style(theme.focus());
        frame.render_widget(Clear, help.outer);
        frame.render_widget(block.style(theme.raised()), help.outer);
        let furthest = help.rows - usize::from(help.body.height).min(help.rows);
        let scroll = self.help_at.scroll.min(furthest);
        for piece in &help.pieces {
            let Some(y) = usize::from(piece.y).checked_sub(scroll) else {
                continue;
            };
            let y = u16::try_from(y).unwrap_or(u16::MAX);
            if y < help.body.height {
                let (x, y) = (help.body.x + piece.x, help.body.y + y);
                let piece = Piece {
                    x,
                    y,
                    ..piece.clone()
                };
                draw(frame, &piece, help.outer, theme);
            }
        }
        if help.outer.height > 2 {
            let (row, keys) = self.help_keys(&help);
            let keys = Paragraph::new(clip(&keys, row.width)).style(theme.muted());
            frame.render_widget(keys, row);
        }
    }

    /// Input while the help is open.
    pub(super) fn help_input(
        &mut self,
        inputs: &[KeyInput],
        area: Rect,
        effects: &mut Vec<Effect>,
    ) {
        let windows = self.window_area(area);
        for input in inputs {
            if !self.help {
                // Keys typed after it closed are dropped, not sent on.
                return;
            }
            match input {
                KeyInput::Command(command) => {
                    self.help = false;
                    if *command != TuiCommand::Help {
                        self.command(*command, area, effects);
                    }
                }
                KeyInput::F1(_) => {
                    self.help = false;
                    self.open_commands(area);
                }
                KeyInput::Forward(bytes) => {
                    for key in decode(bytes) {
                        self.help_key(key, windows);
                    }
                }
                _ => {}
            }
        }
    }

    fn help_key(&mut self, key: Key, windows: Rect) {
        match key {
            Key::Esc => self.help = false,
            Key::Char(' ') if self.help => {
                self.help = false;
                self.open_commands(windows);
            }
            Key::Left | Key::Right => {
                self.help_at = HelpAt {
                    mouse: key == Key::Right,
                    scroll: 0,
                };
            }
            Key::Up => self.scroll_help(windows, false, 1),
            Key::Down => self.scroll_help(windows, true, 1),
            Key::PageUp => self.scroll_help(windows, false, 10),
            Key::PageDown => self.scroll_help(windows, true, 10),
            _ => {}
        }
    }

    pub(super) fn scroll_help(&mut self, windows: Rect, down: bool, by: usize) {
        let help = self.help_parts(windows);
        let furthest = help.rows - usize::from(help.body.height).min(help.rows);
        let from = self.help_at.scroll.min(furthest);
        self.help_at.scroll = match down {
            true => (from + by).min(furthest),
            false => from.saturating_sub(by),
        };
    }

    /// The last row of the help: what its keys do.
    fn help_keys(&self, help: &Help) -> (Rect, String) {
        let furthest = help.rows - usize::from(help.body.height).min(help.rows);
        let scroll = self.help_at.scroll.min(furthest);
        let row_of = |key: &str| match furthest {
            0 => self.texts.get(key),
            _ => {
                let more = furthest - scroll;
                format!("↑ {scroll} ↓ {more}   {}", self.texts.get(key))
            }
        };
        let mut keys = row_of("tui.keys.help");
        if width(&keys) > help.body.width {
            keys = row_of("tui.keys.help_short");
        }
        let row = Rect {
            y: help.outer.bottom().saturating_sub(2),
            height: 1,
            ..help.body
        };
        (row, keys)
    }

    /// A press while the help is open: outside of it, it closes, and what its last row says is
    /// done.
    pub(super) fn press_on_help(&mut self, windows: Rect, col: u16, row: u16) {
        let help = self.help_parts(windows);
        let (keys, text) = self.help_keys(&help);
        if !contains(help.outer, col, row) {
            self.help = false;
        } else if contains(keys, col, row)
            && let Some(key) = key_in(&text, col - keys.x)
        {
            self.help_key(key, windows);
        }
    }
}

/// Puts the key that does the same behind the items of a menu. Most keys act on what is in use,
/// so they are only right when the menu is about that, `here`.
pub(super) fn add_keys(items: &mut [Item], here: bool) {
    for item in items {
        let command = match &item.action {
            Action::NewTab => Some(TuiCommand::NewTab),
            Action::NewWorkspace => Some(TuiCommand::NewWorkspace),
            _ if !here => None,
            Action::SplitSide(_) => Some(TuiCommand::SplitSideBySide),
            Action::SplitStacked(_) => Some(TuiCommand::SplitStacked),
            Action::RenameSession(_) => Some(TuiCommand::RenameTerminal),
            Action::Do(command) => Some(*command),
            Action::OpenShare(_) => Some(TuiCommand::ShareTerminal),
            Action::ClosePane(_) => Some(TuiCommand::ClosePane),
            Action::AskTerminate(_) => Some(TuiCommand::TerminatePane),
            Action::RenameTab(_) => Some(TuiCommand::RenameTab),
            Action::CloseTab(_) => Some(TuiCommand::CloseTab),
            _ => None,
        };
        item.aside = command.and_then(keymap::shortcut).unwrap_or_default();
    }
}

fn draw(frame: &mut Frame<'_>, piece: &Piece, within: Rect, theme: &Theme) {
    let style = match piece.look {
        Look::Heading => theme.muted(),
        Look::Key => Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
        Look::Text => Style::default().fg(theme.text),
    };
    let room = within.right().saturating_sub(piece.x + 1);
    let rect = Rect::new(piece.x, piece.y, width(&piece.text).min(room), 1);
    let text = Paragraph::new(clip(&piece.text, room)).style(style);
    frame.render_widget(text, rect);
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use std::collections::HashSet;

    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use weavr_types::{Direction, Layout, SessionId, SplitDir};

    use super::super::hits::Target;
    use super::super::keymap::COMMANDS;
    use super::super::keys::{MouseEvent, MouseKind};
    use super::super::overlay::Overlay;
    use super::*;
    use crate::messages::{LANGUAGES, Messages};

    fn sid(c: char) -> SessionId {
        SessionId::parse(&format!("ses_{}", c.to_string().repeat(32))).unwrap()
    }

    fn app(language: &str) -> App {
        let mut layout = Layout::new(Some(sid('a')));
        let first = layout.active().unwrap().focus;
        layout.split(first, SplitDir::SideBySide).unwrap();
        let mut app = App::new("C:/code/shop-api".into(), layout, Vec::new());
        app.speak(Messages::for_language(language));
        let pane = app.focused_pane().unwrap();
        app.assign(pane, sid('b'), "web".into(), 40, 20);
        app.add_session(sid('a'), "api".into(), 40, 20);
        app.set_workspaces(Vec::new());
        app
    }

    fn whole((width, height): (u16, u16)) -> Rect {
        Rect::new(0, 0, width, height)
    }

    fn rows(app: &App, (width, height): (u16, u16)) -> Vec<String> {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal
            .draw(|f| super::super::view::render(app, f))
            .unwrap();
        let buffer = terminal.backend().buffer().clone();
        let row = |y| (0..width).map(|x| buffer[(x, y)].symbol()).collect();
        (0..height).map(row).collect()
    }

    /// The app after the prefix and `after` more.
    fn waited(language: &str, size: (u16, u16), after: Duration) -> App {
        let mut app = app(language);
        let start = Instant::now();
        app.on_keys_at(b"\x02", whole(size), start);
        app.tick(start + after);
        app
    }

    fn press(app: &mut App, size: (u16, u16), (col, row): (u16, u16)) -> Vec<Effect> {
        let event = MouseEvent {
            kind: MouseKind::Press(MouseButton::Left),
            col,
            row,
            mods: 0,
        };
        app.on_mouse(event, whole(size))
    }

    #[test]
    fn the_sheet_comes_after_400_ms_and_not_before() {
        let shown = |app: &App| rows(app, (80, 24)).concat().contains("┌ Ctrl+B, then ─");
        assert!(!shown(&waited("en", (80, 24), Duration::from_millis(399))));
        assert!(shown(&waited("en", (80, 24), SHEET_AFTER)));
        // A key before that acts without one, and one after it takes the sheet away.
        for after in [Duration::from_millis(100), SHEET_AFTER] {
            let mut app = waited("en", (80, 24), after);
            app.on_keys(b"c", whole((80, 24)));
            app.tick(Instant::now() + SHEET_AFTER * 2);
            assert!(!shown(&app));
            assert_eq!(app.layout.tabs.len(), 2);
        }
        // Typing goes on: a prefix pressed again waits anew.
        let mut app = waited("en", (80, 24), Duration::ZERO);
        let later = Instant::now() + SHEET_AFTER;
        app.on_keys_at(b"n\x02", whole((80, 24)), later);
        app.tick(later + Duration::from_millis(399));
        assert!(!shown(&app));
        app.tick(later + SHEET_AFTER);
        assert!(shown(&app));
        app.on_keys(b"\x1b", whole((80, 24)));
        app.on_idle(whole((80, 24)));
        assert!(!shown(&app) && !app.prefix_armed(), "Esc cancels");
        // Too small, or something else is open: the status bar says enough.
        assert!(
            !rows(&waited("en", (44, 24), SHEET_AFTER), (44, 24))
                .concat()
                .contains("then ─")
        );
        assert!(
            !rows(&waited("en", (80, 15), SHEET_AFTER), (80, 15))
                .concat()
                .contains("then ─")
        );
    }

    #[test]
    fn every_command_is_in_the_sheet_and_the_help_and_nothing_is_cut() {
        for (language, _) in LANGUAGES {
            for size in [(80, 24), (80, 16), (120, 35)] {
                let mut app = waited(language, size, SHEET_AFTER);
                let (outer, pieces) = app.sheet_parts(whole(size)).unwrap();
                let there: Vec<TuiCommand> = pieces.iter().filter_map(|p| p.command).collect();
                for command in COMMANDS {
                    assert!(there.contains(&command.id), "{:?} at {size:?}", command.id);
                }
                let mut taken = HashSet::new();
                for piece in &pieces {
                    assert!(piece.x + width(&piece.text) < outer.right(), "{piece:?}");
                    for x in piece.x..piece.x + width(&piece.text) {
                        assert!(taken.insert((x, piece.y)), "{language} {size:?}: {piece:?}");
                    }
                }
                let screen = rows(&app, size);
                for piece in &pieces {
                    let row = &screen[usize::from(piece.y)];
                    let text: String = row.chars().skip(usize::from(piece.x)).collect();
                    assert!(text.starts_with(piece.text.as_str()), "{piece:?}: {row}");
                }
                if size.1 < 24 {
                    continue;
                }
                app.open_help();
                let help = app.help_parts(app.window_area(whole(size)));
                assert_eq!(
                    help.rows,
                    usize::from(help.body.height),
                    "it needs no scrolling"
                );
                let there: Vec<TuiCommand> = help.pieces.iter().filter_map(|p| p.command).collect();
                assert!(COMMANDS.iter().all(|c| there.contains(&c.id)));
                assert!(!rows(&app, size).concat().contains('…'), "{language}");
            }
        }
    }

    #[test]
    fn a_narrow_window_has_the_sheet_and_the_help_is_whole() {
        for (language, _) in LANGUAGES {
            for size in [(58, 24), (72, 24), (50, 24)] {
                let mut app = waited(language, size, SHEET_AFTER);
                let shown = rows(&app, size);
                assert!(!shown.concat().contains('…'), "{language}: {shown:#?}");
                let title = app.texts.get("tui.sheet.title");
                assert!(shown.concat().contains(&title), "{language}: {shown:#?}");
                for word in ["commands", "help", "leave", "settings", "new_shell"] {
                    let word = app.texts.get(&format!("tui.sheet.{word}"));
                    assert!(shown.concat().contains(&word), "{word}: {shown:#?}");
                }
                app.open_help();
                let shown = rows(&app, size);
                assert!(!shown.concat().contains('…'), "{language}: {shown:#?}");
            }
        }
    }

    #[test]
    fn a_row_takes_23_columns_at_most() {
        for (language, _) in LANGUAGES {
            let app = app(language);
            for row in ROWS {
                let pieces = app.key_row(row, 0, 0);
                let wide = pieces.iter().map(|p| width(&p.text)).sum::<u16>();
                assert!(wide <= CELL, "{language} {}: {wide}", row.name);
                assert!(
                    !pieces.iter().any(|p| p.text.contains("tui.")),
                    "{}",
                    row.name
                );
            }
        }
    }

    #[test]
    fn a_click_on_the_sheet_does_the_same_as_the_key() {
        let size = (120, 35);
        let state = |app: &App| {
            let open = app.overlay.as_ref().map(|o| o.title().to_owned());
            let pane = app.focused_pane();
            (
                app.layout.clone(),
                open,
                app.help,
                pane,
                app.notice.is_some(),
            )
        };
        let parts = waited("en", size, SHEET_AFTER).sheet_parts(whole(size));
        for piece in parts.unwrap().1.iter().filter(|p| p.command.is_some()) {
            let command = COMMANDS.iter().find(|c| Some(c.id) == piece.command);
            let mut clicked = waited("en", size, SHEET_AFTER);
            let by_click = press(&mut clicked, size, (piece.x, piece.y));
            let mut typed = waited("en", size, SHEET_AFTER);
            let by_key = typed.on_keys(command.unwrap().bytes, whole(size));
            assert_eq!(by_click, by_key, "{piece:?}");
            assert_eq!(state(&clicked), state(&typed), "{piece:?}");
            assert!(!clicked.prefix_armed());
        }
    }

    #[test]
    fn a_click_beside_the_sheet_only_cancels() {
        let size = (80, 24);
        let mut app = waited("en", size, SHEET_AFTER);
        let before = app.focused_pane();
        assert_eq!(press(&mut app, size, (30, 4)), []);
        assert_eq!(app.focused_pane(), before);
        assert!(!app.prefix_armed());
        // Without a sheet the click does what it always does, and the prefix is over too.
        let mut app = waited("en", size, Duration::ZERO);
        press(&mut app, size, (30, 4));
        assert_ne!(app.focused_pane(), before);
        assert!(!app.prefix_armed());
        // The button in the status bar still works.
        let mut app = waited("en", size, SHEET_AFTER);
        let targets = app.targets(whole(size));
        let help = targets.iter().find(|(_, t)| *t == Target::Help).unwrap().0;
        press(&mut app, size, (help.x, help.y));
        assert!(app.help);
    }

    #[test]
    fn the_help_stays_open_and_leads_on() {
        let size = (80, 24);
        let mut app = app("en");
        app.on_keys(b"\x02?", whole(size));
        for keys in ["x", "\r", "q", "7"] {
            assert_eq!(app.on_keys(keys.as_bytes(), whole(size)), []);
            assert!(app.help, "{keys:?} does nothing");
        }
        let text = rows(&app, size).join("\n");
        assert!(
            text.contains("┌ Keys ─") && text.contains(" 1/2 ┐"),
            "{text}"
        );
        assert!(text.contains("Ctrl+B  send Ctrl+B"), "{text}");
        app.on_keys(b"\x1b[C", whole(size));
        let text = rows(&app, size).join("\n");
        assert!(
            text.contains(" 2/2 ┐") && text.contains("Double click"),
            "{text}"
        );
        app.on_keys(b" ", whole(size));
        assert!(!app.help && matches!(app.overlay, Some(Overlay::Palette(_))));
        app.overlay = None;
        app.on_keys(b"\x02?", whole(size));
        assert!(
            rows(&app, size).concat().contains(" 1/2 ┐"),
            "from the start"
        );
        // What it teaches can be tried at once.
        app.on_keys(b"\x02c", whole(size));
        assert!(!app.help);
        assert_eq!(app.layout.tabs.len(), 2);
    }

    #[test]
    fn a_narrow_or_low_terminal_scrolls_the_help_to_its_end() {
        for size in [(60, 24), (80, 14), (40, 12), (24, 8), (12, 5)] {
            let mut app = app("tr");
            app.on_keys(b"\x02?", whole(size));
            let mut seen = HashSet::new();
            for _ in 0..60 {
                seen.extend(rows(&app, size));
                app.on_keys(b"\x1b[B", whole(size));
            }
            if size.0 >= 40 {
                let seen: String = seen.into_iter().collect();
                for word in ["yeni kabuk", "boyutlandır", "çalışma alanları", "vazgeç"] {
                    assert!(seen.contains(word), "{size:?}: {word}");
                }
            }
        }
    }

    #[test]
    fn a_menu_shows_a_shortcut_exactly_where_there_is_one() {
        let size = (120, 35);
        let mut app = app("en");
        app.on_keys(b"\x02m", whole(size));
        let Some(Overlay::Panel(menu)) = app.overlay.clone() else {
            panic!("no menu")
        };
        let mut with_key = 0;
        for (index, item) in menu.items.iter().enumerate() {
            let command = COMMANDS
                .iter()
                .find(|c| format!("Ctrl+B {}", c.key) == item.aside);
            let Some(command) = command else {
                assert_eq!(item.aside, "", "{}", item.label);
                continue;
            };
            with_key += 1;
            let mut chosen = self::app("en");
            chosen.on_keys(b"\x02m", whole(size));
            let down = "\x1b[B".repeat(index) + "\r";
            let by_menu = chosen.on_keys(down.as_bytes(), whole(size));
            let mut typed = self::app("en");
            let keys = [b"\x02", command.bytes].concat();
            assert_eq!(by_menu, typed.on_keys(&keys, whole(size)), "{}", item.label);
            assert_eq!(chosen.layout, typed.layout, "{}", item.label);
        }
        assert_eq!(with_key, 8, "{:?}", menu.items);
        // The menu of a pane that is not in use: its key would act on another one.
        app.overlay = None;
        app.layout.move_focus(
            Direction::Left,
            weavr_types::Rect {
                x: 0,
                y: 0,
                width: 92,
                height: 30,
            },
        );
        let other = app.pane_of(&sid('b')).unwrap().1;
        let Overlay::Panel(menu) = app.pane_menu(other, (1, 1)) else {
            panic!("no menu")
        };
        let close = menu
            .items
            .iter()
            .find(|i| i.action == Action::ClosePane(other));
        assert_eq!(close.unwrap().aside, "");
        let tab = menu.items.iter().find(|i| i.action == Action::NewTab);
        assert_eq!(tab.unwrap().aside, "Ctrl+B c");
    }

    #[test]
    fn what_ends_or_closes_stands_behind_a_line() {
        let app = app("en");
        let pane = app.focused_pane().unwrap();
        let Overlay::Panel(menu) = app.pane_menu(pane, (30, 3)) else {
            panic!("no menu")
        };
        let rule = menu.items.iter().position(|i| i.rule).unwrap();
        assert_eq!(menu.items[rule].action, Action::ClosePane(pane));
        assert_eq!(menu.items.len(), rule + 2);
        let shown = menu.rects(whole((80, 24)));
        assert_eq!(shown.rules.len(), 1);
        let (above, below) = (shown.items[rule - 1].0.y, shown.items[rule].0.y);
        assert_eq!((shown.rules[0].y, below), (above + 1, above + 2));
        // On a low terminal the choices need its place.
        let low = menu.rects(whole((80, 9)));
        assert!(low.rules.is_empty());
        assert_eq!(low.items.len(), 7);
    }

    /// A sign at the end of a row, with its meaning in the next, would be read wrongly.
    #[test]
    fn every_sign_stands_beside_its_meaning() {
        for (language, _) in LANGUAGES {
            let told = Messages::for_language(language).get("tui.signs");
            let meanings: Vec<&str> = told.split(", ").collect();
            assert_eq!(meanings.len(), 8);
            for wide in [120, 80, 58, 40] {
                let mut app = app(language);
                app.open_mouse_help();
                let help = app.help_parts(app.window_area(whole((wide, 50))));
                let rows: Vec<&str> = help.pieces.iter().map(|p| p.text.as_str()).collect();
                for meaning in &meanings {
                    let there = rows.iter().any(|row| row.contains(meaning));
                    assert!(there, "{language} {wide}: {meaning}: {rows:#?}");
                }
            }
        }
    }
}
