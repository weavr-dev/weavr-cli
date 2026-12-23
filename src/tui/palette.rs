//! The command list: everything the interface can do and every place it can go to, found by
//! typing a word of it. It only leads to where things are decided; it never answers a question,
//! shares, pairs or ends anything itself.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::widgets::{Block, Clear, Paragraph};

use super::app::App;
use super::field::{Field, in_sight};
use super::hits::{clip, contains, width};
use super::keymap::{self, COMMANDS, Needs};
use super::keys::TuiCommand;
use super::launch::{What, Where};
use super::meant::Spot;
use super::overlay::{Action, Key, Outcome, Overlay, Page, draw_row, key_in, title};
use super::theme::{self, AUTO, Theme};
use super::watch::Mark;
use crate::messages::{LANGUAGES, Messages};

const WIDTH: u16 = 72;
const HEIGHT: u16 = 18;
/// Terminals shown before anything is typed.
const FIRST_TERMINALS: usize = 4;
/// The place of the terminal with the keyboard, after all others.
const HERE: u8 = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Section {
    Go,
    /// What the left column has, where there is none.
    Weavr,
    Do,
    Open,
    Set,
}

impl Section {
    fn key(self) -> &'static str {
        match self {
            Section::Go => "tui.commands.go",
            Section::Weavr => "tui.commands.weavr",
            Section::Do => "tui.commands.do",
            Section::Open => "tui.commands.open",
            Section::Set => "tui.commands.set",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub section: Section,
    /// A sign before the text, which nobody types.
    sign: Option<char>,
    pub text: String,
    /// On the right: its shortcut, or the tab a terminal is in.
    aside: String,
    pub action: Action,
    /// Not shown until something is typed.
    only_found: bool,
    /// Other words people look for it with; never shown.
    words: String,
    /// It changes something at once, so it comes after all else that was found.
    switch: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Row {
    Heading(Section),
    /// An entry by its place in `entries`.
    Entry(usize),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Palette {
    title: String,
    headings: [(Section, String); 5],
    /// What the keys do, and what is said when nothing matches or more follows.
    keys: String,
    none: (String, String),
    more: (String, String),
    pub entries: Vec<Entry>,
    field: Field,
    /// The entries that match, best first.
    found: Vec<usize>,
    selected: usize,
}

/// Where its parts are; drawing and the mouse both read it.
struct Rects {
    outer: Rect,
    field: Rect,
    rule: Rect,
    rows: Vec<(Rect, Row)>,
    more: Option<(Rect, String)>,
    keys: Rect,
}

/// Lower case, with the letters Turkish adds to the alphabet as their plain relatives: whoever
/// types on another keyboard finds the same.
fn fold(text: &str) -> String {
    let plain = |c: char| match c {
        'ı' | 'İ' | 'I' => 'i',
        'ş' | 'Ş' => 's',
        'ğ' | 'Ğ' => 'g',
        'ü' | 'Ü' => 'u',
        'ö' | 'Ö' => 'o',
        'ç' | 'Ç' => 'c',
        c => c,
    };
    text.chars()
        .map(plain)
        .flat_map(char::to_lowercase)
        .collect()
}

/// How well an entry with folded `text` and other `words` matches folded `typed`, 0 being best;
/// `None` when a typed word is in neither. Letters scattered through it are no match: Enter
/// would do something nobody asked for.
fn rank(text: &str, words: &str, typed: &str) -> Option<u8> {
    let typed = typed.trim();
    let ends = |rest: &str| !rest.starts_with(char::is_alphanumeric);
    match text.strip_prefix(typed) {
        Some(rest) if ends(rest) => return Some(0),
        _ => {}
    }
    let one = |word: &str| {
        // Whether a word there begins with it, or is it, when `whole`.
        let begins = |text: &str, whole: bool| {
            text.match_indices(word).any(|(at, _)| {
                let (before, rest) = (&text[..at], &text[at + word.len()..]);
                !before.ends_with(char::is_alphanumeric) && (!whole || ends(rest))
            })
        };
        match () {
            () if begins(text, true) || begins(words, true) => Some(1),
            () if text.starts_with(typed) => Some(2),
            () if begins(text, false) => Some(3),
            () if begins(words, false) => Some(4),
            () => text.contains(word).then_some(5),
        }
    };
    let ranks: Option<Vec<u8>> = typed.split_whitespace().map(one).collect();
    ranks?.into_iter().max()
}

impl Palette {
    pub fn new(texts: &Messages, entries: Vec<Entry>) -> Palette {
        let around = |key: &str, name: &str| {
            let text = texts.fmt(key, &[(name, "\u{0}")]);
            let (before, after) = text.split_once('\u{0}').unwrap_or((&text, ""));
            (before.to_owned(), after.to_owned())
        };
        let mut palette = Palette {
            title: texts.get("tui.commands.title"),
            headings: [
                Section::Go,
                Section::Weavr,
                Section::Do,
                Section::Open,
                Section::Set,
            ]
            .map(|s| (s, texts.get(s.key()))),
            keys: texts.get("tui.keys.panel"),
            none: around("tui.commands.none", "text"),
            more: around("tui.commands.more", "count"),
            entries,
            field: Field::default(),
            found: Vec::new(),
            selected: 0,
        };
        palette.filter();
        palette
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    fn filter(&mut self) {
        let typed = fold(&self.field.value());
        self.selected = 0;
        let all = self.entries.iter().enumerate();
        if typed.trim().is_empty() {
            let shown = all.filter(|(_, e)| !e.only_found);
            self.found = shown.map(|(i, _)| i).collect();
            return;
        }
        let ranked = all.filter_map(|(i, e)| {
            let rank = rank(&fold(&e.text), &fold(&e.words), &typed)?;
            Some((e.switch, rank, i))
        });
        let mut ranked: Vec<(bool, u8, usize)> = ranked.collect();
        ranked.sort_unstable();
        self.found = ranked.into_iter().map(|(.., i)| i).collect();
    }

    /// All rows, with a heading before each section while nothing is typed.
    fn rows(&self) -> Vec<Row> {
        let mut rows = Vec::new();
        let mut last = None;
        for &index in &self.found {
            let section = self.entries[index].section;
            if self.field.value().trim().is_empty() && last != Some(section) {
                rows.push(Row::Heading(section));
                last = Some(section);
            }
            rows.push(Row::Entry(index));
        }
        rows
    }

    fn rects(&self, area: Rect) -> Rects {
        let (wide, high) = (WIDTH.min(area.width), HEIGHT.min(area.height));
        let outer = Rect {
            x: area.x + (area.width - wide) / 2,
            y: area.y + (area.height - high) / 3,
            width: wide,
            height: high,
        };
        let row = |offset: usize| {
            let offset = u16::try_from(offset).unwrap_or(u16::MAX);
            Rect {
                x: outer.x + 1,
                y: outer.y.saturating_add(1).saturating_add(offset),
                width: wide.saturating_sub(2),
                // Nothing outside the border, however low the window is.
                height: u16::from(offset.saturating_add(2) < high),
            }
        };
        let rows = self.rows();
        let room = usize::from(high.saturating_sub(5));
        let chosen = self.found.get(self.selected);
        let at = rows
            .iter()
            .position(|r| Some(r) == chosen.map(|i| Row::Entry(*i)).as_ref());
        // The first entry brings its heading along.
        let at = at.filter(|at| *at > 1);
        let full = rows.len() > room;
        let shown = in_sight(rows.len(), at, room - usize::from(full && room > 0));
        let (above, below) = (shown.start, rows.len() - shown.end);
        let more = full.then(|| {
            let (arrow, count) = if below > 0 {
                ('↓', below)
            } else {
                ('↑', above)
            };
            let (before, after) = &self.more;
            (row(1 + room), format!(" {arrow} {before}{count}{after}"))
        });
        let first = shown.start;
        let rows = rows.into_iter().enumerate().skip(first).take(shown.len());
        Rects {
            outer,
            field: row(0),
            rule: row(1),
            rows: rows.map(|(i, r)| (row(2 + i - first), r)).collect(),
            more: more.filter(|_| room > 0),
            keys: row(2 + room),
        }
    }

    fn step(&mut self, down: bool, rows: usize) {
        let last = self.found.len().saturating_sub(1);
        self.selected = match (rows, down) {
            // One row at a time goes round.
            (1, true) if self.selected == last => 0,
            (1, false) if self.selected == 0 => last,
            (_, true) => (self.selected + rows).min(last),
            (_, false) => self.selected.saturating_sub(rows),
        };
    }

    pub fn key(&mut self, key: Key, area: Rect) -> Outcome {
        let page = self.rects(area).rows.len().max(1);
        match key {
            Key::Up => self.step(false, 1),
            Key::Down | Key::Tab => self.step(true, 1),
            Key::PageUp => self.step(false, page),
            Key::PageDown => self.step(true, page),
            Key::Enter => {
                let chosen = self.found.get(self.selected);
                return chosen.map_or(Outcome::Stay, |i| {
                    Outcome::Run(self.entries[*i].action.clone())
                });
            }
            Key::Esc if self.field.is_empty() => return Outcome::Close,
            Key::Esc => {
                self.field = Field::default();
                self.filter();
            }
            key => {
                if self.field.key(key) {
                    self.filter();
                }
            }
        }
        Outcome::Stay
    }

    pub fn wheel(&mut self, up: bool) {
        let last = self.found.len().saturating_sub(1);
        self.selected = match up {
            true => self.selected.saturating_sub(1),
            false => (self.selected + 1).min(last),
        };
    }

    pub fn click(&mut self, area: Rect, col: u16, row: u16) -> Outcome {
        let rects = self.rects(area);
        if contains(rects.keys, col, row) {
            let key = key_in(&self.keys, col.saturating_sub(rects.keys.x + 1));
            return key.map_or(Outcome::Stay, |key| self.key(key, area));
        }
        let hit = rects.rows.iter().find(|(r, _)| contains(*r, col, row));
        match hit {
            Some((_, Row::Entry(index))) => Outcome::Run(self.entries[*index].action.clone()),
            _ if contains(rects.outer, col, row) => Outcome::Stay,
            _ => Outcome::Close,
        }
    }

    pub(super) fn spots(&self, area: Rect) -> Vec<Spot> {
        let rows = self.rects(area).rows.into_iter();
        let spot = |(place, row): (Rect, Row)| match row {
            Row::Heading(_) => None,
            Row::Entry(index) => {
                let does = format!("{:?}", self.entries[index].action);
                let name = does.clone();
                Some(Spot { place, name, does })
            }
        };
        rows.filter_map(spot).collect()
    }

    pub fn render(&self, frame: &mut Frame<'_>, area: Rect, theme: &Theme) {
        let rects = self.rects(area);
        let block = Block::bordered()
            .title(title(&self.title, theme))
            .border_style(theme.focus());
        frame.render_widget(Clear, rects.outer);
        frame.render_widget(block.style(theme.raised()), rects.outer);
        let plain = |frame: &mut Frame<'_>, rect: Rect, text: &str, style: Style| {
            let text = clip(text, rect.width);
            frame.render_widget(Paragraph::new(text).style(style), rect);
        };
        let rule = "─".repeat(usize::from(rects.rule.width));
        plain(frame, rects.rule, &rule, theme.border());
        plain(frame, rects.keys, &format!(" {}", self.keys), theme.muted());
        if let Some((rect, text)) = &rects.more {
            plain(frame, *rect, text, theme.muted());
        }
        if self.found.is_empty() {
            let (before, after) = &self.none;
            let taken = width(before) + width(after) + 2;
            let typed = clip(&self.field.value(), rects.rule.width.saturating_sub(taken));
            let place = Rect {
                y: rects.rule.y + 1,
                ..rects.rule
            };
            plain(
                frame,
                place,
                &format!(" {before}{typed}{after}"),
                theme.muted(),
            );
        }
        for (rect, row) in &rects.rows {
            match row {
                Row::Heading(section) => {
                    let heading = self.headings.iter().find(|(s, _)| s == section);
                    let text = heading.map_or("", |(_, text)| text);
                    plain(frame, *rect, &format!(" {text}"), theme.muted());
                }
                Row::Entry(index) => {
                    let entry = &self.entries[*index];
                    let sign = entry.sign.map(|s| format!("{s} ")).unwrap_or_default();
                    let aside = match entry.aside.as_str() {
                        "" => " ".to_owned(),
                        text => format!("  {text} "),
                    };
                    let room = rect.width.saturating_sub(1 + width(&aside));
                    let mut text = clip(&format!("{sign}{}", entry.text), room);
                    let gap = room.saturating_sub(width(&text));
                    text.push_str(&" ".repeat(usize::from(gap)));
                    let chosen = self.found.get(self.selected) == Some(index);
                    draw_row(frame, *rect, &format!("{text}{aside}"), chosen, theme);
                }
            }
        }
        plain(frame, rects.field, " > ", Style::default().fg(theme.text));
        let typing = Rect {
            x: rects.field.x + 3,
            width: rects.field.width.saturating_sub(4),
            ..rects.field
        };
        if typing.height > 0 && typing.width > 0 {
            self.field.draw(frame, typing, Style::default());
        }
    }
}

/// The commands that open a window; the list has them under a heading of their own.
const OPENING: [TuiCommand; 4] = [
    TuiCommand::Settings,
    TuiCommand::Team,
    TuiCommand::Question,
    TuiCommand::Help,
];
/// What has a button in the left column or beside it. Without one the list has them near its
/// beginning, in this order: the first is what Enter would do.
const WITHOUT_COLUMN: [TuiCommand; 3] =
    [TuiCommand::Settings, TuiCommand::Help, TuiCommand::Detach];

impl App {
    pub(super) fn open_commands(&mut self, area: Rect) {
        let entries = self.entries(area);
        self.overlay = Some(Overlay::Palette(Palette::new(&self.texts, entries)));
    }

    fn possible(&self, needs: Needs) -> bool {
        match needs {
            Needs::Nothing => true,
            Needs::Pane => self.focused_pane().is_some(),
            Needs::Running => self.running_session_in_focus().is_some(),
            Needs::Question => self.questions.waiting() > 0,
        }
    }

    fn entries(&self, area: Rect) -> Vec<Entry> {
        let entry = |section, text: String, aside: String, action| Entry {
            section,
            sign: None,
            text,
            aside,
            action,
            only_found: false,
            words: String::new(),
            switch: false,
        };
        let bare = self.sidebar_area(area).is_none();
        let section_of = move |id: TuiCommand| match id {
            id if bare && WITHOUT_COLUMN.contains(&id) => Section::Weavr,
            id if OPENING.contains(&id) => Section::Open,
            _ => Section::Do,
        };
        let commands = |section| {
            let mine = COMMANDS.iter().filter(move |c| {
                section_of(c.id) == section
                    && c.id != TuiCommand::Commands
                    && (c.id != TuiCommand::Alone || self.can_be_alone())
                    && self.possible(c.needs)
            });
            mine.map(move |c| {
                let ended = c.id == TuiCommand::ClosePane && !self.possible(Needs::Running);
                let text = match ended {
                    true => "tui.menu.close_ended".to_owned(),
                    false => format!("tui.cmd.{}", c.name),
                };
                let keys = keymap::shortcut(c.id).unwrap_or_default();
                Entry {
                    words: self.words(match c.id {
                        TuiCommand::Grow(_) => "grow",
                        _ => c.name,
                    }),
                    ..entry(section, self.texts.get(&text), keys, Action::Do(c.id))
                }
            })
        };
        let mut all = self.terminal_entries();
        for index in 0..self.layout.tabs.len() {
            let label = self.tab_label(index);
            let name = label
                .split_once(' ')
                .map_or(label.as_str(), |(_, name)| name);
            let text = self.texts.fmt("tui.commands.tab", &[("name", name)]);
            all.push(Entry {
                only_found: true,
                ..entry(
                    Section::Go,
                    text,
                    self.tab_aside(index),
                    Action::GoToTab(index),
                )
            });
        }
        for (index, workspace) in self.workspaces().iter().enumerate() {
            let name = self.workspace_name(index);
            let text = self.texts.fmt("tui.commands.workspace", &[("name", &name)]);
            let action = Action::OpenWorkspace(workspace.path.clone());
            all.push(Entry {
                only_found: true,
                ..entry(Section::Go, text, String::new(), action)
            });
        }
        let mut without: Vec<Entry> = commands(Section::Weavr).collect();
        without.sort_by_key(|e| {
            WITHOUT_COLUMN
                .iter()
                .position(|c| e.action == Action::Do(*c))
        });
        all.extend(without);
        let ended = self.focused_pane().map(|pane| self.restart_items(pane));
        for item in ended.into_iter().flatten() {
            all.push(Entry {
                words: self.words(match item.action {
                    Action::Continue(_) => "continue",
                    _ => "again",
                }),
                ..entry(Section::Do, item.label, String::new(), item.action)
            });
        }
        all.extend(commands(Section::Do));
        if let Some(session) = self.running_session_in_focus() {
            let text = self.texts.get("tui.menu.paste");
            all.push(Entry {
                words: self.words("paste"),
                ..entry(Section::Do, text, String::new(), Action::Paste(session))
            });
        }
        if self.some_left() {
            let text = self.texts.get("tui.commands.continue_all");
            all.push(Entry {
                words: self.words("continue"),
                ..entry(Section::Do, text, String::new(), Action::ContinueAll)
            });
        }
        if let Some(item) = self.close_ended_item() {
            all.push(Entry {
                words: self.words("close_ended"),
                ..entry(Section::Do, item.label, String::new(), item.action)
            });
        }
        for tool in self.installed.iter().flatten() {
            let text = self
                .texts
                .fmt("tui.commands.start", &[("tool", tool.name())]);
            let action = Action::Start(What::Tool(*tool), Where::Tab);
            all.push(Entry {
                only_found: true,
                ..entry(Section::Do, text, String::new(), action)
            });
        }
        all.extend(commands(Section::Open));
        for (page, key, words) in [
            (Page::Colours, "tui.page.theme", "theme"),
            (Page::Browsers, "tui.page.browsers", "browsers"),
            (Page::Integrations, "tui.page.integrations", "integrations"),
            (Page::TeamShares, "tui.shares", "shares"),
            (Page::Asked, "tui.page.asked", "asked"),
        ] {
            let action = Action::OpenPage(page);
            all.push(Entry {
                words: self.words(words),
                ..entry(Section::Open, self.texts.get(key), String::new(), action)
            });
        }
        if let Some(text) = self.update_name() {
            all.push(Entry {
                words: self.words("update"),
                ..entry(Section::Open, text, String::new(), Action::ShowUpdates)
            });
        }
        for address in self.links_in_focus(area) {
            // Not "Open …": who types that means something of Weavr's.
            let text = self
                .texts
                .fmt("tui.commands.link", &[("address", &address)]);
            all.push(Entry {
                only_found: true,
                words: self.words("link"),
                ..entry(
                    Section::Open,
                    text,
                    String::new(),
                    Action::OpenLink(address),
                )
            });
        }
        let mouse = self.texts.get("tui.commands.mouse");
        all.push(Entry {
            only_found: true,
            words: self.words("mouse"),
            ..entry(Section::Open, mouse, String::new(), Action::MouseHelp)
        });
        let font = self.texts.get("tui.commands.font");
        all.push(Entry {
            only_found: true,
            words: self.words("font"),
            ..entry(Section::Open, font, String::new(), Action::FontHelp)
        });
        all.extend(self.setting_entries());
        all
    }

    /// The other words for what is called `name` in the catalogs, if it has any.
    fn words(&self, name: &str) -> String {
        let key = format!("tui.words.{name}");
        let words = self.texts.get(&key);
        if words == key { String::new() } else { words }
    }

    fn tab_aside(&self, index: usize) -> String {
        let number = (index + 1).to_string();
        self.texts
            .fmt("tui.commands.tab_number", &[("number", &number)])
    }

    /// Every terminal that is known, the most pressing first and the one with the keyboard last:
    /// nobody opens the list to go where they are.
    fn terminal_entries(&self) -> Vec<Entry> {
        let mut found = Vec::new();
        let here = self.terminal_in_focus().cloned();
        for place in self.terminals() {
            let sign = place.sign();
            let mut about = vec![place.name];
            let ended = place.ended.then_some("tui.stage.ended");
            let state = place.mark.map(Mark::key).or(ended);
            about.extend(state.map(|key| self.texts.get(key)));
            about.extend(place.agent);
            about.push(place.place);
            let tab = place.tab.map(|tab| self.tab_aside(tab));
            let urgency = match place.mark {
                _ if here.as_ref() == Some(&place.id) => HERE,
                Some(Mark::Waiting) => 0,
                Some(Mark::Done | Mark::Failed) => 1,
                Some(_) => 2,
                None => 3,
            };
            let entry = Entry {
                section: Section::Go,
                sign: Some(sign),
                text: about.join(" · "),
                aside: tab.unwrap_or_default(),
                action: Action::GoTo(place.id),
                only_found: false,
                words: place.alias,
                switch: false,
            };
            found.push((urgency, entry));
        }
        found.sort_by_key(|(urgency, _)| *urgency);
        let entries = found.into_iter().enumerate();
        entries
            .map(|(i, (urgency, entry))| Entry {
                only_found: urgency == HERE || i >= FIRST_TERMINALS,
                ..entry
            })
            .collect()
    }

    fn setting_entries(&self) -> Vec<Entry> {
        let set = |title: &str, value: &str, words: String, action| Entry {
            section: Section::Set,
            sign: None,
            text: format!("{}: {value}", self.texts.get(title)),
            aside: String::new(),
            action,
            only_found: false,
            words,
            switch: false,
        };
        let themes = theme::choices().map(|id| {
            let name = self.texts.get(&format!("tui.theme.{id}"));
            let ground = match id {
                "light" => self.words("light"),
                AUTO | "terminal" => String::new(),
                _ => self.words("dark"),
            };
            let words = format!("{} {ground}", self.words("theme"));
            set("tui.page.theme", &name, words, Action::SetTheme(id))
        });
        let mut all: Vec<Entry> = themes.collect();
        all.extend(LANGUAGES.iter().map(|(id, name)| {
            let words = self.words(&format!("language_{id}"));
            set("tui.page.language", name, words, Action::SetLanguage(id))
        }));
        // What choosing it does, not how it is now.
        let other = |on: bool| {
            self.texts.get(if on {
                "tui.switch.off"
            } else {
                "tui.switch.on"
            })
        };
        for (title, on, words, action) in [
            (
                "tui.messages",
                !self.settings.no_messages,
                "messages",
                Action::ToggleMessages,
            ),
            (
                "tui.sound",
                !self.settings.quiet,
                "sound",
                Action::ToggleSound,
            ),
            (
                "tui.f1",
                !self.settings.f1_to_programs,
                "f1",
                Action::ToggleF1,
            ),
        ] {
            all.push(Entry {
                switch: true,
                ..set(title, &other(on), self.words(words), action)
            });
        }
        all
    }

    /// F1 opens the command list, unless that is turned off or a full-screen program that is
    /// no agent has the keyboard: editors and file managers have their own use for it.
    pub(super) fn f1_is_ours(&self) -> bool {
        let taken = self.running_session_in_focus().is_some_and(|id| {
            let screen = self.sessions.get(&id).map(|s| s.parser.screen());
            screen.is_some_and(vt100::Screen::alternate_screen) && !self.agents.follows(id.as_str())
        });
        !self.settings.f1_to_programs && !taken
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use weavr_types::Stage;
    use weavr_types::{Layout, SessionId, workspace_key};

    use super::super::app::{Effect, Workspace};
    use super::super::view;
    use super::super::watch::Sample;
    use super::*;

    const AREA: Rect = Rect {
        x: 0,
        y: 0,
        width: 80,
        height: 24,
    };

    fn sid(c: char) -> SessionId {
        SessionId::parse(&format!("ses_{}", c.to_string().repeat(32))).unwrap()
    }

    fn sample(session: char, folder: &str, alias: &str, stage: Stage) -> Sample {
        Sample {
            session: sid(session).to_string(),
            workspace: workspace_key(folder.as_ref()),
            folder: folder.into(),
            alias: alias.into(),
            agent: "OpenCode".into(),
            stage: Some(stage),
            background: Some(Vec::new()),
        }
    }

    /// Here `api` in the first tab and the shell `dev` in the second; an agent `cart` in
    /// another workspace.
    fn app(language: &str) -> App {
        let mut app = App::new(
            "C:/code/shop-api".into(),
            Layout::new(Some(sid('a'))),
            vec![],
        );
        app.speak(Messages::for_language(language));
        app.add_session(sid('a'), "api".into(), 56, 20);
        let pane = app.layout.new_tab("2");
        app.assign(pane, sid('d'), "dev".into(), 56, 20);
        app.layout.active_tab = 0;
        app.updates.view = Some(weavr_client::UpdateView::default());
        let workspace = |path: &str| Workspace {
            path: path.into(),
            title: None,
            running: 2,
        };
        app.set_workspaces(vec![
            workspace("C:/code/shop-api"),
            workspace("C:/code/shop-web"),
        ]);
        app.agents.observe(vec![
            sample('a', "C:/code/shop-api", "api", Stage::Tool),
            sample('c', "C:/code/shop-web", "cart", Stage::Waiting),
        ]);
        app
    }

    fn palette(app: &App) -> &Palette {
        match &app.overlay {
            Some(Overlay::Palette(palette)) => palette,
            other => panic!("no command list: {other:?}"),
        }
    }

    fn found(app: &App) -> Vec<&str> {
        let palette = palette(app);
        let texts = palette
            .found
            .iter()
            .map(|i| palette.entries[*i].text.as_str());
        texts.collect()
    }

    fn rows(app: &App, (cols, rows): (u16, u16)) -> Vec<String> {
        let mut terminal = Terminal::new(TestBackend::new(cols, rows)).unwrap();
        terminal.draw(|f| view::render(app, f)).unwrap();
        let cells = terminal.backend().buffer().content().to_vec();
        let row = |r: &[ratatui::buffer::Cell]| r.iter().map(|c| c.symbol()).collect();
        cells.chunks(usize::from(cols)).map(row).collect()
    }

    #[test]
    fn space_after_the_prefix_f1_and_both_buttons_open_it() {
        for key in [&b"\x02 "[..], b"\x1bOP", b"\x1b[11~"] {
            let mut app = app("en");
            assert!(app.on_keys(key, AREA).is_empty());
            palette(&app);
        }
        for (x, y) in [(2, 0), (45, 23)] {
            let mut app = app("en");
            let press = format!("\x1b[<0;{};{}M", x + 1, y + 1);
            app.on_keys(press.as_bytes(), AREA);
            palette(&app);
        }
    }

    #[test]
    fn it_looks_as_designed_before_anything_is_typed() {
        let mut app = app("en");
        app.on_keys(b"\x02 ", AREA);
        let shown = rows(&app, (80, 24));
        let text = shown.join("\n");
        assert!(shown[2].contains("┌ Commands ─"), "{text}");
        assert!(shown[3].contains("│ > "), "{text}");
        assert!(shown[5].contains("│ Go to  "), "{text}");
        assert!(
            shown[6].contains("│›! cart · waiting for you · OpenCode · shop-web"),
            "{text}"
        );
        assert!(shown[7].contains("│ · dev · shop-api "), "{text}");
        assert!(shown[7].contains("tab 2 │"), "{text}");
        assert!(
            shown[8].contains("│ Do  "),
            "where one is already is only found by name: {text}"
        );
        assert!(shown[9].contains("New terminal…") && shown[9].contains("Ctrl+B C │"));
        assert!(shown[10].contains("Split side by side") && shown[10].contains("Ctrl+B % │"));
        assert!(
            shown[17].contains("↓ ") && shown[17].contains(" more"),
            "{text}"
        );
        assert!(shown[18].contains("Enter do it"), "{text}");
        assert!(shown[19].contains('└'), "18 rows: {text}");
    }

    #[test]
    fn every_entry_has_its_texts_and_is_found_by_its_first_word() {
        for (language, _) in LANGUAGES {
            let mut app = app(language);
            app.on_keys(b"\x02 ", AREA);
            let entries = palette(&app).entries.clone();
            for (index, entry) in entries.iter().enumerate() {
                let all = format!("{} {}", entry.text, entry.aside);
                assert!(
                    !all.contains("tui.") && !all.contains('{'),
                    "{language}: {all}"
                );
                let first = entry.text.split([' ', ':']).next().unwrap();
                app.on_keys(first.as_bytes(), AREA);
                assert!(palette(&app).found.contains(&index), "{language}: {first}");
                app.on_keys(b"\x1b[F", AREA);
                app.on_keys(&vec![0x7f; first.len()], AREA);
                assert!(palette(&app).field.is_empty());
            }
        }
    }

    /// Words people type before they know what a thing is called here, and what they mean. The
    /// first entry must be it: Enter does that.
    #[test]
    fn everyday_words_lead_to_what_they_mean() {
        let english = [
            ("theme", "Colours"),
            ("color", "Colours"),
            ("colours", "Colours"),
            ("dark", "Colours: Weavr"),
            ("update", "Look for a new version…"),
            ("upgrade", "Look for a new version…"),
            ("version", "Look for a new version…"),
            ("ask", "Team shares"),
            ("clear", "New tab with a shell"),
            ("quit", "Leave Weavr (everything keeps running)"),
            ("exit", "Leave Weavr (everything keeps running)"),
            ("close", "Close the pane (its terminal keeps running)"),
            ("kill", "End the program in this terminal…"),
            ("terminate", "End the program in this terminal…"),
            ("resize", "Move the border to the left"),
            ("restart", "New terminal…"),
            ("window", "New terminal…"),
            ("open", "New terminal…"),
            ("list", "Workspaces"),
            ("search", "Find in this terminal…"),
            ("link", "Mouse: click, copy, scroll"),
            ("copy", "Mouse: click, copy, scroll"),
            ("paste", "Paste"),
            ("login", "Team"),
            ("invite", "Team"),
            ("notifications", "Messages on screen: switch off"),
            ("mute", "Sound: switch off"),
            ("project", "New workspace…"),
            ("folder", "New workspace…"),
            ("rename", "Rename this terminal…"),
            ("phone", "Remote access"),
            ("shortcuts", "Help: all keys"),
            ("command", "Help: all keys"),
            ("options", "Settings"),
            ("zoom", "Hide or show the left column"),
            ("font", "Text and its size: your terminal decides"),
        ];
        let turkish = [
            ("tema", "Renkler"),
            ("renk", "Renkler"),
            ("koyu", "Renkler: Weavr"),
            ("güncelle", "Yeni sürüm ara…"),
            ("sürüm", "Yeni sürüm ara…"),
            ("sor", "Ekip paylaşımları"),
            ("temizle", "Kabukla yeni sekme"),
            ("çık", "Weavr'dan çık (her şey çalışmaya devam eder)"),
            ("kapat", "Paneli kapat (terminali çalışmaya devam eder)"),
            ("durdur", "Bu terminaldeki programı bitir…"),
            ("sonlandır", "Bu terminaldeki programı bitir…"),
            ("boyut", "Kenarı sola taşı"),
            ("pencere", "Yeni terminal…"),
            ("aç", "Yeni terminal…"),
            ("liste", "Çalışma alanları"),
            ("ara", "Bu terminalde bul…"),
            ("bağlantı", "Fare: tıkla, kopyala, kaydır"),
            ("kopyala", "Fare: tıkla, kopyala, kaydır"),
            ("yapıştır", "Yapıştır"),
            ("giriş", "Ekip"),
            ("davet", "Ekip"),
            ("bildirim", "Ekrandaki mesajlar: kapat"),
            ("sessiz", "Ses: kapat"),
            ("proje", "Yeni çalışma alanı…"),
            ("klasör", "Yeni çalışma alanı…"),
            ("ad", "Bu terminali yeniden adlandır…"),
            ("telefon", "Uzaktan erişim"),
            ("kısayol", "Yardım: bütün tuşlar"),
            ("komut", "Yardım: bütün tuşlar"),
            ("seçenek", "Ayarlar"),
            ("büyüt", "Sol sütunu gizle ya da göster"),
            ("yazı tipi", "Yazı ve boyutu: terminalin belirler"),
        ];
        let mut wrong = Vec::new();
        for (language, words) in [("en", &english[..]), ("tr", &turkish[..])] {
            for (word, wanted) in words {
                let mut app = app(language);
                app.on_keys(format!("\x02 {word}").as_bytes(), AREA);
                let first = found(&app).first().map(|f| (*f).to_owned());
                if first.as_deref() != Some(*wanted) {
                    wrong.push(format!("{word}: {first:?}, not {wanted}"));
                }
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    #[test]
    fn a_switch_is_never_the_first_of_several() {
        let mut app = app("en");
        for word in ["open", "list", "key", "command"] {
            app.on_keys(format!("\x02 {word}").as_bytes(), AREA);
            assert!(!found(&app)[0].starts_with("F1 "), "{word}");
            app.overlay = None;
        }
        app.on_keys(b"\x02 f1", AREA);
        assert_eq!(found(&app)[0], "F1 opens the command list: switch off");
    }

    #[test]
    fn without_a_left_column_the_list_begins_with_what_it_would_have() {
        let mut app = app("en");
        app.on_keys(b"\x02 ", Rect { width: 58, ..AREA });
        let shown = rows(&app, (58, 24));
        let at = |text: &str| shown.iter().position(|r| r.contains(text));
        let (settings, leave) = (at("Settings  "), at("Leave Weavr"));
        let split = at("New terminal…");
        assert!(at("dev · shop-api") < settings, "{shown:#?}");
        assert!(settings.is_some() && settings < split, "{shown:#?}");
        assert!(leave.is_some() && leave < split, "{shown:#?}");
    }

    #[test]
    fn a_tool_on_this_computer_is_started_by_its_name() {
        let mut app = app("en");
        let tool = What::Tool(weavr_types::Provider::Antigravity);
        app.installed = Some(vec![weavr_types::Provider::Antigravity]);
        app.on_keys(b"\x02 new terminal: anti", AREA);
        let effects = app.on_keys(b"\r", AREA);
        let starts = |e: &Effect| matches!(e, Effect::Start { what, .. } if *what == tool);
        assert!(effects.iter().any(starts), "{effects:?}");
    }

    #[test]
    fn turkish_letters_are_found_without_them() {
        let mut app = app("tr");
        for typed in ["paylas", "PAYLAŞ", "payla"] {
            app.on_keys(b"\x02 ", AREA);
            app.on_keys(typed.as_bytes(), AREA);
            assert_eq!(found(&app)[0], "Bu terminali paylaş…", "{typed}");
            app.overlay = None;
        }
        assert_eq!(fold("IĞDIR İzmir"), "igdir izmir");
    }

    #[test]
    fn the_better_match_comes_first_and_every_word_counts() {
        assert_eq!(rank("close the tab", "", "close the"), Some(0));
        assert_eq!(rank("rename the tab", "", "tab ren"), Some(3));
        assert_eq!(rank("leave weavr", "quit exit", "ex"), Some(4));
        assert_eq!(rank("leave weavr", "quit exit", "weavr quit"), Some(1));
        assert_eq!(rank("workspaces", "", "works"), Some(2));
        assert_eq!(rank("workspaces", "", "space"), Some(5));
        assert_eq!(rank("split side", "", "spd"), None, "scattered letters");
        assert_eq!(rank("split side", "", "split x"), None);
        let mut app = app("en");
        app.on_keys(b"\x02 cart", AREA);
        assert_eq!(
            found(&app)[0],
            "cart · waiting for you · OpenCode · shop-web"
        );
        app.on_keys(b" web", AREA);
        assert_eq!(found(&app).len(), 1);
    }

    /// What people typed when they saw it for the first time.
    #[test]
    fn the_words_people_use_lead_to_what_they_mean() {
        let action = |language: &str, typed: &str| {
            let mut app = app(language);
            app.on_keys(b"\x02 ", AREA);
            app.on_keys(typed.as_bytes(), AREA);
            let palette = palette(&app);
            let first = palette.found.first();
            first.map(|i| palette.entries[*i].action.clone())
        };
        let leave = Action::Do(TuiCommand::Detach);
        let end = Action::Do(TuiCommand::TerminatePane);
        let folder = Action::Do(TuiCommand::NewWorkspace);
        let find = Action::Do(TuiCommand::Find);
        let paste = Action::Paste(sid('a'));
        for (language, typed, wanted) in [
            ("en", "quit", &leave),
            ("en", "exit", &leave),
            ("en", "kill", &end),
            ("en", "stop", &end),
            ("en", "paste", &paste),
            ("en", "clipboard", &paste),
            ("en", "copy", &Action::MouseHelp),
            ("en", "folder", &folder),
            ("en", "project", &folder),
            ("en", "search", &find),
            ("en", "dark", &Action::SetTheme("weavr")),
            ("en", "turkish", &Action::SetLanguage("tr")),
            ("tr", "çıkış", &leave),
            ("tr", "quit", &leave),
            ("tr", "bitir", &end),
            ("tr", "durdur", &end),
            ("tr", "yapıştır", &paste),
            ("tr", "yapistir", &paste),
            ("tr", "kopyala", &Action::MouseHelp),
            ("tr", "klasör", &folder),
            ("tr", "bul", &find),
            ("tr", "koyu", &Action::SetTheme("weavr")),
            ("tr", "ingilizce", &Action::SetLanguage("en")),
        ] {
            assert_eq!(
                action(language, typed).as_ref(),
                Some(wanted),
                "{language}: {typed}"
            );
        }
        // There is no such thing here, and nothing else is offered for it.
        for typed in ["zebra", "xterm"] {
            assert_eq!(action("en", typed), None, "{typed}");
        }
        // Words nobody sees are not on the screen.
        let mut app = app("en");
        app.on_keys(b"\x02 quit", AREA);
        let text = rows(&app, (80, 24)).join("\n");
        assert!(
            text.contains("Leave Weavr") && !text.contains("exit"),
            "{text}"
        );
    }

    #[test]
    fn copy_leads_to_the_page_about_the_mouse() {
        let mut app = app("en");
        app.on_keys(b"\x02 copy\r", AREA);
        let text = rows(&app, (80, 24)).join("\n");
        assert!(
            app.help && text.contains("Drag in a pane to copy"),
            "{text}"
        );
    }

    /// Whatever it offers, the decision itself is made in a window of its own.
    #[test]
    fn nothing_in_it_decides_anything_that_cannot_be_taken_back() {
        let mut app = app("en");
        app.team.account = Some(("deniz".into(), "acc".into()));
        app.on_keys(b"\x02 ", AREA);
        for entry in &palette(&app).entries {
            let harmless = matches!(
                entry.action,
                Action::Do(_)
                    | Action::GoTo(_)
                    | Action::GoToTab(_)
                    | Action::OpenWorkspace(_)
                    | Action::OpenPage(
                        Page::Browsers
                            | Page::Integrations
                            | Page::TeamShares
                            | Page::Asked
                            | Page::Colours
                    )
                    | Action::SetTheme(_)
                    | Action::SetLanguage(_)
                    | Action::ToggleSound
                    | Action::ToggleMessages
                    | Action::ToggleF1
                    | Action::Paste(_)
                    | Action::MouseHelp
                    | Action::FontHelp
                    | Action::ShowUpdates
            );
            assert!(harmless, "{entry:?}");
        }
        // Ending a program asks, and starts on the harmless answer.
        app.on_keys(b"terminate\r", AREA);
        let Some(Overlay::Panel(panel)) = &app.overlay else {
            panic!("asks first: {:?}", app.overlay)
        };
        assert_eq!(panel.items[panel.selected].action, Action::Dismiss);
    }

    #[test]
    fn no_key_reaches_a_program_while_it_is_open() {
        let mut app = app("en");
        app.on_keys(b"\x02 ", AREA);
        for keys in ["ls", "\x1b[A", "\t", "\x02x", "\x1bOP", "\x1b[<0;2;22M"] {
            let effects = app.on_keys(keys.as_bytes(), AREA);
            assert!(effects.is_empty(), "{keys:?}: {effects:?}");
        }
    }

    #[test]
    fn escape_clears_the_field_and_then_closes() {
        let mut app = app("en");
        app.on_keys(b"\x02 xyzxyz", AREA);
        assert!(found(&app).is_empty());
        let text = rows(&app, (80, 24)).join("\n");
        assert!(
            text.contains("Nothing is called \"xyzxyz\". Esc clears the field."),
            "{text}"
        );
        assert!(app.on_keys(b"\r", AREA).is_empty());
        app.on_keys(b"\x1b", AREA);
        app.on_idle(AREA);
        assert!(!found(&app).is_empty(), "all of it is back");
        app.on_keys(b"\x1b", AREA);
        app.on_idle(AREA);
        assert!(app.overlay.is_none());
    }

    #[test]
    fn a_choice_goes_there_or_says_that_it_is_gone() {
        let mut app = app("en");
        app.on_keys(b"\x02 dev", AREA);
        app.on_keys(b"\r", AREA);
        assert_eq!((app.layout.active_tab, app.overlay.is_none()), (1, true));
        // An agent elsewhere brings its workspace along.
        let effects = app.on_keys(b"\x02 cart\r", AREA);
        let path = "C:/code/shop-web".into();
        assert_eq!(effects, [Effect::OpenWorkspace { path }]);
        app.going_to = None;
        // It ended while the list was open: its pane still shows its last words.
        app.layout.active_tab = 0;
        app.on_keys(b"\x02 dev", AREA);
        app.on_ended(&sid('d'), Some(0));
        app.on_keys(b"\r", AREA);
        assert_eq!(app.layout.active_tab, 1);
        // Its pane was closed, too.
        app.layout.active_tab = 0;
        app.on_keys(b"\x02 dev", AREA);
        app.layout.tabs.truncate(1);
        assert!(app.on_keys(b"\r", AREA).is_empty());
        assert_eq!(app.layout.active_tab, 0, "nothing else happens");
        assert!(rows(&app, (80, 24))[23].contains("It is no longer there"));
    }

    #[test]
    fn a_click_chooses_and_the_wheel_reaches_the_end() {
        let mut app = app("en");
        app.on_keys(b"\x02 ", AREA);
        app.on_keys(b"\x1b[<0;30;8M", AREA);
        assert_eq!(
            (app.focused_pane(), app.overlay.is_none()),
            (app.layout.active().map(|t| t.focus), true)
        );
        app.on_keys(b"\x02 ", AREA);
        for _ in 0..80 {
            app.on_keys(b"\x1b[<65;30;10M", AREA);
        }
        let palette = palette(&app);
        assert_eq!(palette.selected, palette.found.len() - 1);
        let text = rows(&app, (80, 24)).join("\n");
        assert!(text.contains("›F1 opens the command list"), "{text}");
        assert!(text.contains("↑ "), "{text}");
        app.on_keys(b"\x1b[<0;2;22M", AREA);
        assert!(app.overlay.is_none(), "a click beside it only closes it");
    }

    /// Decision 1 of the design: with an off switch, and never against an editor.
    #[test]
    fn f1_goes_to_the_program_that_needs_it() {
        let f1 = |app: &mut App| app.on_keys(b"\x1bOP", AREA);
        let typed = |session, bytes: &[u8]| {
            let bytes = bytes.to_vec();
            [Effect::Input {
                session: sid(session),
                bytes,
            }]
        };
        let mut app = app("en");
        // An agent keeps it for the list even with the whole screen.
        app.on_output(&sid('a'), b"\x1b[?1049h");
        assert!(f1(&mut app).is_empty() && app.overlay.is_some());
        app.overlay = None;
        app.layout.active_tab = 1;
        app.on_output(&sid('d'), b"\x1b[?1049h");
        assert_eq!(f1(&mut app), typed('d', b"\x1bOP"));
        assert!(
            rows(&app, (120, 35))[34].contains("Space [Commands]"),
            "says the way there is"
        );
        app.on_output(&sid('d'), b"\x1b[?1049l");
        assert!(rows(&app, (120, 35))[34].contains("F1 [Commands]"));
        assert_eq!(app.on_keys(b"\x02\x1bOP", AREA), typed('d', b"\x1bOP"));
        assert_eq!(app.on_keys(b"\x02\x1b[11~", AREA), typed('d', b"\x1b[11~"));
        app.act(Action::ToggleF1, AREA, &mut Vec::new());
        assert_eq!(f1(&mut app), typed('d', b"\x1bOP"));
    }

    #[test]
    fn nothing_is_drawn_or_clicked_outside_a_small_window() {
        let mut app = app("tr");
        app.on_keys(b"\x02 ", AREA);
        for width in [1, 4, 20, 40, 71, 80, 120] {
            for height in 3..30 {
                let area = Rect::new(0, 0, width, height);
                let _ = rows(&app, (width, height));
                let rects = palette(&app).rects(area);
                for (rect, _) in &rects.rows {
                    assert!(rect.height == 0 || rect.bottom() < rects.outer.bottom());
                }
            }
        }
    }
}
