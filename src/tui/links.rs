//! Web addresses in a terminal's text: Ctrl+click and the pane's menu open them in the browser.
//!
//! The text comes from a program, so only what stands on the screen counts. An address a program
//! hides behind other words (OSC 8) is not kept by the screen at all, and one that is only partly
//! in sight, or has characters nobody can see in it, is not opened.

use ratatui::layout::Rect;
use weavr_types::SessionId;

use super::app::{App, Effect, Notice};
use super::hits::contains;
use super::keys::MouseEvent;
use super::overlay::{Action, Item, Overlay};

/// Ctrl in the modifiers of a mouse report.
const CTRL: u8 = 16;
/// Addresses a menu offers at most.
const OFFERED: usize = 3;
/// Stands for a cell that shows something else than it holds.
const ODD: char = '\0';

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Link {
    /// The address as the browser gets it.
    Whole(String),
    /// It goes on where the pane ends.
    Cut,
}

/// Text that belongs together: rows the terminal broke only because they were full.
#[derive(Default)]
struct Line {
    chars: Vec<(char, (u16, u16))>,
    /// It goes on outside the pane.
    cut: bool,
}

/// The lines in the visible `rows` and `cols` of a pane.
fn lines(screen: &vt100::Screen, (cols, rows): (u16, u16)) -> Vec<Line> {
    let (high, wide) = screen.size();
    let (rows, cols) = (rows.min(high.get()), cols.min(wide.get()));
    let filled = |cell: &vt100::Cell| cell.has_contents();
    let mut lines = Vec::new();
    let mut line = Line::default();
    for row in 0..rows {
        let last = (0..cols)
            .rev()
            .find(|c| screen.cell(row, *c).is_some_and(filled));
        for col in 0..last.map_or(0, |c| c + 1) {
            if let Some(cell) = screen.cell(row, col).filter(|c| !c.is_wide_continuation()) {
                line.chars.push((shown(cell), (row, col)));
            }
        }
        // A row from when the pane was wider still holds what no longer fits.
        let mut beyond = (cols..).map_while(|c| screen.cell(row, c));
        let next = beyond.next().is_some_and(filled);
        let hidden = next || beyond.any(filled);
        let goes_on = screen.row_wrapped(row) && !hidden;
        if goes_on && row + 1 < rows {
            continue;
        }
        line.cut = goes_on || next;
        lines.push(std::mem::take(&mut line));
    }
    lines
}

/// The character in `cell`; `ODD` when there is more to it than can be seen.
fn shown(cell: &vt100::Cell) -> char {
    let mut chars = cell.contents().chars();
    let first = chars.next().unwrap_or(' ');
    let unseen = cell.fgcolor() == cell.bgcolor() && cell.fgcolor() != vt100::Color::Default;
    match chars.next() {
        None if first == ' ' || !unseen => first,
        _ => ODD,
    }
}

/// Whether an address can go on with `c`.
fn goes_on(c: char) -> bool {
    match c.is_ascii() {
        true => c.is_ascii_graphic() && !"\"<>\\^`{|}".contains(c),
        false => c.is_alphanumeric(),
    }
}

/// The length of `http://` or `https://` if one begins at `at`.
fn scheme(chars: &[char], at: usize) -> Option<usize> {
    let begins = |word: &&str| {
        let mut rest = chars.iter().skip(at);
        word.chars()
            .all(|w| rest.next().is_some_and(|c| c.to_ascii_lowercase() == w))
    };
    let inside_a_word = at.checked_sub(1).and_then(|i| chars.get(i));
    if inside_a_word.is_some_and(|c| c.is_alphanumeric() || *c == ODD) {
        return None;
    }
    ["https://", "http://"]
        .into_iter()
        .find(begins)
        .map(|w| w.len())
}

/// Where the address that begins at `from` ends: before what no address has, or before a `]`
/// or `)` that was opened outside of it.
fn end_of(chars: &[char], from: usize) -> usize {
    let mut open = (0, 0);
    for (i, c) in chars.iter().enumerate().skip(from) {
        match c {
            '[' => open.0 += 1,
            '(' => open.1 += 1,
            ']' if open.0 == 0 => return i,
            ')' if open.1 == 0 => return i,
            ']' => open.0 -= 1,
            ')' => open.1 -= 1,
            _ if !goes_on(*c) => return i,
            _ => {}
        }
    }
    chars.len()
}

