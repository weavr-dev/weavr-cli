//! "Find in this terminal": a field in the status bar, and the places of its text in what the
//! pane keeps of the terminal lit up.

use std::ops::RangeInclusive;
use std::time::{Duration, Instant};

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Modifier;
use weavr_types::SessionId;

use super::app::{App, Notice};
use super::field::Field;
use super::hits::{Target, width};
use super::keys::{KeyInput, TuiCommand};
use super::overlay::{Key, decode};

/// Lines a pane keeps of a terminal, as many as the local service does.
pub const HISTORY_LINES: usize = 10_000;
/// New output is searched at most this often.
const AGAIN_AFTER: Duration = Duration::from_millis(200);
/// Columns the field keeps before the hints give way.
const FIELD_LEAST: u16 = 26;

/// A row, counted from the first one the terminal had since the search began, and a column.
type Place = (usize, u16);

/// The first and the last cell of a match.
type Hit = RangeInclusive<Place>;

/// A row's text as it is compared.
struct Row {
    text: String,
    /// The column of each character, unless every column has one.
    cols: Option<Vec<u16>>,
    /// The next row goes on with it: the terminal broke the line only because it was full.
    goes_on: bool,
}

impl Row {
    fn read(screen: &vt100::Screen, row: u16, cols: u16, text: &str) -> Row {
        let beyond = (cols..).map_while(|c| screen.cell(row, c));
        let hidden = beyond.into_iter().any(vt100::Cell::has_contents);
        let goes_on = screen.row_wrapped(row) && !hidden;
        if text.is_ascii() {
            return Row {
                text: text.to_ascii_lowercase(),
                cols: None,
                goes_on,
            };
        }
        let mut row_text = String::new();
        let mut places = Vec::new();
        let mut blanks = 0;
        for col in 0..cols {
            let Some(cell) = screen.cell(row, col) else {
                break;
            };
            if cell.is_wide_continuation() {
                continue;
            }
            if !cell.has_contents() {
                blanks += 1;
                continue;
            }
            for blank in (1..=blanks).rev() {
                row_text.push(' ');
                places.push(col - blank);
            }
            blanks = 0;
            for c in cell.contents().chars() {
                row_text.push(fold(c));
                places.push(col);
            }
        }
        Row {
            text: row_text,
            cols: Some(places),
            goes_on,
        }
    }

    /// The column of the character at byte `at` of the text.
    fn col(&self, at: usize) -> u16 {
        let Some(cols) = &self.cols else {
            return u16::try_from(at).unwrap_or(u16::MAX);
        };
        let before = self.text.char_indices().take_while(|(i, _)| *i < at);
        cols.get(before.count()).copied().unwrap_or_default()
    }
}

/// `c` without its case. One character stays one, so that places stay right; the four Turkish
/// letters i are one letter, since "IŞIK" and "ışık" are the same word.
fn fold(c: char) -> char {
    match c {
        'İ' | 'ı' | 'I' => 'i',
        c => c.to_lowercase().next().unwrap_or(c),
    }
}

/// Every row of `screen` and its history, the oldest first. The view stays where it is.
fn read(screen: &mut vt100::Screen) -> Vec<Row> {
    let was = screen.scrollback();
    let (page, cols) = screen.size();
    let (page, cols) = (page.get(), cols.get());
    let mut above = screen.scrollback_len();
    let mut rows = Vec::with_capacity(above + usize::from(page));
    loop {
        screen.set_scrollback(above);
        let take = match above {
            0 => page,
            n => u16::try_from(n).map_or(page, |n| n.min(page)),
        };
        let texts = (0..take).zip(screen.rows(0, cols));
        rows.extend(texts.map(|(row, text)| Row::read(screen, row, cols, &text)));
        if above == 0 {
            break;
        }
        above -= usize::from(take);
    }
    screen.set_scrollback(was);
    rows
}

