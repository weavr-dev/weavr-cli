//! Programs that ended. Their last screen stays in its pane with one line under it: how the
//! program ended, a way to start it again and one to close the pane. One that ended with an
//! error while nobody looked gets a sign, in whichever workspace.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use ratatui::Frame;
use ratatui::layout::{Alignment, Rect};
use ratatui::style::Style;
use ratatui::text::Line;
use ratatui::widgets::Paragraph;
use weavr_types::{Continues, PaneId, Provider, SessionId, tool_in, workspace_key};

use super::app::{App, Effect, collect_sessions, nonzero};
use super::hits::{clip, contains, width};
use super::keymap::shortcut;
use super::keys::TuiCommand;
use super::launch::What;
use super::overlay::{Action, Item, wrap};
use super::shown::Shown;
use crate::ipc::SessionView;

/// A key typed or a click made as the program ended was not meant to start it again.
const SETTLE: Duration = Duration::from_millis(500);

/// What a terminal was started with. The arguments can hold private things, so they are never
/// printed, not even for a developer.
#[derive(Clone, PartialEq, Eq)]
pub struct Program {
    pub program: Option<String>,
    pub args: Vec<String>,
    pub folder: PathBuf,
}

/// How what ended starts again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Again {
    /// With the conversation it had.
    GoingOn,
    FromTheStart,
}

/// One that ended with an error, and nobody has looked at it yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failed {
    pub id: SessionId,
    pub alias: String,
    pub folder: PathBuf,
}

#[derive(Default)]
pub struct Endings {
    programs: HashMap<SessionId, Program>,
    failed: Vec<Failed>,
    /// Those that have been looked at: opening their workspace again is no news.
    seen: HashSet<SessionId>,
    /// Since when the interface shows that they ended.
    since: HashMap<SessionId, Instant>,
    /// Whether the conversation of a tool that ended goes on.
    continues: HashMap<SessionId, Continues>,
    /// Those that ended with the service or the computer.
    left: HashSet<SessionId>,
    /// Whether the line that offers to go on with these is shown.
    pub(super) offering: bool,
}

impl Endings {
    pub fn failed(&self) -> &[Failed] {
        &self.failed
    }

    pub fn has_failed(&self, id: &SessionId) -> bool {
        self.failed.iter().any(|f| f.id == *id)
    }

    /// Whether one of the workspace with this key ended with an error.
    pub fn failed_in(&self, key: &str) -> bool {
        self.failed.iter().any(|f| workspace_key(&f.folder) == key)
    }

    /// Its owner ends it, so however it ends is no news.
    pub fn wanted(&mut self, id: &SessionId) {
        self.seen.insert(id.clone());
    }

    pub fn program(&self, id: &SessionId) -> Option<&Program> {
        self.programs.get(id)
    }

    /// The tool that a terminal was started with.
    pub fn tool(&self, id: &SessionId) -> Option<Provider> {
        let started = self.program(id)?;
        tool_in(started.program.as_deref(), &started.args).map(|(tool, _)| tool)
    }

    pub fn continues(&self, id: &SessionId) -> Option<Continues> {
        self.continues.get(id).copied()
    }

    /// What the service says of it when it ended.
    pub fn told(&mut self, id: &SessionId, continues: Option<Continues>) {
        if let Some(continues) = continues {
            self.continues.insert(id.clone(), continues);
        }
    }

    pub fn was_left(&self, id: &SessionId) -> bool {
        self.left.contains(id)
    }
}

/// A part of the line under a last screen; with an action it can be clicked.
struct Piece {
    rect: Rect,
    text: String,
    does: Option<Action>,
}

/// The line under a last screen.
pub(super) struct EndedLine {
    pieces: Vec<Piece>,
    /// Whether it has room for how the program ended.
    pub says_how: bool,
    error: bool,
}

/// Gives a last screen the size of its pane. Its last rows are the ones that count: the screen
/// keeps what is above the cursor and moves the rest into its history, so the cursor goes there.
fn fit(parser: &mut vt100::Parser, (cols, rows): (u16, u16)) {
    let screen = parser.screen();
    let written = screen.rows(0, screen.size().1.get()).enumerate();
    let written = written.filter(|(_, text)| !text.trim().is_empty());
    let last = written.map(|(row, _)| row + 1).max().unwrap_or(1);
    parser.process(format!("\x1b[r\x1b[?6l\x1b[{last};1H").as_bytes());
    let screen = parser.screen_mut();
    screen.set_size(nonzero(rows), nonzero(cols));
}

impl App {
    /// Remembers what a terminal was started with.
    pub fn started_with(&mut self, id: SessionId, session: &SessionView) {
        let program = Program {
            program: session.program.clone(),
            args: session.args.clone(),
            folder: session.workspace.clone(),
        };
        self.endings.told(&id, session.continues);
        if session.left {
            self.endings.left.insert(id.clone());
        }
        self.endings.programs.insert(id, program);
    }

