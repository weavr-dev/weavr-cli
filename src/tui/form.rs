//! A window whose rows have values that are changed in place: the settings and the window that
//! shares a terminal. Like the lists it is rebuilt from the state after each change, and what
//! it does is an [`Action`].

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Clear, Paragraph};

use super::hits::{clip, contains, width};
use super::meant::Spot;
use super::overlay::{Action, Key, Outcome, Page, centred, title, wrap};
use super::theme::Theme;

const WIDTH: u16 = 72;
/// Between the longest label and the values.
const GAP: u16 = 3;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Does {
    /// The name of the rows below it.
    Heading,
    /// `←` and `→`; without one there is nothing further on that side.
    Turn(Option<Action>, Option<Action>),
    /// Leads to a window of its own.
    Open(Action),
    /// In one row with the other buttons, at the end of the window.
    Button(Action),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub label: String,
    pub value: String,
    pub does: Does,
    /// Said under the rows while this one is chosen.
    pub about: String,
    /// All values in a window of their own, when there are many.
    pub list: Option<Action>,
}

impl Row {
    pub fn new(label: String, value: String, does: Does) -> Row {
        Row {
            label,
            value,
            does,
            about: String::new(),
            list: None,
        }
    }

    pub fn about(self, about: String) -> Row {
        Row { about, ..self }
    }
}

/// A sentence under the rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Said {
    pub text: String,
    /// It means more than the narrowest choice: drawn as a warning, with a sign.
    pub wide: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Form {
    pub page: Page,
    pub title: String,
    pub rows: Vec<Row>,
    pub selected: usize,
    pub said: Vec<Said>,
    /// Enter goes to the next row, and presses only buttons: nothing is done by pressing it
    /// again and again.
    pub careful: bool,
    /// Why the last try failed, above the rows.
    pub error: Option<String>,
    /// Rows of the text scrolled past.
    pub scroll: usize,
}

struct Places {
    outer: Rect,
    top: Vec<(Rect, String)>,
    /// Rows by index with the column of the value.
    rows: Vec<(Rect, usize)>,
    value: u16,
    buttons: Vec<(Rect, usize)>,
    text: Vec<(Rect, String, bool)>,
    furthest: usize,
}

impl Form {
    fn is_button(&self, index: usize) -> bool {
        matches!(self.rows.get(index), Some(row) if matches!(row.does, Does::Button(_)))
    }

    /// The first row that can be chosen.
    pub fn first(&self) -> usize {
        let choosable = |row: &Row| row.does != Does::Heading;
        self.rows.iter().position(choosable).unwrap_or(0)
    }

    fn step(&mut self, down: bool) {
        let mut at = self.selected;
        loop {
            let next = if down { at + 1 } else { at.wrapping_sub(1) };
            match self.rows.get(next) {
                None => return,
                Some(row) if row.does == Does::Heading => at = next,
                Some(_) => {
                    self.selected = next;
                    return;
                }
            }
        }
    }

    fn turn(&mut self, on: bool) -> Outcome {
        match self.rows.get(self.selected).map(|row| &row.does) {
            Some(Does::Turn(back, forth)) => {
                let action = if on { forth } else { back };
                action.clone().map_or(Outcome::Stay, Outcome::Run)
            }
            Some(Does::Button(_)) => {
                let next = if on {
                    self.selected + 1
                } else {
                    self.selected.wrapping_sub(1)
                };
                if self.is_button(next) {
                    self.selected = next;
                }
                Outcome::Stay
            }
            _ => Outcome::Stay,
        }
    }

    fn press(&mut self) -> Outcome {
        if let Some(list) = self.rows.get(self.selected).and_then(|r| r.list.clone()) {
            return Outcome::Run(list);
        }
        match self.rows.get(self.selected).map(|row| row.does.clone()) {
            Some(Does::Button(action) | Does::Open(action)) => Outcome::Run(action),
            Some(Does::Turn(..)) if !self.careful => self.turn(true),
            _ => {
                self.step(true);
                Outcome::Stay
            }
        }
    }