/// Where `wanted` stands in `rows`, the first of which is number `base`; the oldest first.
fn search(rows: &[Row], base: usize, wanted: &str) -> Vec<Hit> {
    let wanted: String = wanted.chars().map(fold).collect();
    let last = wanted.chars().next_back().map_or(0, char::len_utf8);
    let mut hits = Vec::new();
    if wanted.is_empty() {
        return hits;
    }
    let mut first = 0;
    for line in rows.split_inclusive(|row| !row.goes_on) {
        let joined: String;
        let text = match line {
            [row] => &row.text,
            _ => {
                joined = line.iter().map(|row| row.text.as_str()).collect();
                &joined
            }
        };
        let place = |mut at: usize| {
            for (i, row) in line.iter().enumerate() {
                if at < row.text.len() {
                    return (base + first + i, row.col(at));
                }
                at -= row.text.len();
            }
            (base + first, 0)
        };
        let found = text.match_indices(wanted.as_str());
        hits.extend(found.map(|(at, _)| place(at)..=place(at + wanted.len() - last)));
        first += line.len();
    }
    hits
}

pub struct Find {
    session: SessionId,
    field: Field,
    rows: Vec<Row>,
    hits: Vec<Hit>,
    /// The match in use.
    at: Option<usize>,
    /// Rows that fell off the top of the history since the search began.
    base: usize,
    /// The lowest row that was in sight when it began: what is above it is found first.
    from: usize,
    /// The size of the screen when the rows were read, and when that was.
    read: Option<((u16, u16), Instant)>,
    /// There is new output since then.
    stale: bool,
    /// Rows of the pane that shows the terminal.
    height: u16,
}

impl Find {
    /// Reads the terminal again; the match in use stays, or the next older one takes over.
    fn read_again(&mut self, screen: &mut vt100::Screen, now: Instant) {
        self.rows = read(screen);
        self.read = Some((size(screen), now));
        self.stale = false;
        let was = self.current().map(|hit| *hit.start());
        self.look(was.unwrap_or((self.from, u16::MAX)));
    }

    /// Looks for the text; the match at `near`, or the one before it, becomes the one in use.
    fn look(&mut self, near: Place) {
        self.hits = search(&self.rows, self.base, &self.field.value());
        let up_to = self.hits.partition_point(|hit| *hit.start() <= near);
        self.at = (!self.hits.is_empty()).then(|| up_to.saturating_sub(1));
    }

    fn current(&self) -> Option<&Hit> {
        self.hits.get(self.at?)
    }

    /// The next older match, or the next newer one; past the end it begins again.
    fn step(&mut self, older: bool) {
        let count = self.hits.len();
        self.at = self.at.map(|at| match older {
            true => (at + count - 1) % count.max(1),
            false => (at + 1) % count.max(1),
        });
    }

    /// Scrolls to the match in use unless it is in sight.
    fn show(&self, screen: &mut vt100::Screen) {
        let Some(hit) = self.current() else { return };
        let history = screen.scrollback_len();
        let first = hit.start().0.saturating_sub(self.base);
        let last = hit.end().0.saturating_sub(self.base);
        let high = usize::from(self.height.min(size(screen).0).max(1));
        let top = history - screen.scrollback();
        if first < top || last >= top + high {
            let above = high / 3;
            screen.set_scrollback((history + above).saturating_sub(first));
        }
    }

    /// Gives new output to the terminal. With a match in use the view stays on its text, which
    /// output would push up otherwise.
    fn output(&mut self, parser: &mut vt100::Parser, bytes: &[u8]) {
        let screen = parser.screen_mut();
        let (before, up) = (screen.scrollback_len(), screen.scrollback());
        let program = screen.alternate_screen();
        // A full history does not grow, but a view one line up counts the lines that pass.
        let count = before > 0 && before + bytes.len() >= screen.scrollback_capacity();
        if count {
            screen.set_scrollback(1);
        }
        parser.process(bytes);
        let screen = parser.screen_mut();
        self.stale = true;
        if screen.alternate_screen() != program {
            // Another screen, with a history of its own.
            screen.set_scrollback(0);
            self.read = None;
            return;
        }
        let after = screen.scrollback_len();
        let moved = match count {
            true => screen.scrollback().saturating_sub(1),
            false => after.saturating_sub(before),
        };
        self.base += (before + moved).saturating_sub(after);
        let hold = up > 0 || self.at.is_some();
        screen.set_scrollback(if hold { up + moved } else { 0 });
    }

