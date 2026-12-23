//! What is shown where no program is: the card of the first run, what an empty workspace or pane
//! offers.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::widgets::{Block, Clear, Paragraph};
use weavr_types::{PaneId, SessionId};

use super::app::{App, Effect};
use super::hits::{clip, contains, width};
use super::keymap::shortcut;
use super::keys::{MouseButton, TuiCommand};
use super::launch::{What, Where};
use super::overlay::{Action, title, wrap};

const CARD: (u16, u16) = (56, 10);
/// Smaller than this the panes are left alone.
const ROOM: (u16, u16) = (58, 14);
/// Whoever ends this many lines in the terminal has seen the card.
const ENTERS: u8 = 3;
/// Terminals without a tab that an empty screen lists.
const TERMINALS: usize = 5;
/// Each offer has a number key.
const NUMBERS: usize = 9;

/// The card of the first run, while it is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Welcome {
    enters: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Button {
    New,
    Commands,
    Workspace,
    GotIt,
}

struct Card {
    outer: Rect,
    texts: Vec<(Rect, String)>,
    buttons: Vec<(Rect, String, Button)>,
}

/// What a row of an empty screen starts or shows.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Offer {
    Start(What),
    Show(SessionId),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Part {
    Blank,
    Heading,
    /// An offer by its place in the list.
    Offer(usize),
    Terminals,
    Press,
    More,
}

impl App {
    /// The first time on this computer: the card says what this is.
    pub fn greet(&mut self) {
        if !self.settings.welcomed {
            self.welcome = Some(Welcome { enters: 0 });
        }
    }

    /// The card has been seen and does not come again.
    pub(super) fn welcomed(&mut self, effects: &mut Vec<Effect>) {
        if self.welcome.take().is_some() {
            self.settings.welcomed = true;
            effects.push(Effect::Welcomed);
        }
    }

    /// The person typed into the terminal behind the card.
    pub(super) fn typed_behind_welcome(&mut self, bytes: &[u8], effects: &mut Vec<Effect>) {
        let Some(open) = &mut self.welcome else {
            return;
        };
        let ends = bytes.iter().filter(|b| **b == b'\r').count();
        open.enters = open
            .enters
            .saturating_add(u8::try_from(ends).unwrap_or(u8::MAX));
        if open.enters >= ENTERS {
            self.welcomed(effects);
        }
    }

    pub(super) fn welcome_rect(&self, area: Rect) -> Option<Rect> {
        self.welcome_card(area).map(|card| card.outer)
    }

    fn welcome_card(&self, area: Rect) -> Option<Card> {
        let panes = self.panes(area);
        let small = panes.width < ROOM.0 || panes.height < ROOM.1;
        if self.welcome.is_none() || small || self.card(area).is_some() {
            return None;
        }
        self.layout.active()?;
        // At the bottom, as a fresh shell writes at the top.
        let outer = Rect::new(
            panes.right() - CARD.0 - 1,
            panes.bottom() - CARD.1 - 1,
            CARD.0,
            CARD.1,
        );
        let row = |y: u16| Rect::new(outer.x + 2, outer.y + 1 + y, outer.width - 4, 1);
        let room = outer.width - 4;
        let mut texts: Vec<(Rect, String)> = wrap(&self.texts.get("tui.welcome.about"), room)
            .into_iter()
            .take(2)
            .enumerate()
            .map(|(i, line)| (row(u16::from(i > 0)), line))
            .collect();
        // Its button is in the left column. Without one there is the list behind `≡`, and a key.
        let narrow = self.sidebar_area(area).is_none();
        let list = "≡".to_owned();
        let project = match narrow {
            true => (&list, shortcut(TuiCommand::NewWorkspace)),
            false => (&self.labels.new_workspace, None),
        };
        let ways = [
            (
                "tui.welcome.agent",
                &self.labels.new_tab,
                shortcut(TuiCommand::NewTerminal),
                Button::New,
            ),
            (
                "tui.welcome.commands",
                &self.labels.commands,
                shortcut(TuiCommand::Commands),
                Button::Commands,
            ),
            (
                "tui.welcome.project",
                project.0,
                project.1,
                Button::Workspace,
            ),
        ];
        let longest = ways.iter().map(|(text, ..)| width(&self.texts.get(text)));
        let column = longest.max().unwrap_or(0) + 3;
        let mut buttons = Vec::new();
        for (y, (text, label, key, button)) in (3..).zip(ways) {
            let row = row(y);
            texts.push((row, self.texts.get(text)));
            let rect = Rect::new(row.x + column, row.y, width(label), 1);
            buttons.push((rect, label.clone(), button));
            if let Some(key) = key {
                let long = width(&key);
                texts.push((Rect::new(row.right() - long, row.y, long, 1), key));
            }
        }
        let last = row(7);
        let label = self.texts.get("tui.welcome.got_it");
        let long = width(&label);
        let rect = Rect::new(last.right() - long, last.y, long, 1);
        buttons.push((rect, label, Button::GotIt));
        Some(Card {
            outer,
            texts,
            buttons,
        })
    }