    pub fn key(&mut self, key: Key, area: Rect) -> Outcome {
        match key {
            Key::Up => self.step(false),
            Key::Down | Key::Tab => self.step(true),
            Key::Left => return self.turn(false),
            Key::Right => return self.turn(true),
            Key::Enter => return self.press(),
            Key::Esc => return Outcome::Close,
            Key::PageUp => self.scroll = self.scroll.saturating_sub(5),
            Key::PageDown => {
                self.scroll = (self.scroll + 5).min(self.places(area).furthest);
            }
            _ => {}
        }
        Outcome::Stay
    }

    pub(super) fn spots(&self, area: Rect) -> Vec<Spot> {
        let places = self.places(area);
        let all = places.rows.into_iter().chain(places.buttons);
        let spot = |(place, index): (Rect, usize)| {
            let row = &self.rows[index];
            let does = format!("{:?} {}", row.does, row.value);
            let name = match &row.does {
                Does::Heading => return None,
                Does::Turn(..) => format!("{index}"),
                Does::Open(action) | Does::Button(action) => format!("{action:?}"),
            };
            Some(Spot { place, name, does })
        };
        all.filter_map(spot).collect()
    }

    /// Whether a click in column `col` of a row is for the list of all its values.
    fn lists_at(&self, index: usize, value: u16, col: u16) -> bool {
        let row = &self.rows[index];
        let arrows = [value, value + 2 + width(&row.value)];
        let arrow = arrows.iter().any(|x| (*x..x + 2).contains(&col));
        row.list.is_some() && !self.careful && !arrow
    }

    pub fn wheel(&mut self, up: bool) {
        self.step(!up);
    }

    pub fn click(&mut self, area: Rect, col: u16, row: u16) -> Outcome {
        let places = self.places(area);
        let all = places.rows.iter().chain(&places.buttons);
        let hit = all.clone().find(|(r, _)| contains(*r, col, row));
        let Some(index) = hit.map(|(_, index)| *index) else {
            return match contains(places.outer, col, row) {
                true => Outcome::Stay,
                false => Outcome::Close,
            };
        };
        let was = std::mem::replace(&mut self.selected, index);
        match self.rows[index].does {
            Does::Heading => {
                self.selected = was;
                Outcome::Stay
            }
            Does::Turn(..) if self.careful && col < places.value => Outcome::Stay,
            // Between the arrows is the value, which opens the list there is of them.
            Does::Turn(..) if self.lists_at(index, places.value, col) => self.press(),
            // On the arrow before the value.
            Does::Turn(..) if (places.value..places.value + 2).contains(&col) => self.turn(false),
            // Behind the last value the click goes back: a choice of two is always changed.
            Does::Turn(_, None) => self.turn(false),
            Does::Turn(..) => self.turn(true),
            Does::Open(_) | Does::Button(_) => self.press(),
        }
    }