    /// `3 of 17`, counted from the newest.
    fn number(&self) -> Option<(usize, usize)> {
        Some((self.hits.len() - self.at?, self.hits.len()))
    }
}

fn size(screen: &vt100::Screen) -> (u16, u16) {
    let (rows, cols) = screen.size();
    (rows.get(), cols.get())
}

impl App {
    /// Opens the field for the terminal in use.
    pub(super) fn open_find(&mut self, area: Rect) {
        let focus = self.focused_pane();
        let shown = self.shown_panes(area).into_iter();
        let shown = shown.filter(|s| Some(s.pane) == focus);
        let height = shown.map(|s| s.inner.height).max().unwrap_or_default();
        let id = focus.and_then(|pane| self.session_in(pane)).cloned();
        let Some((session, s)) = id.and_then(|id| Some((id.clone(), self.sessions.get_mut(&id)?)))
        else {
            self.notice = Some(Notice::Text(self.texts.get("tui.find.no_terminal")));
            return;
        };
        let screen = s.parser.screen_mut();
        let top = screen.scrollback_len() - screen.scrollback();
        let mut find = Find {
            session,
            field: Field::default(),
            rows: Vec::new(),
            hits: Vec::new(),
            at: None,
            base: 0,
            from: top + usize::from(height).saturating_sub(1),
            read: None,
            stale: false,
            height,
        };
        find.read_again(screen, Instant::now());
        self.find = Some(find);
    }

    /// While the field is open, keys belong to it. Gives back what it has no use for.
    pub(super) fn typed_in_find(&mut self, input: KeyInput) -> Option<KeyInput> {
        let Some(find) = &mut self.find else {
            return Some(input);
        };
        let keys = match input {
            KeyInput::Forward(bytes) | KeyInput::Paste(bytes) => decode(&bytes),
            KeyInput::F1(_) => {
                self.find = None;
                return Some(KeyInput::Command(TuiCommand::Commands));
            }
            KeyInput::Command(_) => {
                self.find = None;
                return Some(input);
            }
            other => return Some(other),
        };
        let session = self.sessions.get_mut(&find.session);
        let Some(screen) = session.map(|s| s.parser.screen_mut()) else {
            self.find = None;
            return None;
        };
        if find.stale {
            find.read_again(screen, Instant::now());
        }
        for key in keys {
            match key {
                Key::Esc => {
                    self.find = None;
                    return None;
                }
                Key::Enter | Key::Up => find.step(true),
                Key::Down => find.step(false),
                key if find.field.key(key) => find.look((find.from, u16::MAX)),
                _ => continue,
            }
            find.show(screen);
        }
        None
    }

    /// Output of a terminal, for its screen.
    pub(super) fn feed(&mut self, id: &SessionId, bytes: &[u8]) {
        let Some(session) = self.sessions.get_mut(id) else {
            return;
        };
        match self.find.as_mut().filter(|f| f.session == *id) {
            Some(find) => find.output(&mut session.parser, bytes),
            None => session.parser.process(bytes),
        }
    }

    /// The screen of a terminal was made anew.
    pub(super) fn find_from_scratch(&mut self, id: &SessionId) {
        if let Some(find) = self.find.as_mut().filter(|f| f.session == *id) {
            find.read = None;
        }
    }

    /// Before each drawing: ends the search when something else has the keyboard, and looks at
    /// what is new.
    pub(super) fn settle_find(&mut self, now: Instant) {
        let Some(find) = &self.find else { return };
        let in_use = self.focused_pane().and_then(|pane| self.session_in(pane));
        if self.overlay.is_some() || self.help || in_use != Some(&find.session) {
            self.find = None;
        }
        let Some(find) = &mut self.find else { return };
        let Some(session) = self.sessions.get_mut(&find.session) else {
            return;
        };
        let screen = session.parser.screen_mut();
        match find.read.filter(|(was, _)| *was == size(screen)) {
            Some((_, at)) => {
                if find.stale && now.saturating_duration_since(at) >= AGAIN_AFTER {
                    find.read_again(screen, now);
                }
            }
            // The size changed, which also takes the view to the end.
            None => {
                find.read_again(screen, now);
                find.show(screen);
            }
        }
    }