    /// The session ended before the interface saw it: what comes is its last screen, in the
    /// size it was drawn for.
    pub fn expect_last_screen(&mut self, id: &SessionId, code: Option<i32>) {
        if let Some(session) = self.sessions.get_mut(id) {
            session.ended = Some(code);
        }
    }

    /// Fits the last screen of a session that ended; `false` when it runs.
    pub(super) fn fit_last_screen(&mut self, id: &SessionId, size: (u16, u16)) -> bool {
        let session = self.sessions.get_mut(id).filter(|s| s.ended.is_some());
        session.map(|s| fit(&mut s.parser, size)).is_some()
    }

    /// The session's process ended, now or before its workspace was opened.
    pub fn on_ended(&mut self, id: &SessionId, code: Option<i32>) {
        self.line_is_cut(id);
        let size = self.pane_size(id);
        let Some(session) = self.sessions.get_mut(id) else {
            return;
        };
        session.ended = Some(code);
        if let Some(size) = size {
            fit(&mut session.parser, size);
        }
        let (alias, folder) = (session.alias.clone(), self.workspace.clone());
        self.note_failure(id, alias, folder, code);
    }

    /// A terminal of another workspace ended.
    pub fn ended_elsewhere(
        &mut self,
        (id, alias): (&SessionId, String),
        folder: PathBuf,
        code: Option<i32>,
    ) {
        // Its workspace may have been opened meanwhile, and shows it itself.
        if !self.sessions.contains_key(id) {
            self.note_failure(id, alias, folder, code);
        }
    }

    fn note_failure(&mut self, id: &SessionId, alias: String, folder: PathBuf, code: Option<i32>) {
        let error = code.is_some_and(|c| c != 0);
        if error && !self.endings.seen.contains(id) && !self.endings.has_failed(id) {
            let id = id.clone();
            self.endings.failed.push(Failed { id, alias, folder });
        }
    }

    /// Whoever sees the last screen has seen how it ended.
    pub(super) fn look_at_ended(&mut self, now: Instant) {
        let mut shown = Vec::new();
        match (self.alone(), self.layout.active()) {
            (Some(_), _) => shown.extend(self.terminal_in_focus()),
            (None, Some(tab)) => collect_sessions(&tab.root, &mut shown),
            (None, None) => {}
        }
        let ended = |id: &&&SessionId| self.sessions.get(**id).is_some_and(|s| s.ended.is_some());
        let shown: Vec<SessionId> = shown.iter().filter(ended).map(|id| (*id).clone()).collect();
        for id in shown {
            self.endings.failed.retain(|f| f.id != id);
            self.endings.since.entry(id.clone()).or_insert(now);
            self.endings.seen.insert(id);
        }
    }

    /// The terminal in `pane`, when its program ended.
    pub(super) fn ended_in(&self, pane: PaneId) -> Option<&SessionId> {
        let id = self.session_in(pane)?;
        self.sessions.get(id)?.ended.map(|_| id)
    }

    /// A terminal that ended with an error and that no pane shows gets a tab.
    pub(super) fn show_failed(&mut self, id: &SessionId, effects: &mut Vec<Effect>) -> bool {
        let here = |f: &&Failed| f.id == *id && self.is_open(&f.folder);
        let Some(failed) = self.endings.failed.iter().find(here).cloned() else {
            return false;
        };
        let name = (self.layout.tabs.len() + 1).to_string();
        let pane = self.layout.new_tab(&name);
        self.show_in(pane, failed.id.clone(), effects);
        effects.push(Effect::Attach {
            session: failed.id,
            alias: failed.alias,
        });
        true
    }

    /// The first items in the menu of a pane whose program ended.
    pub(super) fn restart_items(&self, pane: PaneId) -> Vec<Item> {
        if self.ended_in(pane).is_none() {
            return Vec::new();
        }
        let going_on = self.goes_on(pane).map(|how| {
            let key = match how {
                Continues::Choose => "tui.menu.continue_choose",
                _ => "tui.menu.continue",
            };
            self.item(key, Action::Continue(pane))
        });
        let again = self.item("tui.menu.again", Action::Restart(pane));
        going_on.into_iter().chain([again]).collect()
    }

    /// The tabs in which nothing runs, also empty ones; not those with a conversation that can
    /// go on.
    fn ended_tabs(&self) -> Vec<usize> {
        let over = |id: &&SessionId| {
            let ended = self.sessions.get(*id).is_some_and(|s| s.ended.is_some());
            ended && matches!(self.endings.continues(id), None | Some(Continues::No))
        };
        let tabs = self.layout.tabs.iter().enumerate();
        let ended = tabs.filter(|(_, tab)| {
            let mut shown = Vec::new();
            collect_sessions(&tab.root, &mut shown);
            shown.iter().all(over)
        });
        ended.map(|(index, _)| index).collect()
    }