/// The addresses of `line`, each with the cells it stands in.
fn links_in(line: &Line) -> Vec<(Vec<(u16, u16)>, Link)> {
    let chars: Vec<char> = line.chars.iter().map(|(c, _)| *c).collect();
    let mut found = Vec::new();
    let mut at = 0;
    while at < chars.len() {
        let Some(begin) = scheme(&chars, at) else {
            at += 1;
            continue;
        };
        let from = at;
        let end = end_of(&chars, from + begin);
        at = end.max(from + 1);
        // `…` stands for a part that was left out.
        if chars.get(end).is_some_and(|c| *c == ODD || *c == '…') {
            continue;
        }
        let cut = end == chars.len() && line.cut;
        let mut text: String = chars[from..end].iter().collect();
        if !cut {
            // The sentence's, not the address's.
            text.truncate(
                text.trim_end_matches(['.', ',', ';', ':', '!', '?', '\'', '*'])
                    .len(),
            );
        }
        let Some(address) = address(&text) else {
            continue;
        };
        let cells = line.chars[from..from + text.chars().count()].iter();
        let link = match cut {
            true => Link::Cut,
            false => Link::Whole(address),
        };
        found.push((cells.map(|(_, at)| *at).collect(), link));
    }
    found
}

/// `text` as an address the browser may get: `http` or `https`, a plain host, and nothing that
/// could mean something else to the program that starts the browser. Letters outside ASCII are
/// written the way addresses carry them; in a host they could imitate others, so there none are.
pub fn address(text: &str) -> Option<String> {
    let (scheme, rest) = text.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return None;
    }
    let (host, path) = rest.split_at(rest.find(['/', '?', '#']).unwrap_or(rest.len()));
    let (name, port) = match host.strip_prefix('[').and_then(|h| h.split_once(']')) {
        Some((inside, port)) => {
            let plain = |c: char| c.is_ascii_hexdigit() || c == ':' || c == '.';
            (!inside.is_empty() && inside.chars().all(plain)).then_some(())?;
            (inside, port)
        }
        None => {
            let (name, port) = host.split_at(host.find(':').unwrap_or(host.len()));
            let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_');
            name.chars().all(plain).then_some(())?;
            (name, port)
        }
    };
    let digits = port.strip_prefix(':').unwrap_or(port);
    let port_fits = digits.chars().all(|c| c.is_ascii_digit())
        && (port.is_empty() || (port.starts_with(':') && !digits.is_empty()));
    if !name.starts_with(|c: char| c.is_ascii_alphanumeric() || c == ':') || !port_fits {
        return None;
    }
    let mut out = format!("{scheme}://{host}");
    for c in path.chars() {
        match c {
            c if !goes_on(c) => return None,
            // To the program that starts the browser on Windows it separates orders.
            ',' => out.push_str("%2C"),
            c if c.is_ascii() => out.push(c),
            c => {
                for byte in c.encode_utf8(&mut [0; 4]).bytes() {
                    out.push_str(&format!("%{byte:02X}"));
                }
            }
        }
    }
    Some(out)
}

/// The address at `cell` (row, col) of a pane that shows `view` (columns, rows) of `screen`.
pub fn at(screen: &vt100::Screen, view: (u16, u16), (row, col): (u16, u16)) -> Option<Link> {
    let second_half = screen
        .cell(row, col)
        .is_some_and(vt100::Cell::is_wide_continuation);
    let cell = (row, col.saturating_sub(u16::from(second_half)));
    let mut all = lines(screen, view).into_iter().flat_map(|l| links_in(&l));
    all.find(|(cells, _)| cells.contains(&cell)).map(|(_, l)| l)
}