    pub(super) fn render_welcome(&self, frame: &mut Frame<'_>, area: Rect) {
        let Some(card) = self.welcome_card(area) else {
            return;
        };
        let theme = &self.theme;
        let block = Block::bordered()
            .title(title(&self.texts.get("tui.welcome.title"), theme))
            .border_style(theme.border());
        frame.render_widget(Clear, card.outer);
        frame.render_widget(block.style(theme.raised()), card.outer);
        for (rect, text) in card.texts {
            frame.render_widget(Paragraph::new(text), rect);
        }
        for (rect, label, _) in card.buttons {
            frame.render_widget(Paragraph::new(label).style(theme.accent()), rect);
        }
    }

    /// Whether a press at (`col`, `row`) is on the card, which then takes it.
    pub(super) fn press_on_welcome(
        &mut self,
        button: MouseButton,
        area: Rect,
        (col, row): (u16, u16),
        effects: &mut Vec<Effect>,
    ) -> bool {
        let Some(card) = self.welcome_card(area) else {
            return false;
        };
        if !contains(card.outer, col, row) {
            return false;
        }
        let hit = card.buttons.iter().find(|b| contains(b.0, col, row));
        let Some((_, _, chosen)) = hit.filter(|_| button == MouseButton::Left) else {
            return true;
        };
        self.welcomed(effects);
        match chosen {
            Button::New => self.open_launcher(Where::Right, area, effects),
            Button::Commands => self.open_commands(area),
            Button::Workspace => self.act(Action::NewWorkspace, area, effects),
            Button::GotIt => {}
        }
        true
    }

    // --- where nothing runs ---

    /// The shell, the tools on this computer, then what runs without a tab. Until the tools
    /// have been looked for there is only the shell, so that no number changes its meaning.
    fn offers(&self) -> Vec<(Offer, String)> {
        let shell = (
            Offer::Start(What::Shell),
            self.texts.get("tui.launch.shell"),
        );
        let Some(tools) = &self.installed else {
            return vec![shell];
        };
        let tools = tools
            .iter()
            .map(|t| (Offer::Start(What::Tool(*t)), t.name().to_owned()));
        let mut offers: Vec<_> = std::iter::once(shell).chain(tools).collect();
        let hidden = self.hidden_sessions().into_iter().take(TERMINALS);
        offers.extend(hidden.map(|id| {
            let name = self.alias_of(&id).unwrap_or_default().to_owned();
            (Offer::Show(id), name)
        }));
        offers.truncate(NUMBERS);
        offers
    }

