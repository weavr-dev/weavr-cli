//! Starting a terminal: what runs in it, where it opens, and the window that asks for both.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Clear, Paragraph};
use weavr_types::{Alias, PaneId, Provider, SplitDir, below_a_shell};

use super::app::{App, Effect};
use super::hits::{Target, clip, contains, width};
use super::meant::Spot;
use super::overlay::{Action, Key, Outcome, Overlay, title};
use super::theme::Theme;
use crate::commands::printable;
use crate::ipc::{OtherTool, Request};
use crate::messages::Messages;

const WIDTH: u16 = 64;

/// What a terminal starts with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum What {
    Shell,
    Tool(Provider),
    /// One without an adapter: the service knows how (`adapter-10`).
    Other(OtherTool),
}

impl What {
    /// Asks the service to start it. `found` is the file of a tool with an adapter.
    pub fn request(self, new: New, found: &Path, shell: Option<&str>) -> Request {
        let New {
            alias,
            cwd,
            size: (cols, rows),
        } = new;
        let (program, args) = match self {
            What::Shell => (None, Vec::new()),
            What::Tool(tool) => {
                let (program, args) = below_a_shell(tool, cfg!(windows), found, shell);
                (Some(program), args)
            }
            What::Other(tool) => {
                return Request::StartAgent {
                    tool: tool.id,
                    model: None,
                    task: None,
                    alias,
                    cwd,
                    cols,
                    rows,
                };
            }
        };
        Request::StartSession {
            alias,
            program,
            args,
            cwd,
            cols,
            rows,
        }
    }
}

/// Where and as what a terminal begins.
pub struct New {
    pub alias: Option<String>,
    pub cwd: PathBuf,
    pub size: (u16, u16),
}

/// The file `tool` starts from, on a `PATH` like this one.
fn find_on(path: &OsStr, tool: Provider) -> Option<PathBuf> {
    let endings: &[&str] = if cfg!(windows) {
        &[".exe", ".cmd", ".bat"]
    } else {
        &[""]
    };
    // A shell would read these in a folder's name as its own signs.
    let plain = |p: &Path| {
        !p.to_string_lossy()
            .contains(['&', '|', '<', '>', '^', '%', '"'])
    };
    let folders = std::env::split_paths(path);
    folders
        .filter(|f| f.is_absolute() && plain(f))
        .flat_map(|f| {
            let program = tool.program();
            endings
                .iter()
                .map(move |end| f.join(format!("{program}{end}")))
        })
        .find(|file| file.is_file())
}

pub fn find(tool: Provider) -> Option<PathBuf> {
    find_on(&std::env::var_os("PATH")?, tool)
}

/// Where a new terminal opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Where {
    Tab,
    Right,
    Below,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Choice {
    what: What,
    name: String,
    /// The program's name, that it is not installed, or how else a shell is started.
    aside: String,
    offered: bool,
}

/// The window "New terminal".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Launcher {
    title: String,
    choices: Vec<Choice>,
    selected: usize,
    place: Where,
    /// Only a new tab when there is no pane to open it beside.
    places: Vec<(Where, String)>,
    heading: String,
    folder: String,
    note: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Part {
    Choice(usize),
    Places,
    Folder,
    Note,
    Blank,
}

impl Launcher {
    fn chosen(&self) -> Option<&Choice> {
        self.choices.get(self.selected).filter(|c| c.offered)
    }

    fn start(&self, index: usize) -> Outcome {
        let choice = self.choices.get(index).filter(|c| c.offered);
        choice.map_or(Outcome::Stay, |c| {
            Outcome::Run(Action::Start(c.what.clone(), self.place))
        })
    }

    fn step(&mut self, down: bool) {
        // Those that can be started come first.
        let count = self.choices.iter().filter(|c| c.offered).count().max(1);
        self.selected = (self.selected + if down { 1 } else { count - 1 }) % count;
    }