    fn places(&self, area: Rect) -> Places {
        // The last row says what the keys do; a long window leaves it in sight.
        let height = area.height.saturating_sub(u16::from(area.height > 6));
        let area = Rect { height, ..area };
        let wide = WIDTH.min(area.width);
        let inner = wide.saturating_sub(2);
        let written = |text: &str, sign: bool| {
            let indent = indent(text);
            let room = inner.saturating_sub(if sign { 4 } else { 2 });
            let rows = wrap(text.trim_start(), room.saturating_sub(indent));
            let lead = move |i: usize| match (sign, i) {
                (true, 0) => "! ".to_owned(),
                (true, _) => "  ".to_owned(),
                _ => " ".repeat(usize::from(indent)),
            };
            let rows = rows.into_iter().enumerate();
            rows.map(move |(i, row)| (lead(i) + &row, sign))
        };
        let mut said: Vec<(String, bool)> = Vec::new();
        // The window keeps its size while the choice moves: the longest one has room.
        let abouts = self.rows.iter().filter(|r| !r.about.is_empty());
        if let Some(high) = abouts.map(|r| written(&r.about, false).count()).max() {
            let about = self.rows.get(self.selected).map_or("", |r| &r.about);
            said.extend(written(about, false));
            said.resize(high, (String::new(), false));
        }
        for line in &self.said {
            said.extend(written(&line.text, line.wide));
        }
        let listed: Vec<usize> = (0..self.rows.len())
            .filter(|i| !self.is_button(*i))
            .collect();
        let buttons: Vec<usize> = (0..self.rows.len())
            .filter(|i| self.is_button(*i))
            .collect();
        // The buttons and the rows matter more than the text and the air around it.
        let foot = if buttons.is_empty() { 0 } else { 1 };
        let high = area.height.saturating_sub(2);
        let mut room = usize::from(high.saturating_sub(foot));
        let row_count = listed.len().min(room);
        room -= row_count;
        let mut top = match &self.error {
            Some(why) => wrap(why, inner.saturating_sub(2)),
            None => Vec::new(),
        };
        top.truncate(room);
        room -= top.len();
        let gaps = usize::from(!said.is_empty()) + usize::from(foot);
        let (gaps, furthest) = match room.checked_sub(said.len()) {
            Some(rest) => (gaps.min(rest), 0),
            None => (0, said.len() - room.saturating_sub(1).min(said.len())),
        };
        let shown_text = if furthest > 0 { room } else { said.len() };
        let scroll = self.scroll.min(furthest);
        if furthest > 0 && room > 0 {
            let more = format!("↑ {scroll}  ↓ {}  PgUp/PgDn", furthest - scroll);
            said = said.into_iter().skip(scroll).take(room - 1).collect();
            said.push((more, false));
        }
        let all = top.len() + row_count + shown_text + gaps + usize::from(foot) + 2;
        let outer = centred(area, wide, u16::try_from(all).unwrap_or(u16::MAX));
        let mut y = outer.y + 1;
        let mut next = |skip: u16| {
            let rect = Rect::new(outer.x + 1, y + skip, inner, 1);
            y += skip + 1;
            rect
        };
        let top: Vec<(Rect, String)> = top.into_iter().map(|line| (next(0), line)).collect();
        // Where not all rows fit, the chosen one is among those shown.
        let at = listed.iter().position(|i| *i == self.selected);
        let from = match at {
            Some(at) => (at + 1).saturating_sub(row_count),
            None => listed.len() - row_count,
        };
        let rows = from..from + row_count;
        let rows: Vec<(Rect, usize)> = rows.map(|i| (next(0), listed[i])).collect();
        let mut gap = u16::from(gaps > 0);
        let text = said.into_iter().take(shown_text).map(|(line, wide)| {
            let rect = next(std::mem::take(&mut gap));
            (rect, line, wide)
        });
        let text: Vec<(Rect, String, bool)> = text.collect();
        let gap = u16::from(gaps > usize::from(!text.is_empty()));
        let mut foot = next(gap);
        foot.x += 1;
        let mut placed = Vec::new();
        for index in buttons {
            let w = width(&self.rows[index].label) + 1;
            let end = outer.right().saturating_sub(1);
            if foot.x + w <= end && foot.y + 1 < outer.bottom() {
                placed.push((Rect { width: w, ..foot }, index));
            }
            foot.x += w + 1;
        }
        let labels = listed.iter().map(|i| &self.rows[*i]);
        let labels = labels.filter(|r| r.does != Does::Heading);
        let longest = labels.map(|r| width(&r.label)).max().unwrap_or(0);
        Places {
            outer,
            top,
            rows,
            value: outer.x + 3 + (longest + GAP).min(inner / 2),
            buttons: placed,
            text,
            furthest,
        }
    }