    /// The rows of an empty screen in `room`: in the middle of a workspace without tabs, at the
    /// top of an empty `pane`. What only explains gives way first, the shell never.
    fn empty_rows(&self, room: Rect, pane: bool) -> Vec<(Rect, String, Part)> {
        let offers = self.offers();
        let running = offers.iter().filter(|(o, _)| matches!(o, Offer::Show(_)));
        let running = running.count();
        let first = offers.len() - running;
        let mut parts = vec![Part::Heading, Part::Blank];
        parts.extend((0..first).map(Part::Offer));
        if running > 0 {
            parts.extend([Part::Blank, Part::Terminals, Part::Blank]);
            parts.extend((first..offers.len()).map(Part::Offer));
        }
        parts.extend([Part::Blank, Part::Press, Part::Blank, Part::More]);
        let high = usize::from(room.height);
        for less in [
            Part::Blank,
            Part::More,
            Part::Press,
            Part::Terminals,
            Part::Heading,
        ] {
            if parts.len() > high {
                parts.retain(|p| *p != less);
            }
        }
        parts.truncate(high);
        let name = self.workspace_name(self.open_workspace());
        let place = [("workspace", name.as_str())];
        let words = |part: Part| match part {
            Part::Blank => String::new(),
            Part::Heading if pane => self.texts.get("tui.empty.pane"),
            Part::Heading => self.texts.fmt("tui.empty.workspace", &place),
            Part::Offer(index) => format!("  {}  {}", index + 1, offers[index].1),
            Part::Terminals if running == 1 => self.texts.get("tui.empty.terminal"),
            Part::Terminals => {
                let count = running.to_string();
                self.texts.fmt("tui.empty.terminals", &[("count", &count)])
            }
            Part::Press => self.texts.get("tui.empty.press"),
            Part::More => self.texts.get("tui.empty.more"),
        };
        let rows: Vec<(String, Part)> = parts.into_iter().map(|p| (words(p), p)).collect();
        let wide = rows.iter().map(|(text, _)| width(text)).max().unwrap_or(0);
        let wide = wide.min(room.width);
        let taken = u16::try_from(rows.len()).unwrap_or(u16::MAX);
        let (x, y) = match pane {
            true => (room.x, room.y),
            false => (
                room.x + (room.width - wide) / 2,
                room.y + (room.height - taken) / 3,
            ),
        };
        let place = (y..).zip(rows);
        place
            .map(|(y, (text, part))| (Rect::new(x, y, wide, 1), clip(&text, wide), part))
            .collect()
    }

    pub(super) fn render_empty(&self, frame: &mut Frame<'_>, room: Rect, pane: bool) {
        for (rect, text, part) in self.empty_rows(room, pane) {
            let style = match part {
                Part::Offer(_) => Style::default().add_modifier(Modifier::BOLD),
                Part::Heading => Style::default(),
                _ => self.theme.muted(),
            };
            frame.render_widget(Paragraph::new(text).style(style), rect);
        }
    }

    /// A press where nothing runs: on one of the offers it takes that.
    pub(super) fn press_on_empty(
        &mut self,
        room: Rect,
        pane: Option<PaneId>,
        (col, row): (u16, u16),
        effects: &mut Vec<Effect>,
    ) {
        let rows = self.empty_rows(room, pane.is_some());
        let hit = rows.iter().find(|(r, ..)| contains(*r, col, row));
        if let Some((_, _, Part::Offer(index))) = hit {
            self.take_offer(*index, pane, effects);
        }
    }

    /// Typed where nothing runs: a number takes that offer, Enter the shell.
    pub(super) fn typed_on_empty(&mut self, bytes: &[u8], effects: &mut Vec<Effect>) {
        let index = match bytes {
            [digit @ b'1'..=b'9'] => usize::from(digit - b'1'),
            _ if bytes.contains(&b'\r') => 0,
            _ => return,
        };
        self.take_offer(index, self.focused_pane(), effects);
    }