    fn move_place(&mut self, right: bool) {
        let at = self.places.iter().position(|(p, _)| *p == self.place);
        let at = at.unwrap_or(0);
        let next = if right { at + 1 } else { at.saturating_sub(1) };
        if let Some((place, _)) = self.places.get(next) {
            self.place = *place;
        }
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    /// Its rows. A low terminal loses the blank ones first, then the words that only explain.
    fn parts(&self, area: Rect) -> (Rect, Vec<(Rect, Part)>) {
        let room = usize::from(area.height.saturating_sub(2));
        // More tools than rows: those around the chosen one, and the places below them.
        let fit = room.saturating_sub(1).clamp(1, self.choices.len().max(1));
        let first = (self.selected + 1).saturating_sub(fit);
        let mut parts: Vec<Part> = (first..self.choices.len().min(first + fit))
            .map(Part::Choice)
            .collect();
        parts.extend([
            Part::Blank,
            Part::Places,
            Part::Folder,
            Part::Blank,
            Part::Note,
        ]);
        for less in [Part::Blank, Part::Note, Part::Folder] {
            if parts.len() > room {
                parts.retain(|p| *p != less);
            }
        }
        parts.truncate(room);
        let high = u16::try_from(parts.len()).unwrap_or(u16::MAX) + 2;
        let (wide, high) = (WIDTH.min(area.width), high.min(area.height));
        let outer = Rect {
            x: area.x + (area.width - wide) / 2,
            y: area.y + (area.height - high) / 3,
            width: wide,
            height: high,
        };
        let rows = (outer.y + 1..).zip(parts).map(|(y, part)| {
            let row = Rect::new(outer.x + 1, y, wide.saturating_sub(2), 1);
            (row, part)
        });
        (outer, rows.collect())
    }

    pub(super) fn outer(&self, area: Rect) -> Rect {
        self.parts(area).0
    }

    /// Where the values stand behind their headings.
    fn values(&self) -> u16 {
        let folder = self.folder.split('\n').next().unwrap_or_default();
        1 + width(&self.heading).max(width(folder)) + 3
    }

    /// The names of the places in their row, each with its marks.
    fn place_words(&self, row: Rect) -> Vec<(Rect, Where, String)> {
        // The marks stand before the column of the values.
        let mut x = row.x + self.values() - 2;
        let each = self.places.iter().map(|(place, name)| {
            let words = match *place == self.place {
                true => format!("‹ {name} ›"),
                false => format!("  {name}  "),
            };
            let room = row.right().saturating_sub(x);
            let rect = Rect::new(x, row.y, width(&words).min(room), 1);
            x = x.saturating_add(width(&words));
            (rect, *place, words)
        });
        each.collect()
    }

    pub fn key(&mut self, key: Key) -> Outcome {
        match key {
            Key::Up => self.step(false),
            Key::Down | Key::Tab => self.step(true),
            Key::Left => self.move_place(false),
            Key::Right => self.move_place(true),
            Key::Enter => return self.start(self.selected),
            Key::Esc => return Outcome::Close,
            Key::Char(c) => {
                let number = c.to_digit(10).and_then(|n| usize::try_from(n).ok());
                if let Some(index) = number.and_then(|n| n.checked_sub(1)) {
                    return self.start(index);
                }
            }
            _ => {}
        }
        Outcome::Stay
    }

    pub fn wheel(&mut self, up: bool) {
        self.step(!up);
    }

    pub fn click(&mut self, area: Rect, col: u16, row: u16) -> Outcome {
        let (outer, parts) = self.parts(area);
        let hit = parts.iter().find(|(r, _)| contains(*r, col, row));
        match hit {
            Some((_, Part::Choice(index))) => return self.start(*index),
            Some((rect, Part::Places)) => {
                let words = self.place_words(*rect);
                let hit = words.iter().find(|(r, ..)| contains(*r, col, row));
                if let Some((_, place, _)) = hit {
                    self.place = *place;
                }
            }
            _ if !contains(outer, col, row) => return Outcome::Close,
            _ => {}
        }
        Outcome::Stay
    }

    pub(super) fn spots(&self, area: Rect) -> Vec<Spot> {
        let spot = |(place, part): (Rect, Part)| {
            let does = match part {
                Part::Choice(index) => format!("{:?}", self.start(index)),
                Part::Places => format!("{:?}", self.places),
                _ => return None,
            };
            let name = match part {
                Part::Places => "places".to_owned(),
                _ => does.clone(),
            };
            Some(Spot { place, name, does })
        };
        self.parts(area).1.into_iter().filter_map(spot).collect()
    }

    pub fn render(&self, frame: &mut Frame<'_>, area: Rect, theme: &Theme) {
        let (outer, parts) = self.parts(area);
        let block = Block::bordered()
            .title(title(&self.title, theme))
            .border_style(theme.focus());
        frame.render_widget(Clear, outer);
        frame.render_widget(block.style(theme.raised()), outer);
        for (rect, part) in parts {
            let line = match part {
                Part::Blank => continue,
                Part::Choice(index) => {
                    let choice = &self.choices[index];
                    let here = index == self.selected;
                    if here {
                        frame.buffer_mut().set_style(rect, theme.selected());
                    }
                    let mark = if here { '›' } else { ' ' };
                    let sign = if choice.offered { ' ' } else { '×' };
                    let aside = format!("{} ", choice.aside);
                    let name = format!("{mark} {sign} {}", choice.name);
                    let name = clip(&name, rect.width.saturating_sub(width(&aside) + 1));
                    let gap = rect.width.saturating_sub(width(&name) + width(&aside));
                    let gap = " ".repeat(usize::from(gap));
                    let line = Line::from(vec![name.into(), gap.into(), aside.into()]);
                    match (here, choice.offered) {
                        (true, _) => line.style(theme.selected()),
                        (_, false) => line.style(theme.muted()),
                        _ => line,
                    }
                }
                Part::Places => {
                    let heading = format!(" {}", self.heading);
                    let style = Style::default().add_modifier(Modifier::BOLD);
                    for (rect, place, words) in self.place_words(rect) {
                        let style = match place == self.place {
                            true => style,
                            false => theme.muted(),
                        };
                        frame.render_widget(Paragraph::new(words).style(style), rect);
                    }
                    let rect = Rect {
                        width: width(&heading).min(rect.width),
                        ..rect
                    };
                    frame.render_widget(Paragraph::new(heading).style(theme.muted()), rect);
                    continue;
                }
                Part::Folder => {
                    let (before, name) = self.folder.split_once('\n').unwrap_or_default();
                    let gap = " ".repeat(usize::from(self.values() - 1 - width(before)));
                    let room = rect.width.saturating_sub(self.values() + 1);
                    Line::from(vec![
                        Span::styled(format!(" {before}{gap}"), theme.muted()),
                        clip(name, room).into(),
                    ])
                }
                Part::Note => Line::raw(clip(&format!(" {}", self.note), rect.width)),
            };
            frame.render_widget(Paragraph::new(line), rect);
        }
    }
}

impl App {
    /// The window that asks what to start, opening at `place` unless another is chosen.
    /// It begins with the shell: Enter, or the button once more, starts one.
    pub(super) fn open_launcher(&mut self, place: Where, area: Rect, effects: &mut Vec<Effect>) {
        let place = match self.focused_pane() {
            Some(_) => place,
            None => Where::Tab,
        };
        let button = self.tab_bar(area).iter().any(|(_, t)| *t == Target::NewTab);
        let again = match button {
            true => {
                let name = [("button", self.labels.new_tab.as_str())];
                self.texts.fmt("tui.launch.again", &name)
            }
            false => String::new(),
        };
        let launcher = self.launcher(place, What::Shell, again);
        self.overlay = Some(Overlay::Launcher(launcher));
        effects.push(Effect::FindTools);
    }