    /// The right part of the status bar while the field is open: which match it is, then the
    /// buttons if they fit.
    pub(super) fn find_hints(&self, room: u16) -> Option<Vec<(String, Option<Target>)>> {
        let find = self.find.as_ref().filter(|_| !self.prefix_armed())?;
        let mut parts = Vec::new();
        if !find.field.is_empty() {
            parts.push(match find.number() {
                Some((at, all)) => {
                    let numbers = [("at", &*at.to_string()), ("all", &*all.to_string())];
                    self.texts.fmt("tui.find.count", &numbers)
                }
                None => self.texts.get("tui.find.none"),
            });
        }
        let buttons = [
            (self.texts.get("tui.find.older"), Key::Enter),
            (self.texts.get("tui.find.newer"), Key::Down),
            (self.labels.close.clone(), Key::Esc),
        ];
        let mut out: Vec<(String, Option<Target>)> = Vec::new();
        out.extend(parts.into_iter().map(|part| (part, None)));
        // With little room the way out stays to the last.
        let long = |of: &[(String, Key)]| of.iter().map(|(text, _)| width(text) + 1).sum::<u16>();
        let taken = out.iter().map(|(text, _)| width(text) + 1).sum::<u16>() + FIELD_LEAST;
        let fits = |from: &usize| taken + long(&buttons[*from..]) <= room;
        let from = [0, 2].into_iter().find(fits).unwrap_or(buttons.len());
        for (text, key) in buttons.into_iter().skip(from) {
            out.push((" ".to_owned(), None));
            out.push((text, Some(Target::Press(key))));
        }
        out.push((" ".to_owned(), None));
        Some(out)
    }

    /// The field, behind its name in the left part of the status bar at `rect`.
    pub(super) fn render_find(&self, frame: &mut Frame<'_>, rect: Rect) {
        // A message takes its place until the next key.
        let hidden = self.prefix_armed() || self.notice.is_some();
        let Some(find) = self.find.as_ref().filter(|_| !hidden) else {
            return;
        };
        let name = width(&self.texts.get("tui.find.name")) + 2;
        let rect = Rect {
            x: rect.x + name.min(rect.width),
            width: rect.width.saturating_sub(name),
            ..rect
        };
        if rect.width > 0 {
            find.field.draw(frame, rect, self.theme.bar());
        }
    }

    /// Lights up the matches in sight in the pane at `inner`. The one in use is underlined too:
    /// colour alone does not tell it apart.
    pub(super) fn light_up(&self, id: &SessionId, inner: Rect, frame: &mut Frame<'_>) {
        let (Some(find), Some(session)) = (&self.find, self.sessions.get(id)) else {
            return;
        };
        if find.session != *id {
            return;
        }
        let screen = session.parser.screen();
        let top = find.base + screen.scrollback_len() - screen.scrollback();
        let below = top + usize::from(inner.height.min(size(screen).0));
        let before = find.hits.partition_point(|hit| hit.end().0 < top);
        let seen = find.hits.iter().enumerate().skip(before);
        for (i, hit) in seen.take_while(|(_, hit)| hit.start().0 < below) {
            for row in top.max(hit.start().0)..below.min(hit.end().0 + 1) {
                let y = inner.y + u16::try_from(row - top).unwrap_or_default();
                for col in (0..inner.width).filter(|col| hit.contains(&(row, *col))) {
                    if let Some(cell) = frame.buffer_mut().cell_mut((inner.x + col, y)) {
                        if find.at == Some(i) {
                            cell.modifier = Modifier::BOLD | Modifier::UNDERLINED;
                            cell.set_style(self.theme.accent_fill());
                        } else {
                            cell.modifier.toggle(Modifier::REVERSED);
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "find/tests.rs"]
mod tests;