    pub fn render(&self, frame: &mut Frame<'_>, area: Rect, theme: &Theme) {
        let places = self.places(area);
        frame.render_widget(Clear, places.outer);
        let block = Block::bordered()
            .border_style(theme.focus())
            .title(title(&self.title, theme));
        frame.render_widget(block.style(theme.raised()), places.outer);
        for (rect, line) in places.top {
            let line = Line::styled(format!(" {line}"), theme.warning());
            frame.render_widget(Paragraph::new(line), rect);
        }
        for (rect, index) in places.rows {
            let row = &self.rows[index];
            if row.does == Does::Heading {
                let name = clip(&row.label, rect.width.saturating_sub(1));
                let line = Line::styled(format!(" {name}"), theme.muted());
                frame.render_widget(Paragraph::new(line), rect);
                continue;
            }
            let chosen = index == self.selected;
            let lead = places.value.saturating_sub(rect.x + 2);
            let label = clip(&row.label, lead.saturating_sub(1));
            let gap = " ".repeat(usize::from(lead.saturating_sub(width(&label))));
            // The arrows stand only where there is something further on their side.
            let (back, forth) = match &row.does {
                Does::Turn(back, forth) if chosen => (back.is_some(), forth.is_some()),
                _ => (false, false),
            };
            let back = if back { "‹ " } else { "  " };
            let forth = if forth { " ›" } else { "" };
            let room = rect.right().saturating_sub(places.value + 4);
            let value = clip(&row.value, room);
            let sign = if chosen { "› " } else { "  " };
            let text = format!("{sign}{label}{gap}{back}{value}{forth}");
            let fill = rect.width.saturating_sub(width(&text));
            let mut line = Line::from(text + &" ".repeat(usize::from(fill)));
            if chosen {
                line = line.style(theme.selected());
            }
            frame.render_widget(Paragraph::new(line), rect);
        }
        for (rect, text, wide) in places.text {
            let line = match wide {
                true => Line::styled(format!(" {text}"), theme.warning()),
                false => Line::from(Span::raw(format!(" {text}"))),
            };
            frame.render_widget(Paragraph::new(line), rect);
        }
        for (rect, index) in places.buttons {
            let sign = if index == self.selected { "›" } else { " " };
            let style = match index == self.selected {
                true => theme.selected(),
                false => theme.accent(),
            };
            let label = Line::from(vec![
                Span::styled(sign, style),
                Span::styled(self.rows[index].label.clone(), style),
            ]);
            frame.render_widget(Paragraph::new(label), rect);
        }
    }
}