    fn take_offer(&mut self, index: usize, pane: Option<PaneId>, effects: &mut Vec<Effect>) {
        let offer = self.offers().into_iter().nth(index);
        match (offer, pane) {
            (Some((Offer::Start(what), _)), Some(pane)) => {
                effects.push(Effect::Start { pane, what });
            }
            (Some((Offer::Start(what), _)), None) => self.start(what, Where::Tab, effects),
            (Some((Offer::Show(id), _)), Some(pane)) => self.show_in(pane, id, effects),
            (Some((Offer::Show(id), _)), None) => self.bring_back(id, effects),
            (None, _) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use weavr_types::{Layout, Provider, SplitDir};

    use super::super::keys::{MouseEvent, MouseKind};
    use super::super::overlay::Overlay;
    use super::*;
    use crate::messages::{LANGUAGES, Messages};

    fn sid(c: char) -> SessionId {
        SessionId::parse(&format!("ses_{}", c.to_string().repeat(32))).unwrap()
    }

    const SMALL: (u16, u16) = (80, 24);

    fn whole((width, height): (u16, u16)) -> Rect {
        Rect::new(0, 0, width, height)
    }

    /// One terminal, `api`, the first time on this computer.
    fn fresh(language: &str) -> App {
        let layout = Layout::new(Some(sid('a')));
        let mut app = App::new("C:/code/shop-api".into(), layout, Vec::new());
        app.speak(Messages::for_language(language));
        app.add_session(sid('a'), "api".into(), 56, 20);
        app.set_workspaces(Vec::new());
        app.installed = Some(vec![Provider::OpenCode, Provider::Antigravity]);
        app.greet();
        app
    }

    /// No tab, and `dev` still runs.
    fn empty(language: &str) -> App {
        let mut app = fresh(language);
        app.welcome = None;
        let pane = app.focused_pane().unwrap();
        app.on_keys(b"\x02x", whole(SMALL));
        assert!(app.layout.active().is_none(), "{pane:?} was the only one");
        app
    }

    fn rows(app: &App, size: (u16, u16)) -> Vec<String> {
        let mut terminal = Terminal::new(TestBackend::new(size.0, size.1)).unwrap();
        terminal
            .draw(|f| super::super::view::render(app, f))
            .unwrap();
        let buffer = terminal.backend().buffer().clone();
        let row = |y| (0..size.0).map(|x| buffer[(x, y)].symbol()).collect();
        (0..size.1).map(row).collect()
    }

    fn click(app: &mut App, size: (u16, u16), text: &str) -> Vec<Effect> {
        let rows = rows(app, size);
        let found = rows.iter().rposition(|l| l.contains(text));
        let row = found.unwrap_or_else(|| panic!("no {text:?} in {rows:#?}"));
        let col = rows[row][..rows[row].rfind(text).unwrap()].chars().count();
        let event = MouseEvent {
            kind: MouseKind::Press(MouseButton::Left),
            col: u16::try_from(col).unwrap() + 1,
            row: u16::try_from(row).unwrap(),
            mods: 0,
        };
        app.on_mouse(event, whole(size))
    }

    fn typed(bytes: &[u8]) -> Effect {
        Effect::Input {
            session: sid('a'),
            bytes: bytes.to_vec(),
        }
    }

    #[test]
    fn the_card_of_the_first_run_leaves_the_keyboard_to_the_shell() {
        let mut app = fresh("en");
        let shown = |app: &App| rows(app, SMALL).concat().contains("┌ Welcome to Weavr ─");
        assert!(shown(&app));
        assert_eq!(app.on_keys(b"dir", whole(SMALL)), [typed(b"dir")]);
        assert_eq!(app.on_keys(b"\r", whole(SMALL)), [typed(b"\r")]);
        assert_eq!(app.on_keys(b"\r", whole(SMALL)), [typed(b"\r")]);
        assert!(shown(&app));
        let third = app.on_keys(b"\r", whole(SMALL));
        assert_eq!(third, [Effect::Welcomed, typed(b"\r")]);
        assert!(!shown(&app) && app.settings.welcomed);
        app.greet();
        assert!(!shown(&app), "never again");
    }

    #[test]
    fn it_goes_with_any_command_and_with_each_of_its_buttons() {
        let mut app = fresh("en");
        let effects = app.on_keys(b"\x02w", whole(SMALL));
        assert!(effects.contains(&Effect::Welcomed) && app.welcome.is_none());
        type Opened = fn(&App) -> bool;
        let cases: [(&str, Opened); 4] = [
            ("[Got it]", |a| a.overlay.is_none()),
            ("[Commands]  Ctrl", |a| {
                matches!(a.overlay, Some(Overlay::Palette(_)))
            }),
            ("[+ New]", |a| {
                matches!(a.overlay, Some(Overlay::Launcher(_)))
            }),
            ("[+ Workspace]", |a| {
                matches!(a.overlay, Some(Overlay::Input(_)))
            }),
        ];
        for (button, opened) in cases {
            let mut app = fresh("en");
            let effects = click(&mut app, SMALL, button);
            assert!(effects.contains(&Effect::Welcomed), "{button}");
            assert!(app.welcome.is_none() && opened(&app), "{button}");
        }
        // A click on its text does nothing, and reaches nothing behind it.
        let mut app = fresh("en");
        assert_eq!(click(&mut app, SMALL, "normal terminal"), []);
        assert!(app.welcome.is_some() && app.selection.is_none());
    }

    #[test]
    fn the_card_names_only_what_is_on_the_screen() {
        let mut app = fresh("en");
        let shown = rows(&app, (60, 20)).concat();
        assert!(!shown.contains("[+ Workspace]"), "{shown}");
        assert!(shown.contains("Open another project       ≡"), "{shown}");
        assert!(shown.contains("Ctrl+B N"), "{shown}");
        let hidden = |app: &App| !rows(app, SMALL).concat().contains("[+ Workspace]");
        assert!(!hidden(&app));
        app.settings.no_column = true;
        assert!(hidden(&app));
    }

    #[test]
    fn the_card_is_whole_in_both_languages_and_absent_where_it_has_no_room() {
        for (language, _) in LANGUAGES {
            let app = fresh(language);
            for size in [SMALL, (120, 35), (60, 20)] {
                let card = app.welcome_card(whole(size)).unwrap();
                let inner = card.outer.right() - 1;
                let mut parts = card.texts.clone();
                parts.extend(card.buttons.into_iter().map(|(r, t, _)| (r, t)));
                for (i, (rect, text)) in parts.iter().enumerate() {
                    assert!(rect.x + width(text) < inner + 1, "{language}: {text}");
                    let screen = rows(&app, size);
                    let row = &screen[usize::from(rect.y)];
                    let from: String = row.chars().skip(usize::from(rect.x)).collect();
                    assert!(from.starts_with(text.as_str()), "{language}: {text}: {row}");
                    for (other, words) in &parts[..i] {
                        let apart = other.y != rect.y
                            || other.x + width(words) <= rect.x
                            || rect.x + width(text) <= other.x;
                        assert!(apart, "{language}: {text} and {words}");
                    }
                }
                assert_eq!(wrap(&app.texts.get("tui.welcome.about"), 52).len(), 2);
            }
            for size in [(79, 24), (80, 15), (30, 8)] {
                assert!(app.welcome_card(whole(size)).is_none());
                rows(&app, size);
            }
        }
    }

    #[test]
    fn an_empty_workspace_offers_what_can_be_started() {
        let app = empty("en");
        let text = rows(&app, SMALL).join("\n");
        for line in [
            "No terminal is open in shop-api.",
            "  1  Shell",
            "  2  OpenCode",
            "  3  Antigravity",
            "1 terminal still runs without a tab:",
            "  4  api",
            "Press a number, or click one.",
        ] {
            assert!(text.contains(line), "{line}: {text}");
        }
        let started = |mut app: App, keys: &[u8]| -> Vec<What> {
            let effects = app.on_keys(keys, whole(SMALL));
            assert!(app.layout.active().is_some() || effects.is_empty());
            let what = effects.into_iter().filter_map(|e| match e {
                Effect::Start { what, .. } => Some(what),
                _ => None,
            });
            what.collect()
        };
        assert_eq!(started(empty("en"), b"\r"), [What::Shell]);
        assert_eq!(started(empty("en"), b"1"), [What::Shell]);
        let second = What::Tool(Provider::OpenCode);
        assert_eq!(started(empty("en"), b"2"), [second]);
        assert_eq!(started(empty("en"), b"9"), [], "there is no ninth");
        assert_eq!(started(empty("en"), b"x"), []);
        let mut app = empty("en");
        app.on_keys(b"4", whole(SMALL));
        let pane = app.focused_pane().unwrap();
        assert_eq!(app.session_in(pane), Some(&sid('a')));
        // The mouse does the same.
        let mut app = empty("tr");
        let effects = click(&mut app, SMALL, "2  OpenCode");
        let starts = |e: &Effect| matches!(e, Effect::Start { what, .. } if *what == second);
        assert!(effects.iter().any(starts), "{effects:?}");
        assert_eq!(click(&mut empty("tr"), SMALL, "Bir sayıya bas"), []);
    }

    #[test]
    fn an_empty_pane_offers_the_same_and_keeps_the_shell_to_the_last() {
        let mut app = fresh("en");
        app.welcome = None;
        let first = app.focused_pane().unwrap();
        let below = app.layout.split(first, SplitDir::Stacked).unwrap();
        assert!(rows(&app, SMALL).concat().contains("No program runs here."));
        for (keys, what) in [
            (&b"\r"[..], What::Shell),
            (b"3", What::Tool(Provider::Antigravity)),
        ] {
            let started = Effect::Start { pane: below, what };
            assert_eq!(app.on_keys(keys, whole(SMALL)), [started]);
        }
        for height in 1..12 {
            let rows = app.empty_rows(Rect::new(0, 0, 40, height), true);
            assert!(rows.len() <= usize::from(height));
            assert!(rows.iter().any(|r| r.2 == Part::Offer(0)), "{height}");
        }
        // Until the tools were looked for, no number can change its meaning.
        app.installed = None;
        assert_eq!(app.offers().len(), 1);
    }
}