/// The addresses wholly in sight, the lowest first, each once.
pub fn in_sight(screen: &vt100::Screen, view: (u16, u16)) -> Vec<String> {
    let mut all: Vec<String> = Vec::new();
    for line in lines(screen, view).iter().rev() {
        for (_, link) in links_in(line).into_iter().rev() {
            match link {
                Link::Whole(address) if !all.contains(&address) => all.push(address),
                _ => {}
            }
        }
    }
    all
}

impl App {
    fn link_at(&self, id: &SessionId, inner: Rect, (col, row): (u16, u16)) -> Option<Link> {
        if !contains(inner, col, row) {
            return None;
        }
        let screen = self.sessions.get(id)?.parser.screen();
        let cell = (row - inner.y, col - inner.x);
        at(screen, (inner.width, inner.height), cell)
    }

    /// Whether a press of the left button was Ctrl+click on an address. The program in the pane
    /// hears nothing of it; every other press stays its own.
    pub(super) fn press_on_link(
        &mut self,
        id: &SessionId,
        inner: Rect,
        event: MouseEvent,
        effects: &mut Vec<Effect>,
    ) -> bool {
        if event.mods & CTRL == 0 {
            return false;
        }
        match self.link_at(id, inner, (event.col, event.row)) {
            None => return false,
            Some(Link::Whole(address)) => self.open_link(address, effects),
            Some(Link::Cut) => {
                self.notice = Some(Notice::Text(self.texts.get("tui.link.cut")));
            }
        }
        true
    }

    /// A plain click on an address: the first one is told what opens it.
    pub(super) fn explain_link(&mut self, id: &SessionId, inner: Rect, at: (u16, u16)) {
        if !self.told_of_links && matches!(self.link_at(id, inner, at), Some(Link::Whole(_))) {
            self.told_of_links = true;
            self.notice = Some(Notice::Text(self.texts.get("tui.link.how")));
        }
    }

    pub(super) fn open_link(&mut self, address: String, effects: &mut Vec<Effect>) {
        let said = self.texts.fmt("tui.link.opening", &[("address", &address)]);
        self.notice = Some(Notice::Text(said));
        effects.push(Effect::OpenLink { address });
    }

    /// The addresses in sight in the pane with the keyboard, the lowest first.
    pub(super) fn links_in_focus(&self, area: Rect) -> Vec<String> {
        let focus = self.focused_pane();
        let shown = self.shown_panes(area).into_iter();
        let mut here = shown.filter(|s| Some(s.pane) == focus);
        let found = here.next().and_then(|shown| {
            let session = self.sessions.get(self.session_in(shown.pane)?)?;
            let view = (shown.inner.width, shown.inner.height);
            Some(in_sight(session.parser.screen(), view))
        });
        let mut found = found.unwrap_or_default();
        found.truncate(OFFERED);
        found
    }

    /// Adds the address under `at` to the menu of the pane there, or the last few in sight: the
    /// way for the keyboard, and where Ctrl+click belongs to the person's own terminal.
    pub(super) fn offer_links(&mut self, area: Rect, at: (u16, u16)) {
        let mut shown = self.shown_panes(area).into_iter();
        let Some(shown) = shown.find(|s| contains(s.outer, at.0, at.1)) else {
            return;
        };
        let Some(id) = self.session_in(shown.pane) else {
            return;
        };
        let addresses = match self.link_at(id, shown.inner, at) {
            Some(Link::Whole(address)) => vec![address],
            _ => self.sessions.get(id).map_or_else(Vec::new, |s| {
                in_sight(s.parser.screen(), (shown.inner.width, shown.inner.height))
            }),
        };
        let item = |address: String| {
            let label = self.texts.fmt("tui.menu.link", &[("address", &address)]);
            Item::new(label, Action::OpenLink(address))
        };
        let items: Vec<Item> = addresses.into_iter().take(OFFERED).map(item).collect();
        if let Some(Overlay::Panel(menu)) = &mut self.overlay {
            let split = |i: &Item| matches!(i.action, Action::SplitSide(_));
            let place = menu.items.iter().position(split).unwrap_or(0);
            menu.items.splice(place..place, items);
        }
    }
}

#[cfg(test)]
#[path = "links/tests.rs"]
mod tests;