    /// The left button on `[+ New]` while its window is open starts a shell at once.
    pub(super) fn new_pressed_again(
        &mut self,
        area: Rect,
        (col, row): (u16, u16),
        effects: &mut Vec<Effect>,
    ) -> bool {
        let Some(Overlay::Launcher(open)) = &self.overlay else {
            return false;
        };
        let (outer, _) = open.parts(self.window_area(area));
        let place = open.place;
        let button = self.target_at(area, col, row) == Some(Target::NewTab);
        if !button || contains(outer, col, row) {
            return false;
        }
        self.overlay = None;
        self.start(What::Shell, place, effects);
        true
    }

    fn launcher(&self, place: Where, wanted: What, again: String) -> Launcher {
        let texts: &Messages = &self.texts;
        let tools = Provider::ALL.into_iter().map(|tool| {
            // Not looked for yet: offered, and looked for again when it is started.
            let offered = self.installed.as_ref().is_none_or(|i| i.contains(&tool));
            Choice {
                what: What::Tool(tool),
                name: tool.name().to_owned(),
                aside: match offered {
                    true => tool.program().to_owned(),
                    false => texts.get("tui.launch.missing"),
                },
                offered,
            }
        });
        let mut choices = vec![Choice {
            what: What::Shell,
            name: texts.get("tui.launch.shell"),
            aside: again,
            offered: true,
        }];
        choices.extend(tools);
        choices.extend(self.other_tools.iter().map(|tool| Choice {
            what: What::Other(tool.clone()),
            name: printable(&tool.name),
            aside: printable(&tool.program),
            offered: true,
        }));
        choices.sort_by_key(|c| !c.offered);
        let chosen = |c: &Choice| c.offered && c.what == wanted;
        let mut places = vec![(Where::Tab, texts.get("tui.launch.tab"))];
        if self.focused_pane().is_some() {
            places.push((Where::Right, texts.get("tui.launch.right")));
            places.push((Where::Below, texts.get("tui.launch.below")));
        }
        let folder = self.workspace_name(self.open_workspace());
        Launcher {
            title: texts.fmt("tui.launch.title", &[("workspace", &folder)]),
            selected: choices.iter().position(chosen).unwrap_or(0),
            choices,
            place,
            places,
            heading: texts.get("tui.launch.where"),
            folder: format!("{}\n{folder}", texts.get("tui.launch.folder")),
            note: texts.get("tui.launch.note"),
        }
    }