    /// Closes them all, where there are several: a single one has its own button.
    pub(super) fn close_ended_item(&self) -> Option<Item> {
        let count = self.ended_tabs().len();
        let named = [("count", &*count.to_string())];
        let text = self.texts.fmt("tui.menu.close_ended_tabs", &named);
        (count > 1).then(|| Item::new(text, Action::CloseEndedTabs))
    }

    pub(super) fn close_ended_tabs(&mut self, effects: &mut Vec<Effect>) {
        for index in self.ended_tabs().into_iter().rev() {
            self.layout.close_tab(index);
        }
        effects.push(Effect::SaveLayout);
    }

    /// Enter in a pane whose program ended is its first button; `false` when nothing ended.
    pub(super) fn enter_on_ended(&mut self, pane: PaneId, effects: &mut Vec<Effect>) -> bool {
        let how = match self.goes_on(pane) {
            Some(_) => Again::GoingOn,
            None => Again::FromTheStart,
        };
        self.restart(pane, how, self.typed_at, effects)
    }

    /// The name a terminal had whose program ended in `pane`: the next one keeps it.
    pub fn ended_name(&self, pane: PaneId) -> Option<String> {
        self.alias_of(self.ended_in(pane)?).map(str::to_owned)
    }

    /// Starts again in `pane` what ended there, in the same folder; `false` when nothing did.
    /// `at` is when the person asked for it, where a stray key could have done so.
    pub(super) fn restart(
        &mut self,
        pane: PaneId,
        how: Again,
        at: Option<Instant>,
        effects: &mut Vec<Effect>,
    ) -> bool {
        let Some(id) = self.ended_in(pane) else {
            return false;
        };
        let since = self.endings.since.get(id);
        let early =
            |(at, since): (Instant, &Instant)| at.saturating_duration_since(*since) < SETTLE;
        if at.zip(since).is_some_and(early) {
            return true;
        }
        let what = self.started.get(id).copied().unwrap_or(What::Shell);
        let program = self.endings.program(id);
        // A service from before it told the program knows only this interface's own choice.
        let told = program.is_some_and(|p| p.program.is_some() || what == What::Shell);
        effects.push(match told {
            true => Effect::StartAgain {
                pane,
                session: id.clone(),
                how,
            },
            false => Effect::Start { pane, what },
        });
        true
    }

    /// The line under the last screen in the pane: in its lower border, or in its last row
    /// where there is no border. With little room the keys go first, then how it ended.
    pub(super) fn ended_line(&self, shown: &Shown) -> Option<EndedLine> {
        let id = self.ended_in(shown.pane)?;
        let code = self.sessions.get(id)?.ended?;
        let row = match shown.bordered() {
            true => Rect {
                x: shown.outer.x + 1,
                y: shown.outer.bottom().checked_sub(1)?,
                width: shown.outer.width.saturating_sub(2),
                height: 1,
            },
            false => Rect {
                y: shown.inner.bottom().checked_sub(1)?,
                height: 1,
                ..shown.inner
            },
        };
        let how = match code {
            None if self.endings.was_left(id) => self.texts.get("tui.ended.left"),
            Some(code) => self
                .texts
                .fmt("tui.ended.code", &[("code", &code.to_string())]),
            None => self.texts.get("tui.ended.unknown"),
        };
        let button = |key: &str, does: Action| (self.texts.get(key), Some(does));
        let mut buttons = vec![
            button("tui.ended.again", Action::Restart(shown.pane)),
            button("tui.ended.close", Action::ClosePane(shown.pane)),
        ];
        if let Some(how) = self.goes_on(shown.pane) {
            let key = match how {
                // The tool shows its own list.
                Continues::Choose => "tui.ended.continue_choose",
                _ => "tui.ended.continue",
            };
            buttons.insert(0, button(key, Action::Continue(shown.pane)));
        }
        let focused = self.focused_pane() == Some(shown.pane);
        // `keys`: how many of the two are named, first the one nobody would guess.
        let whole = |keys: usize| {
            let enter = (keys > 0).then(|| self.texts.get("tui.ended.enter"));
            let shut = (keys > 1).then(|| shortcut(TuiCommand::ClosePane).unwrap_or_default());
            let last = buttons.len() - 1;
            let mut parts = vec![(format!(" {how}  "), None)];
            for (i, one) in buttons.iter().enumerate() {
                let key = match i {
                    0 => &enter,
                    _ if i == last => &shut,
                    _ => &None,
                };
                let gap = match keys {
                    0 => " ",
                    _ if i < last => "  ",
                    _ => shut.as_ref().map_or("", |_| " "),
                };
                let after = key.as_ref().map(|key| format!(" {key}"));
                parts.push(one.clone());
                parts.push((format!("{}{gap}", after.unwrap_or_default()), None));
            }
            parts
        };
        let keys = [2, 1].into_iter().filter(|_| focused).map(whole);
        let only = |count: usize| {
            let some = buttons.iter().take(count).cloned();
            let mut parts: Vec<_> = some.flat_map(|b| [b, (" ".to_owned(), None)]).collect();
            parts.pop();
            parts
        };
        let few = (1..=buttons.len()).rev().map(only);
        let first = &buttons[0];
        let least = vec![(clip(&first.0, row.width), first.1.clone())];
        let long = |parts: &[(String, Option<Action>)]| {
            parts.iter().map(|(text, _)| width(text)).sum::<u16>()
        };
        let mut ways = keys.chain([whole(0)]).chain(few);
        let fits = ways.find(|parts| long(parts) <= row.width);
        let parts = fits.unwrap_or(least);
        let mut x = row.x;
        let mut pieces = Vec::new();
        for (text, does) in parts {
            let rect = Rect::new(x, row.y, width(&text), 1);
            x = rect.right();
            pieces.push(Piece { rect, text, does });
        }
        Some(EndedLine {
            says_how: pieces.first().is_some_and(|p| p.does.is_none()),
            error: code.is_some_and(|c| c != 0),
            pieces,
        })
    }