/// Spaces before a line that belongs to the one above it.
fn indent(text: &str) -> u16 {
    let lead = text.len() - text.trim_start().len();
    u16::try_from(lead).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    use super::super::theme;
    use super::*;

    const AREA: Rect = Rect::new(0, 0, 80, 24);

    fn form(careful: bool) -> Form {
        let row = |label: &str, does| Row::new(label.into(), format!("{label}-value"), does);
        let turn = || Does::Turn(Some(Action::ToggleF1), Some(Action::ToggleSound));
        Form {
            page: Page::Settings,
            title: "Window".into(),
            rows: vec![
                row("Group", Does::Heading),
                row("One", turn()),
                row("Two", Does::Turn(None, Some(Action::ToggleSound))),
                row("More…", Does::Open(Action::NewTab)),
                row("[Cancel]", Does::Button(Action::Dismiss)),
                row("[Do it]", Does::Button(Action::ShareNow)),
            ],
            selected: 1,
            said: vec![
                Said {
                    text: "A plain sentence.".into(),
                    wide: false,
                },
                Said {
                    text: "A wide one. ".repeat(12).trim().into(),
                    wide: true,
                },
            ],
            careful,
            error: careful.then(|| "It was refused.".into()),
            scroll: 0,
        }
    }

    fn drawn(form: &Form, area: Rect) -> Vec<String> {
        let mut terminal = Terminal::new(TestBackend::new(area.width, area.height)).unwrap();
        let theme = theme::Theme::named("weavr");
        terminal.draw(|f| form.render(f, area, &theme)).unwrap();
        let cells = terminal.backend().buffer().content().to_vec();
        let row = |r: &[ratatui::buffer::Cell]| r.iter().map(|c| c.symbol()).collect();
        cells.chunks(usize::from(area.width)).map(row).collect()
    }

    fn click(form: &mut Form, text: &str) -> Outcome {
        let screen = drawn(form, AREA);
        let row = screen.iter().position(|l| l.contains(text)).unwrap();
        let col = screen[row].split(text).next().unwrap().chars().count();
        form.click(
            AREA,
            u16::try_from(col).unwrap(),
            u16::try_from(row).unwrap(),
        )
    }

    #[test]
    fn arrows_change_the_chosen_row_and_only_it() {
        let mut form = form(false);
        assert_eq!(form.key(Key::Left, AREA), Outcome::Run(Action::ToggleF1));
        assert_eq!(
            form.key(Key::Right, AREA),
            Outcome::Run(Action::ToggleSound)
        );
        form.key(Key::Up, AREA);
        assert_eq!(
            form.selected, 1,
            "a heading is not chosen, and it does not go around"
        );
        form.key(Key::Down, AREA);
        assert_eq!(
            form.key(Key::Left, AREA),
            Outcome::Stay,
            "nothing before it"
        );
        assert_eq!(
            form.key(Key::Enter, AREA),
            Outcome::Run(Action::ToggleSound)
        );
        form.key(Key::Tab, AREA);
        assert_eq!(form.key(Key::Enter, AREA), Outcome::Run(Action::NewTab));
    }

    #[test]
    fn the_window_keeps_its_size_while_the_choice_moves() {
        let mut form = form(false);
        form.rows[2].about = "A long sentence about the second row. ".repeat(4);
        form.rows[3].about = "Short.".into();
        let sizes = (1..form.rows.len()).map(|selected| {
            form.selected = selected;
            form.places(AREA).outer
        });
        let sizes: Vec<Rect> = sizes.collect();
        assert!(sizes.iter().all(|size| *size == sizes[0]), "{sizes:?}");
    }

    #[test]
    fn enter_again_and_again_ends_on_the_first_button() {
        let mut form = form(true);
        assert_eq!(form.key(Key::Enter, AREA), Outcome::Stay);
        form.key(Key::Enter, AREA);
        form.selected = 4;
        for _ in 0..5 {
            assert_eq!(form.key(Key::Enter, AREA), Outcome::Run(Action::Dismiss));
        }
        form.key(Key::Right, AREA);
        assert_eq!(form.key(Key::Enter, AREA), Outcome::Run(Action::ShareNow));
        form.key(Key::Left, AREA);
        assert_eq!(form.selected, 4);
    }

    #[test]
    fn clicks_find_what_is_drawn() {
        let mut form = form(true);
        assert_eq!(click(&mut form, "‹ "), Outcome::Run(Action::ToggleF1));
        assert_eq!(
            click(&mut form, "One-value"),
            Outcome::Run(Action::ToggleSound)
        );
        assert_eq!(click(&mut form, "Two "), Outcome::Stay, "only chosen");
        assert_eq!(form.selected, 2);
        assert_eq!(click(&mut form, "Group"), Outcome::Stay);
        assert_eq!(form.selected, 2);
        assert_eq!(click(&mut form, "[Do it]"), Outcome::Run(Action::ShareNow));
        assert_eq!(click(&mut form, "plain"), Outcome::Stay);
        assert_eq!(form.click(AREA, 0, 0), Outcome::Close);
        let screen = drawn(&form, AREA).concat();
        assert!(screen.contains(" ! A wide one."), "{screen}");
        assert_eq!(
            screen.matches('›').count(),
            1,
            "one row is chosen: {screen}"
        );
    }

    #[test]
    fn it_fits_any_terminal_and_long_text_scrolls() {
        for (cols, rows) in [
            (80, 24),
            (80, 11),
            (40, 9),
            (24, 6),
            (10, 4),
            (5, 3),
            (1, 1),
        ] {
            let area = Rect::new(0, 0, cols, rows);
            let mut form = form(true);
            for selected in 1..form.rows.len() {
                form.selected = selected;
                let screen = drawn(&form, area).concat();
                if cols > 20 && rows > 4 {
                    assert!(screen.contains('›'), "{cols}x{rows} {selected}: {screen}");
                }
            }
            let places = form.places(area);
            let all = places.top.iter().map(|t| t.0);
            let all = all.chain(places.rows.iter().map(|r| r.0));
            let all = all.chain(places.text.iter().map(|t| t.0));
            let mut end = 0;
            for rect in all.chain(places.buttons.iter().map(|b| b.0)) {
                assert!(rect.y >= end || rect.y + 1 == end, "{cols}x{rows}");
                assert!(
                    rect.bottom() < places.outer.bottom().max(2),
                    "{cols}x{rows}"
                );
                end = rect.bottom();
            }
        }
        let small = Rect::new(0, 0, 60, 11);
        let mut form = form(true);
        assert!(drawn(&form, small).concat().contains("PgUp/PgDn"));
        form.key(Key::PageDown, small);
        assert!(form.scroll > 0);
    }
}