    /// The tools that were found on this computer, with their names.
    pub(super) fn tools_to_start(&self) -> impl Iterator<Item = (What, String)> {
        let adapted = self.installed.iter().flatten();
        let adapted = adapted.map(|t| (What::Tool(*t), t.name().to_owned()));
        let others = self.other_tools.iter();
        adapted.chain(others.map(|t| (What::Other(t.clone()), printable(&t.name))))
    }

    /// The tools on this computer have been looked for.
    pub fn tools_found(&mut self, installed: Vec<Provider>, others: Vec<OtherTool>) {
        self.installed = Some(installed);
        self.other_tools = others;
        if let Some(Overlay::Launcher(open)) = &self.overlay {
            let chosen = open.chosen().map_or(What::Shell, |c| c.what.clone());
            // The shell comes first, also in the new window.
            let again = open.choices.first().map(|c| c.aside.clone());
            let new = self.launcher(open.place, chosen, again.unwrap_or_default());
            self.overlay = Some(Overlay::Launcher(new));
        }
    }

    /// Opens a pane at `place` and asks for `what` in it.
    pub(super) fn start(&mut self, what: What, place: Where, effects: &mut Vec<Effect>) {
        let beside = |dir| Some((self.focused_pane()?, dir));
        let split = match place {
            Where::Tab => None,
            Where::Right => beside(SplitDir::SideBySide),
            Where::Below => beside(SplitDir::Stacked),
        };
        let pane = match split {
            Some((pane, dir)) => self.layout.split(pane, dir),
            None => {
                let name = (self.layout.tabs.len() + 1).to_string();
                Some(self.layout.new_tab(&name))
            }
        };
        let Some(pane) = pane else { return };
        self.made.push(pane);
        effects.push(Effect::SaveLayout);
        effects.push(Effect::Start { pane, what });
    }

    /// Nothing could be started in `pane`; one that was opened for it goes again.
    pub fn start_failed(&mut self, pane: PaneId) {
        if let Some(at) = self.made.iter().position(|p| *p == pane) {
            self.made.remove(at);
            if self.session_in(pane).is_none() {
                self.layout.close(pane);
                self.nothing_started(pane);
            }
        }
    }