    /// Where a pane whose last screen is gone says so, and the rows of it. The service has last
    /// screens only in its memory, on purpose: they can hold private things.
    fn gone_note(&self, shown: &Shown) -> Option<(Rect, Vec<String>)> {
        let session = self.sessions.get(self.ended_in(shown.pane)?)?;
        if !session.screen_gone {
            return None;
        }
        // Without a border the last row is that of how it ended.
        let taken = u16::from(!shown.bordered());
        let room = Rect {
            height: shown.inner.height.saturating_sub(taken),
            ..shown.inner
        };
        let beside = u16::from(room.width > 2);
        let rows = wrap(
            &self.texts.get("tui.ended.no_screen"),
            room.width.saturating_sub(2 * beside),
        );
        let high = u16::try_from(rows.len()).unwrap_or(u16::MAX);
        let high = high.min(room.height);
        let place = Rect {
            x: room.x + beside,
            y: room.y + (room.height - high) / 2,
            width: room.width.saturating_sub(2 * beside),
            height: high,
        };
        Some((place, rows))
    }

    pub(super) fn render_ended(&self, frame: &mut Frame<'_>, shown: &Shown) {
        if let Some((place, rows)) = self.gone_note(shown) {
            let rows: Vec<Line<'_>> = rows.into_iter().map(Line::from).collect();
            let note = Paragraph::new(rows).style(self.theme.muted());
            frame.render_widget(note.alignment(Alignment::Center), place);
        }
        let Some(line) = self.ended_line(shown) else {
            return;
        };
        for (i, piece) in line.pieces.iter().enumerate() {
            let style = match piece.does {
                Some(_) => self.theme.accent(),
                None if i == 0 && line.error => self.theme.warning(),
                None => Style::default().fg(self.theme.text),
            };
            frame.render_widget(Paragraph::new(piece.text.as_str()).style(style), piece.rect);
        }
    }

    /// Whether a press at (`col`, `row`) is on a button of the line, which then does its work.
    pub(super) fn press_on_ended(
        &mut self,
        area: Rect,
        (col, row): (u16, u16),
        effects: &mut Vec<Effect>,
    ) -> bool {
        let Some(shown) = self.pane_at(area, col, row) else {
            return false;
        };
        let Some(line) = self.ended_line(&shown) else {
            return false;
        };
        let hit = line.pieces.iter().find(|p| contains(p.rect, col, row));
        let Some(does) = hit.and_then(|p| p.does.clone()) else {
            return false;
        };
        self.focus(shown.pane);
        match does {
            Action::Restart(pane) => {
                self.restart(pane, Again::FromTheStart, Some(self.event_time), effects);
            }
            Action::Continue(pane) => {
                self.restart(pane, Again::GoingOn, Some(self.event_time), effects);
            }
            other => self.act(other, area, effects),
        }
        true
    }