    /// What a terminal that starts with `what` in `pane` is called: as its tab, or as the tool.
    pub fn name_to_start(&self, pane: PaneId, what: &What) -> Option<String> {
        let tool = || {
            let program = match what {
                What::Shell => return None,
                What::Tool(tool) => tool.program(),
                What::Other(tool) => &tool.program,
            };
            let running = self.terminals();
            let taken = |n: &str| running.iter().any(|t| t.alias == n && !t.ended);
            let name = Alias::from_text(program)?;
            Some(name.free(taken).to_string())
        };
        self.ended_name(pane)
            .or_else(|| self.name_for(pane))
            .or_else(tool)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use crate::tui::testing::{rows as screen, sid};

    use weavr_types::Layout;

    use super::super::keys::{MouseButton, MouseEvent, MouseKind};
    use super::*;

    fn area(width: u16, height: u16) -> Rect {
        Rect::new(0, 0, width, height)
    }

    fn app(lang: &str) -> App {
        let mut app = App::new(
            "C:/code/shop-api".into(),
            Layout::new(Some(sid('a'))),
            Vec::new(),
        );
        app.add_session(sid('a'), "api".into(), 70, 20);
        app.set_workspaces(Vec::new());
        app.speak(Messages::for_language(lang));
        app.installed = Some(vec![Provider::Antigravity, Provider::OpenCode]);
        app
    }

    fn started(effects: &[Effect]) -> Vec<What> {
        let what = effects.iter().filter_map(|e| match e {
            Effect::Start { what, .. } => Some(what.clone()),
            _ => None,
        });
        what.collect()
    }

    fn click(app: &mut App, text: &str, at: (u16, u16)) -> Vec<Effect> {
        let rows = screen(app, at);
        let (row, line) = rows
            .iter()
            .enumerate()
            .find(|(_, l)| l.contains(text))
            .unwrap_or_else(|| panic!("no {text:?} in {rows:#?}"));
        let col = line[..line.find(text).unwrap()].chars().count();
        let event = |kind| MouseEvent {
            kind,
            col: u16::try_from(col).unwrap() + 1,
            row: u16::try_from(row).unwrap(),
            mods: 0,
        };
        let whole = area(at.0, at.1);
        let mut effects = app.on_mouse(event(MouseKind::Press(MouseButton::Left)), whole);
        effects.extend(app.on_mouse(event(MouseKind::Release(MouseButton::Left)), whole));
        effects
    }

    #[test]
    fn the_button_then_enter_starts_a_shell_and_the_key_does_so_at_once() {
        let whole = area(80, 24);
        let mut app = app("en");
        click(&mut app, "[+ New]", (80, 24));
        assert!(matches!(app.overlay, Some(Overlay::Launcher(_))));
        assert_eq!(app.layout.tabs.len(), 1, "nothing starts by itself");
        let effects = app.on_keys(b"\r", whole);
        assert_eq!(started(&effects), [What::Shell]);
        assert_eq!((app.layout.tabs.len(), app.layout.active_tab), (2, 1));
        assert!(app.overlay.is_none());

        let effects = app.on_keys(b"\x02c", whole);
        assert_eq!(started(&effects), [What::Shell]);
        assert!(app.overlay.is_none(), "without a window");
        assert_eq!(app.layout.tabs.len(), 3);
    }

    #[test]
    fn a_number_starts_a_tool() {
        let whole = area(80, 24);
        let mut app = app("en");
        let effects = app.on_keys(b"\x02C2", whole);
        assert_eq!(started(&effects), [What::Tool(Provider::Antigravity)]);
    }

    fn other(name: &str) -> OtherTool {
        OtherTool {
            id: name.to_lowercase(),
            name: name.to_owned(),
            program: format!("{}-cli", name.to_lowercase()),
        }
    }

    /// `adapter-10` AC-6.
    #[test]
    fn a_tool_without_an_adapter_is_offered_and_the_service_starts_it() {
        let whole = area(80, 24);
        let mut app = app("en");
        app.tools_found(vec![Provider::OpenCode], vec![other("Planner")]);
        app.on_keys(b"\x02C", whole);
        let rows = screen(&app, (80, 24));
        let at = |text: &str| rows.iter().position(|r| r.contains(text)).unwrap();
        assert!(at("OpenCode") < at("Planner") && at("Planner") < at("Claude Code"));
        let effects = app.on_keys(b"3", whole);
        let what = What::Other(other("Planner"));
        assert_eq!(started(&effects), std::slice::from_ref(&what));
        let pane = app.focused_pane().unwrap();
        let alias = app.name_to_start(pane, &what);
        assert_eq!(alias.as_deref(), Some("planner-cli"));
        let new = New {
            alias,
            cwd: "/w".into(),
            size: (80, 24),
        };
        let request = what.request(new, Path::new(""), None);
        assert!(
            matches!(&request, Request::StartAgent { tool, task: None, .. } if tool == "planner"),
            "{request:?}"
        );
    }

    #[test]
    fn the_chosen_tool_is_seen_among_more_than_fit() {
        let mut app = app("en");
        let many = (0..20).map(|n| other(&format!("Tool{n:02}"))).collect();
        app.tools_found(Vec::new(), many);
        app.on_keys(b"\x02C", area(80, 12));
        for n in 0..20 {
            app.on_keys(b"\x1b[B", area(80, 12));
            let shown = screen(&app, (80, 12)).concat();
            assert!(shown.contains(&format!("›   Tool{n:02}")), "{n}: {shown}");
            assert!(shown.contains("new tab"), "{shown}");
        }
    }

    #[test]
    fn its_texts_are_whole_in_a_narrow_window() {
        for language in ["en", "tr"] {
            let mut app = app(language);
            app.on_keys(b"\x02C", area(58, 24));
            let mut shown = screen(&app, (58, 24));
            // The bar repeats the title and the keys, as much as fits.
            shown.pop();
            assert!(!shown.concat().contains('…'), "{language}: {shown:#?}");
        }
    }

    #[test]
    fn a_shell_is_a_second_click_or_enter_away_whatever_was_started_last() {
        let mut app = app("en");
        app.on_keys(b"\x02C2", area(80, 24));
        let effects = app.on_keys(b"\x02C\r", area(80, 24));
        assert_eq!(started(&effects), [What::Shell]);
        for size in [(120, 35), (80, 24), (58, 24)] {
            let tabs = app.layout.tabs.len();
            assert_eq!(started(&click(&mut app, "[+ New]", size)), []);
            assert!(screen(&app, size).concat().contains("or [+ New] again"));
            let effects = click(&mut app, "[+ New]", size);
            assert_eq!(started(&effects), [What::Shell], "{size:?}");
            assert_eq!(app.layout.tabs.len(), tabs + 1);
            assert!(app.overlay.is_none());
        }
    }

    #[test]
    fn what_is_not_installed_is_listed_last_and_cannot_be_chosen() {
        let mut app = app("en");
        app.on_keys(b"\x02C", area(80, 24));
        let rows = screen(&app, (80, 24));
        let at = |text: &str| rows.iter().position(|r| r.contains(text)).unwrap();
        assert!(rows[at("Shell")].contains("›   Shell"));
        assert!(rows[at("  OpenCode")].contains("opencode"));
        assert!(rows[at("× Claude Code")].contains("not installed"));
        assert!(at("  OpenCode") < at("× Claude Code"));
        for keys in ["4", "5", "9", "0"] {
            let effects = app.on_keys(keys.as_bytes(), area(80, 24));
            assert_eq!(started(&effects), [], "{keys}");
        }
        assert_eq!(started(&click(&mut app, "× Codex", (80, 24))), []);
        assert!(app.overlay.is_some(), "it stays open");
        // Going round leaves them out.
        let effects = app.on_keys(b"\x1b[B\x1b[B\x1b[B\x1b[B\r", area(80, 24));
        assert_eq!(started(&effects), [What::Tool(Provider::Antigravity)]);
    }

    #[test]
    fn right_and_below_split_the_pane_that_was_in_use() {
        for (keys, dir) in [
            ("\x1b[C\r", Some(SplitDir::SideBySide)),
            ("\x1b[C\x1b[C\x1b[C\r", Some(SplitDir::Stacked)),
            ("\x1b[C\x1b[D\x1b[D\r", None),
        ] {
            let mut app = app("en");
            let before = app.focused_pane().unwrap();
            app.on_keys(format!("\x02C{keys}").as_bytes(), area(80, 24));
            let mut wanted = Layout::new(Some(sid('a')));
            match dir {
                Some(dir) => drop(wanted.split(before, dir).unwrap()),
                None => drop(wanted.new_tab("2")),
            }
            assert_eq!(app.layout, wanted, "{keys:?}");
        }
        // The words can be clicked too, and choose without starting.
        let mut app = app("en");
        app.on_keys(b"\x02C", area(80, 24));
        assert_eq!(started(&click(&mut app, "below", (80, 24))), []);
        app.on_keys(b"\r", area(80, 24));
        assert_eq!(app.layout.tabs.len(), 1);
    }

    #[test]
    fn a_pane_opened_for_what_did_not_start_goes_again() {
        let mut app = app("en");
        let effects = app.on_keys(b"\x02C2", area(80, 24));
        let pane = effects.iter().find_map(|e| match e {
            Effect::Start { pane, .. } => Some(*pane),
            _ => None,
        });
        app.start_failed(pane.unwrap());
        assert_eq!(app.layout.tabs.len(), 1, "no empty tab");
        // An empty pane that was there before stays.
        let old = app.focused_pane().unwrap();
        app.start_failed(old);
        assert_eq!(app.layout.tabs.len(), 1);
    }

    #[test]
    fn a_tool_runs_below_a_shell_that_stays_and_its_name_is_plain() {
        let claude = Provider::ClaudeCode;
        let there = Path::new("C:/Program Files (x86)/tools/claude.cmd");
        let (program, args) = below_a_shell(claude, true, there, None);
        assert_eq!(program, "cmd.exe");
        assert_eq!(args[..3], ["/d", "/k", "call"]);
        assert_eq!(Path::new(&args[3]), there);
        let (program, args) = below_a_shell(claude, false, there, Some("/bin/zsh"));
        assert_eq!(program, "/bin/zsh");
        assert_eq!(
            args,
            ["-i", "-c", "claude \"$@\"; exec \"$0\" -i", "/bin/zsh"]
        );
        // It stands in a shell's command line, so nothing else may ever be in it.
        for tool in Provider::ALL {
            let plain = |c: char| c.is_ascii_alphanumeric() || "._-".contains(c);
            assert!(tool.program().chars().all(plain), "{}", tool.program());
        }
    }

    #[test]
    fn a_tool_is_found_on_the_path_and_nowhere_near() {
        let home = tempfile::tempdir().unwrap();
        let end = if cfg!(windows) { ".cmd" } else { "" };
        let folder = |name: &str| {
            let folder = home.path().join(name);
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join(format!("claude{end}")), "").unwrap();
            folder
        };
        let [odd, good, later] = ["R&D", "my tools", "later"].map(folder);
        let path = |folders: &[&Path]| std::env::join_paths(folders).unwrap();
        let found = |folders: &[&Path]| find_on(&path(folders), Provider::ClaudeCode);
        let wanted = good.join(format!("claude{end}"));
        assert_eq!(found(&[&odd, &good, &later]), Some(wanted));
        // Never from the folder one happens to be in.
        assert_eq!(found(&[Path::new("."), Path::new("bin")]), None);
        assert_eq!(find_on(&path(&[&good]), Provider::Codex), None);
    }

    #[test]
    fn a_tool_is_called_by_its_program_or_as_its_tab() {
        let mut app = app("en");
        let pane = app.focused_pane().unwrap();
        let tool = &What::Tool(Provider::ClaudeCode);
        assert_eq!(app.name_to_start(pane, tool).as_deref(), Some("claude"));
        assert_eq!(app.name_to_start(pane, &What::Shell), None);
        app.add_unattached(sid('b'), "claude".into());
        assert_eq!(app.name_to_start(pane, tool).as_deref(), Some("claude-2"));
        app.layout.tabs[0].title = Some("refunds".into());
        assert_eq!(app.name_to_start(pane, tool).as_deref(), Some("refunds"));
    }

    #[test]
    fn every_line_fits_in_both_languages_and_on_a_low_terminal() {
        for lang in ["en", "tr"] {
            let mut app = app(lang);
            app.on_keys(b"\x02C", area(80, 24));
            let rows = screen(&app, (80, 24));
            assert!(!rows.concat().contains('…'), "{lang}: {rows:#?}");
            for height in 3..24 {
                for width in [20, 40, 64, 80] {
                    screen(&app, (width, height));
                }
            }
            let low = screen(&app, (80, 10)).concat();
            for tool in Provider::ALL {
                assert!(low.contains(tool.name()), "{lang}: {}", tool.name());
            }
        }
    }
}