    /// Whether `folder` is that of the workspace at `index`.
    pub(super) fn failed_in_workspace(&self, folder: &Path) -> bool {
        self.endings.failed_in(&workspace_key(folder))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use weavr_types::{Layout, Provider, SessionState, SplitDir};

    use super::super::app::Workspace;
    use super::super::keys::{MouseButton, MouseEvent, MouseKind};
    use super::super::view;
    use super::super::watch::Mark;
    use super::*;
    use crate::messages::Messages;

    const AREA: Rect = Rect::new(0, 0, 80, 24);
    const HERE: &str = "C:/code/shop-api";
    const THERE: &str = "C:/code/shop-web";

    fn sid(c: char) -> SessionId {
        SessionId::parse(&format!("ses_{}", c.to_string().repeat(32))).unwrap()
    }

    fn told(id: &SessionId, program: Option<&str>, args: &[&str]) -> SessionView {
        SessionView {
            id: id.to_string(),
            alias: "deploy".into(),
            workspace: HERE.into(),
            state: SessionState::Exited,
            started_at_ms: 0,
            exit_code: Some(3),
            pid: None,
            description: None,
            program: program.map(str::to_owned),
            args: args.iter().map(|a| (*a).to_owned()).collect(),
            continues: None,
            left: false,
            unplaced: false,
        }
    }

    /// `deploy` in front, `tests` in the second tab, and another workspace.
    fn app(language: &str) -> App {
        let mut app = App::new(HERE.into(), Layout::new(Some(sid('a'))), Vec::new());
        app.speak(Messages::for_language(language));
        app.add_session(sid('a'), "deploy".into(), 56, 20);
        let pane = app.layout.new_tab("2");
        app.assign(pane, sid('b'), "tests".into(), 56, 20);
        app.layout.active_tab = 0;
        let workspace = |path: &str| Workspace {
            path: path.into(),
            title: None,
            running: 1,
        };
        app.set_workspaces(vec![workspace(HERE), workspace(THERE)]);
        app
    }

    fn rows(app: &App, size: (u16, u16)) -> Vec<String> {
        let mut terminal = Terminal::new(TestBackend::new(size.0, size.1)).unwrap();
        terminal.draw(|f| view::render(app, f)).unwrap();
        let buffer = terminal.backend().buffer().clone();
        let row = |y| (0..size.0).map(|x| buffer[(x, y)].symbol()).collect();
        (0..size.1).map(row).collect()
    }

    fn click(app: &mut App, text: &str, at: Instant) -> Vec<Effect> {
        let rows = rows(app, (80, 24));
        let row = rows.iter().rposition(|l| l.contains(text)).unwrap();
        let col = rows[row][..rows[row].rfind(text).unwrap()].chars().count();
        let event = MouseEvent {
            kind: MouseKind::Press(MouseButton::Left),
            col: u16::try_from(col).unwrap() + 1,
            row: u16::try_from(row).unwrap(),
            mods: 0,
        };
        app.on_mouse_at(event, AREA, at)
    }

    fn mark_of(app: &App, id: char) -> Option<Option<Mark>> {
        let all = app.terminals();
        all.iter().find(|t| t.id == sid(id)).map(|t| t.mark)
    }

    /// The service has last screens only in its memory: an empty pane alone would say nothing.
    #[test]
    fn a_last_screen_that_is_gone_says_so_and_an_empty_one_does_not() {
        for (language, first, rest) in [
            (
                "en",
                "Its last screen is gone: the local service",
                "[Start again]",
            ),
            (
                "tr",
                "Son ekranı artık yok: yerel servis onu",
                "[Yeniden başlat]",
            ),
        ] {
            let shows = |code: Option<i32>, bytes: &[u8]| {
                let mut app = app(language);
                app.expect_last_screen(&sid('a'), code);
                app.on_snapshot(&sid('a'), bytes);
                app.on_ended(&sid('a'), code);
                rows(&app, (80, 24))
            };
            for code in [None, Some(3)] {
                let shown = shows(code, b"");
                assert!(shown.concat().contains(first), "{shown:#?}");
                assert!(shown[22].contains(rest), "{shown:#?}");
            }
            // It wrote nothing, and what it said is there.
            for kept in [&b"\x1b[m\x1b[H\x1b[J"[..], b"refused"] {
                let shown = shows(Some(3), kept);
                assert!(!shown.concat().contains(first), "{shown:#?}");
                assert!(shown[22].contains(rest), "{shown:#?}");
            }
        }
        // Nor one that ended while it was looked at, or that still runs.
        let mut app = app("en");
        app.on_snapshot(&sid('a'), b"");
        assert!(!rows(&app, (80, 24)).concat().contains("last screen"));
        app.on_ended(&sid('a'), Some(0));
        assert!(!rows(&app, (80, 24)).concat().contains("last screen"));
    }

    #[test]
    fn a_gone_screen_is_told_whole_in_a_narrow_pane_and_covers_no_line_in_a_low_one() {
        let ended = |bytes: &[u8]| {
            let mut app = app("tr");
            app.expect_last_screen(&sid('a'), None);
            app.on_snapshot(&sid('a'), bytes);
            app
        };
        let mut app = ended(b"");
        let pane = app.focused_pane().unwrap();
        app.layout.split(pane, SplitDir::SideBySide).unwrap();
        let shown = rows(&app, (80, 24));
        let words = shown.join(" ");
        for word in ["Son ekranı", "yalnızca", "sürece", "saklar."] {
            assert!(words.contains(word), "{word}: {shown:#?}");
        }
        let (gone, kept) = (ended(b""), ended(b"\x1b[m\x1b[H\x1b[J"));
        let line = |app: &App, size| {
            let shown = rows(app, size);
            shown.into_iter().rfind(|l| l.contains("[Yeniden"))
        };
        assert!(line(&gone, (80, 4)).is_some());
        for size in (1..12).flat_map(|high| [(80, high), (30, high)]) {
            assert_eq!(line(&gone, size), line(&kept, size), "{size:?}");
        }
    }

    /// Nobody waits for one that ended well, and it does not look like one that goes on.
    #[test]
    fn a_terminal_that_ended_has_a_sign_of_its_own() {
        let mut app = app("en");
        app.on_ended(&sid('b'), Some(0));
        let shown = rows(&app, (80, 24));
        assert!(shown[0].contains("2 tests –"), "{}", shown[0]);
        assert!(shown.iter().any(|l| l.contains("– tests")), "{shown:#?}");
        assert!(shown.iter().any(|l| l.contains("· deploy")), "{shown:#?}");
        // An error nobody has seen says more.
        app.on_ended(&sid('a'), Some(3));
        app.layout.active_tab = 1;
        let shown = rows(&app, (80, 24)).concat();
        assert!(!shown.contains("– deploy"));
    }

    #[test]
    fn a_program_that_ended_says_how_and_offers_to_start_again_or_close() {
        for (language, line) in [
            ("en", " Ended, exit code 3  [Start again] Enter  [Close]━"),
            (
                "tr",
                " Bitti, çıkış kodu 3  [Yeniden başlat] Enter  [Kapat]━",
            ),
        ] {
            let mut app = app(language);
            app.on_output(&sid('a'), b"connection refused\r\n");
            assert!(!rows(&app, (80, 24)).concat().contains(line));
            app.on_ended(&sid('a'), Some(3));
            let shown = rows(&app, (80, 24));
            assert!(shown[22].contains(line), "{shown:#?}");
            assert!(shown[2].contains("connection refused"));
            assert!(!shown[1].contains('3'), "said once: {}", shown[1]);
            let wide = rows(&app, (120, 24));
            assert!(wide[22].contains("] Ctrl+B x ━"), "{}", wide[22]);
        }
    }

    #[test]
    fn enter_the_button_and_the_menu_start_the_same_program_again() {
        let mut app = app("en");
        let (pane, start) = (app.focused_pane().unwrap(), Instant::now());
        app.started_with(
            sid('a'),
            &told(&sid('a'), Some("deploy.exe"), &["--to", "test"]),
        );
        app.on_ended(&sid('a'), Some(3));
        let again = [Effect::StartAgain {
            pane,
            session: sid('a'),
            how: Again::FromTheStart,
        }];
        app.tick(start);
        let after = |ms| start + Duration::from_millis(ms);
        // What was typed or clicked as it ended was meant for the program.
        assert_eq!(app.on_keys_at(b"\r", AREA, after(100)), []);
        assert_eq!(click(&mut app, "[Start again]", after(100)), []);
        // Nor is the Enter behind letters: that is the end of a line.
        assert_eq!(app.on_keys_at(b"ls", AREA, after(900)), []);
        assert_eq!(app.on_keys_at(b"\r", AREA, after(900)), []);
        assert_eq!(app.on_keys_at(b"\r", AREA, after(1100)), again);
        assert_eq!(click(&mut app, "[Start again]", after(900)), again);
        app.on_keys(b"\x02m", AREA);
        assert!(rows(&app, (80, 24)).concat().contains("› Start again"));
        assert_eq!(app.on_keys(b"\r", AREA), again);
        assert_eq!(app.ended_name(pane).as_deref(), Some("deploy"));
        let program = app.endings.program(&sid('a')).unwrap();
        assert_eq!(program.args, ["--to", "test"]);
        assert_eq!(program.folder, PathBuf::from(HERE));
        assert_eq!(click(&mut app, "[Close]", after(900)), [Effect::SaveLayout]);
        assert_eq!(app.layout.tabs.len(), 1);
    }

    /// After a restart they would pile up. A conversation that can go on is kept.
    #[test]
    fn the_tabs_that_ended_are_closed_together() {
        const CLOSE: &str = "Close the 3 ended tabs";
        let four = || {
            let mut app = app("en");
            let pane = app.layout.new_tab("3");
            app.assign(pane, sid('c'), "server".into(), 56, 20);
            app.layout.new_tab("4");
            app.layout.active_tab = 0;
            app.on_ended(&sid('a'), None);
            app
        };
        let menu = |app: &mut App| {
            app.on_keys(b"\x02m", AREA);
            app.a_while_later(AREA);
            rows(app, (80, 24)).concat()
        };
        let mut app = four();
        assert!(
            menu(&mut app).contains("Close the 2 ended tabs"),
            "one is empty"
        );
        app.overlay = None;
        app.on_ended(&sid('b'), Some(3));
        assert!(menu(&mut app).contains(CLOSE));
        assert_eq!(click(&mut app, CLOSE, Instant::now()), [Effect::SaveLayout]);
        assert_eq!(app.layout.tabs.len(), 1);
        assert_eq!(app.terminal_in_focus(), Some(&sid('c')), "it runs");
        assert!(!menu(&mut app).contains("ended tabs"));

        // The command list has it wherever one is.
        let mut app = four();
        app.on_ended(&sid('b'), None);
        app.layout.active_tab = 2;
        app.on_keys(b"\x02 ", AREA);
        app.on_keys(b"close ended", AREA);
        assert!(rows(&app, (80, 24)).concat().contains(CLOSE));
        assert_eq!(app.on_keys(b"\r", AREA), [Effect::SaveLayout]);
        assert_eq!(app.terminal_in_focus(), Some(&sid('c')));

        let mut app = four();
        app.endings.told(&sid('b'), Some(Continues::Yes));
        app.on_ended(&sid('b'), None);
        assert!(menu(&mut app).contains("Close the 2 ended tabs"));
        // A single one has its own button.
        app.overlay = None;
        app.layout.close_tab(3);
        assert!(!menu(&mut app).contains("ended tabs"));
    }

    #[test]
    fn a_tool_goes_on_with_its_conversation_or_begins_a_new_one() {
        for (language, continues, line) in [
            (
                "en",
                Continues::Yes,
                " Ended, exit code 0  [Continue] Enter  [Start again]  [Close] Ctrl+B x ━",
            ),
            (
                "tr",
                Continues::Choose,
                " Bitti, çıkış kodu 0  [Devam et…] Enter  [Yeniden başlat]  [Kapat] Ctrl+B x ━",
            ),
        ] {
            let mut app = app(language);
            let pane = app.focused_pane().unwrap();
            let start = |how| {
                [Effect::StartAgain {
                    pane,
                    session: sid('a'),
                    how,
                }]
            };
            app.started_with(sid('a'), &told(&sid('a'), Some("claude"), &[]));
            // The service says so with the end: before, nothing was said in it yet.
            app.endings.told(&sid('a'), Some(continues));
            app.on_ended(&sid('a'), Some(0));
            let shown = rows(&app, (120, 24));
            assert!(shown[22].contains(line), "{}", shown[22]);
            assert_eq!(app.on_keys(b"\r", AREA), start(Again::GoingOn));
            let again = app.texts.get("tui.ended.again");
            let clicked = click(&mut app, &again, Instant::now());
            assert_eq!(clicked, start(Again::FromTheStart));
            app.on_keys(b"\x02m", AREA);
            assert_eq!(app.on_keys(b"\r", AREA), start(Again::GoingOn));
        }
        // Without a conversation there is only the start.
        let mut app = app("en");
        app.endings.told(&sid('a'), Some(Continues::No));
        app.on_ended(&sid('a'), Some(0));
        let shown = rows(&app, (120, 24));
        assert!(!shown[22].contains("Continue"), "{}", shown[22]);
    }

    /// A service from before it told the program: only what was started here is known.
    #[test]
    fn a_tool_started_here_comes_back_with_an_old_service_too() {
        let mut app = app("en");
        let pane = app.focused_pane().unwrap();
        let what = What::Tool(Provider::OpenCode);
        app.started.insert(sid('a'), what);
        app.started_with(sid('a'), &told(&sid('a'), None, &[]));
        app.on_ended(&sid('a'), None);
        assert!(rows(&app, (80, 24))[22].contains(" Ended  [Start again] "));
        assert_eq!(app.on_keys(b"\r", AREA), [Effect::Start { pane, what }]);
    }

    #[test]
    fn the_line_fits_where_there_is_little_room() {
        let mut app = app("en");
        let pane = app.focused_pane().unwrap();
        app.layout.split(pane, SplitDir::SideBySide);
        app.on_ended(&sid('a'), Some(3));
        // Beside another pane, and without the keyboard: its keys would go elsewhere.
        let shown = rows(&app, (130, 24));
        assert!(
            shown[22].contains(" Ended, exit code 3  [Start again] [Close] "),
            "{}",
            shown[22]
        );
        assert!(!shown[22].contains("Enter"));
        let shown = rows(&app, (80, 24));
        assert!(shown[22].contains("[Start again] [Close]") && !shown[22].contains("Ended"));
        assert!(shown[1].contains("ended (3)"), "{}", shown[1]);
        // The smallest terminals have no border.
        app.layout.tabs[0].focus = pane;
        let shown = rows(&app, (18, 6));
        assert!(shown[4].starts_with("[Start again]"), "{shown:#?}");
        app.endings.told(&sid('a'), Some(Continues::Yes));
        let shown = rows(&app, (18, 6));
        assert!(shown[4].starts_with("[Continue]"), "{shown:#?}");
        let shown = rows(&app, (80, 24));
        let least = "[Continue] [Start again]";
        assert!(shown[22].contains(least), "{}", shown[22]);
        for (width, height) in [(1, 1), (5, 3), (18, 2), (40, 8)] {
            rows(&app, (width, height));
        }
    }

    #[test]
    fn an_error_nobody_saw_is_a_sign_and_no_message() {
        let mut app = app("en");
        let now = Instant::now();
        app.on_ended(&sid('b'), Some(1));
        app.on_ended(&sid('a'), Some(1));
        app.tick(now);
        assert_eq!(mark_of(&app, 'a'), Some(None), "it is on the screen");
        assert_eq!(mark_of(&app, 'b'), Some(Some(Mark::Failed)));
        let screen = rows(&app, (80, 24));
        assert!(
            screen.iter().any(|l| l.starts_with("  ✗ tests")),
            "{screen:#?}"
        );
        assert!(screen[0].contains("2 tests ✗"), "{}", screen[0]);
        assert!(!screen.concat().contains("ended with an error"));
        // Looking at it is enough, and it stays seen when the workspace is opened again.
        app.layout.active_tab = 1;
        app.tick(now);
        app.layout.active_tab = 0;
        app.on_ended(&sid('b'), Some(1));
        app.tick(now);
        assert_eq!(mark_of(&app, 'b'), Some(None));
        // Who ends it knows.
        let mut ending = self::app("en");
        let mut effects = Vec::new();
        ending.act(Action::Terminate(sid('b')), AREA, &mut effects);
        ending.on_ended(&sid('b'), Some(1));
        ending.tick(now);
        assert_eq!(mark_of(&ending, 'b'), Some(None));
        // Without an error there is nothing to tell.
        let mut quiet = self::app("en");
        quiet.on_ended(&sid('b'), Some(0));
        quiet.tick(now);
        assert_eq!(mark_of(&quiet, 'b'), Some(None));
    }

    #[test]
    fn an_error_in_another_workspace_leads_there_and_to_its_last_screen() {
        let mut app = app("en");
        let there = |app: &mut App, id, code| {
            app.ended_elsewhere((&sid(id), "build".into()), THERE.into(), code);
        };
        there(&mut app, 'c', Some(0));
        there(&mut app, 'd', None);
        assert_eq!((mark_of(&app, 'c'), mark_of(&app, 'd')), (None, None));
        there(&mut app, 'e', Some(2));
        assert_eq!(mark_of(&app, 'e'), Some(Some(Mark::Failed)));
        let open = Effect::OpenWorkspace { path: THERE.into() };
        assert_eq!(click(&mut app, "build", Instant::now()), [open]);
        // No pane of that workspace shows it, so it gets a tab.
        app.switch(THERE.into(), Layout::new(None));
        let attach = Effect::Attach {
            session: sid('e'),
            alias: "build".into(),
        };
        assert_eq!(app.arrive(), [Effect::SaveLayout, attach]);
        app.add_session(sid('e'), "build".into(), 56, 20);
        app.on_ended(&sid('e'), Some(2));
        app.tick(Instant::now());
        assert_eq!(mark_of(&app, 'e'), Some(None));
        assert_eq!(app.layout.active_tab, 1);
    }

    /// It is drawn in the size it had; in a smaller pane its last rows are the ones to see.
    #[test]
    fn a_last_screen_keeps_its_end_in_a_smaller_pane() {
        let mut app = app("en");
        app.fit_sessions(AREA);
        app.expect_last_screen(&sid('a'), Some(3));
        app.on_resized(&sid('a'), (100, 40), false);
        let lines: Vec<String> = (1..=30).map(|n| format!("\x1b[{n};1Hline {n}")).collect();
        app.on_snapshot(&sid('a'), lines.concat().as_bytes());
        app.on_ended(&sid('a'), Some(3));
        let shown = rows(&app, (80, 24));
        assert!(shown[21].contains("line 30"), "{shown:#?}");
        assert!(shown[2].contains("line 11"), "{shown:#?}");
        app.sessions
            .get_mut(&sid('a'))
            .unwrap()
            .parser
            .screen_mut()
            .set_scrollback(10);
        assert!(
            rows(&app, (80, 24))[2].contains("line 1 "),
            "the wheel finds the rest"
        );
        assert_eq!(
            app.fit_sessions(Rect::new(0, 0, 80, 20)),
            [],
            "nobody to tell"
        );
        assert!(rows(&app, (80, 20))[17].contains("line 30"));
    }
}
