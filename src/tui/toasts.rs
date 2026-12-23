//! Short messages over the panes: an agent finished or needs you, a closed pane's program goes
//! on, sharing ended, something failed. They hold names only, never a text of a question, an
//! answer or a screen (WR-UI-09), take no key and go away by themselves.

use std::time::{Duration, Instant};

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};
use weavr_types::SessionId;

use super::app::{App, Effect, Notice, collect_sessions};
use super::hits::{clip, contains, width};
use super::keys::MouseButton;
use super::tree::ENDED;
use super::view::stage_style;
use super::watch::{Mark, News, Sample};

/// How long a message stays, and one about something that failed.
const STAYS: Duration = Duration::from_secs(6);
const FAILURE_STAYS: Duration = Duration::from_secs(12);
/// Clicks on a message that has just appeared under the mouse do nothing for this long.
const SETTLE: Duration = Duration::from_millis(500);
/// Messages at a time, and rows under which there is one.
const MOST: usize = 3;
const LOW: u16 = 16;
/// Columns under which a message says nothing useful.
const LEAST: u16 = 20;
/// What removes a message, at its end.
const CROSS: &str = " × ";

/// What a click on a message opens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Opens {
    /// A question asked here that ended.
    Asked(String),
    /// A teammate's question that was answered here.
    Question(String),
    /// A question that could not be sent.
    Unsent(u64),
    /// All of a text that the message may have no room for.
    Text(String),
    /// Terminals that got a tab behind, with their names; the first one is shown.
    New(Vec<(SessionId, String)>),
}

impl Toast {
    fn tells_of(&self, id: &str) -> bool {
        matches!(&self.opens, Some(Opens::Asked(asked)) if asked == id)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Toast {
    /// The terminal it is about: a click goes there.
    about: Option<SessionId>,
    opens: Option<Opens>,
    mark: Option<Mark>,
    text: String,
    since: Instant,
    /// Time it is still to be seen; a window over it stops the clock.
    left: Duration,
}

#[derive(Debug, Default)]
pub struct Toasts {
    /// The newest first.
    list: Vec<Toast>,
    last: Option<Instant>,
}

/// A message on the screen: its row, its text and the place of the cross.
struct Shown {
    index: usize,
    row: Rect,
    text: String,
    cross: Rect,
}

impl App {
    /// Takes the latest look at the agents; `true` when the bell should ring for it.
    pub fn agents_seen(&mut self, samples: Vec<Sample>, now: Instant) -> bool {
        let news = self.agents.observe(samples);
        self.name_agents();
        for (session, news) in &news {
            let Ok(id) = SessionId::parse(session) else {
                continue;
            };
            if self.settings.no_messages || self.terminal_in_focus() == Some(&id) {
                continue;
            }
            if *news == News::Finished && self.questions.about(session) {
                continue;
            }
            let (key, mark) = match news {
                News::Finished => ("tui.toast.finished", Mark::Done),
                News::NeedsYou => ("tui.toast.needs_you", Mark::Waiting),
            };
            let Some(terminal) = self.terminals().into_iter().find(|t| t.id == id) else {
                continue;
            };
            let mut text = self.texts.fmt(key, &[("name", &terminal.name)]);
            if terminal.workspace != Some(self.open_workspace()) {
                text = format!("{text} · {}", terminal.place);
            }
            self.toast(Some(id), Some(mark), text, STAYS, now);
        }
        !news.is_empty()
    }

    fn toast(
        &mut self,
        about: Option<SessionId>,
        mark: Option<Mark>,
        text: String,
        left: Duration,
        since: Instant,
    ) {
        let list = &mut self.toasts.list;
        list.retain(|t| t.about != about || (about.is_none() && t.text != text));
        let toast = Toast {
            about,
            opens: None,
            mark,
            text,
            since,
            left,
        };
        list.insert(0, toast);
        list.truncate(MOST);
    }

    /// Says something that nobody has to act on; in the status bar when messages are off.
    pub(super) fn say(&mut self, text: String) {
        self.say_for(None, text, STAYS);
    }

    pub(super) fn say_failed(&mut self, text: String) {
        self.say_for(None, text, FAILURE_STAYS);
    }

    fn say_for(&mut self, about: Option<SessionId>, text: String, left: Duration) {
        if self.settings.no_messages {
            self.notice = Some(Notice::Text(text));
        } else {
            self.toast(about, None, text, left, Instant::now());
        }
    }

    /// How a question asked here stands, in place of what was said about it before: a click
    /// opens it.
    pub(super) fn say_asked(&mut self, id: String, text: String) {
        self.forget_answer_toast(&id);
        self.say_to_open(Opens::Asked(id), text);
    }

    /// A message that a click opens something with.
    pub(super) fn say_to_open(&mut self, opens: Opens, text: String) {
        self.say_for(None, text.clone(), FAILURE_STAYS);
        let mut list = self.toasts.list.iter_mut();
        if let Some(toast) = list.find(|t| t.about.is_none() && t.text == text) {
            toast.opens = Some(opens);
        }
    }

    pub(super) fn forget_answer_toast(&mut self, id: &str) {
        self.toasts.list.retain(|t| !t.tells_of(id));
    }

    /// Whether a message on the screen says how the question asked here ended.
    pub(super) fn tells_of(&self, id: &str) -> bool {
        self.toasts.list.iter().any(|t| t.tells_of(id))
    }

    pub(super) fn has_toast_to(&self, opens: &Opens) -> bool {
        let mut list = self.toasts.list.iter();
        list.any(|t| t.opens.as_ref() == Some(opens))
    }

    pub(super) fn forget_toast_to(&mut self, opens: &Opens) {
        self.toasts.list.retain(|t| t.opens.as_ref() != Some(opens));
    }

    /// These terminals were opened elsewhere and got a tab behind: one message for all of them,
    /// and a click or the key for what needs you shows the first.
    pub(super) fn say_opened(&mut self, mut new: Vec<(SessionId, String)>) {
        if new.is_empty() {
            return;
        }
        if self.settings.no_messages {
            let names: Vec<&str> = new.iter().map(|(_, name)| name.as_str()).collect();
            let names = names.join(", ");
            let text = self.texts.fmt("tui.status.opened", &[("names", &names)]);
            self.notice = Some(Notice::Text(text));
            return;
        }
        let mut old = Vec::new();
        self.toasts.list.retain_mut(|t| match &mut t.opens {
            Some(Opens::New(all)) => {
                old.append(all);
                false
            }
            _ => true,
        });
        new.extend(old);
        let text = self.opened_text(&new);
        self.say_to_open(Opens::New(new), text);
    }

    fn opened_text(&self, new: &[(SessionId, String)]) -> String {
        let name = new.first().map_or("", |(_, name)| name);
        match new.len() {
            1 => self.texts.fmt("tui.toast.opened", &[("name", name)]),
            all => {
                let count = (all - 1).to_string();
                let words = [("name", name), ("count", count.as_str())];
                self.texts.fmt("tui.toast.opened_more", &words)
            }
        }
    }

    /// Takes the terminals from that message that were gone to or closed since.
    fn prune_opened(&mut self) {
        let here = self.terminal_in_focus().cloned();
        let mut list = std::mem::take(&mut self.toasts.list);
        list.retain_mut(|toast| {
            let Some(Opens::New(new)) = &mut toast.opens else {
                return true;
            };
            let before = new.len();
            new.retain(|(id, _)| here.as_ref() != Some(id) && self.pane_of(id).is_some());
            if !new.is_empty() && new.len() != before {
                toast.text = self.opened_text(new);
            }
            !new.is_empty()
        });
        self.toasts.list = list;
    }

    /// Those terminals, the one that a click shows first.
    fn opened(&self) -> impl Iterator<Item = &SessionId> {
        let lists = self.toasts.list.iter().filter_map(|t| match &t.opens {
            Some(Opens::New(new)) => Some(new),
            _ => None,
        });
        lists.flatten().map(|(id, _)| id)
    }

    /// The program of a pane that was closed goes on: says so, and a click brings it back.
    pub(super) fn say_goes_on(&mut self, id: SessionId) {
        let name = self.name_of(&id).unwrap_or_default();
        let text = self.texts.fmt("tui.toast.goes_on", &[("name", name)]);
        self.say_for(Some(id), text, STAYS);
    }

    /// Lets time pass for the messages that can be seen.
    pub(super) fn age_toasts(&mut self, now: Instant) {
        let last = self.toasts.last.replace(now).unwrap_or(now);
        if self.overlay.is_some() || self.help {
            return;
        }
        self.prune_opened();
        let passed = now.saturating_duration_since(last);
        let here = self.terminal_in_focus().cloned();
        self.toasts.list.retain_mut(|t| {
            t.left = t.left.saturating_sub(passed);
            // Whoever is there already sees it.
            !t.left.is_zero() && (here.is_none() || t.about != here)
        });
    }

    /// The messages one below the other at the top right of the panes, where nothing else is.
    fn toasts_shown(&self, area: Rect) -> Vec<Shown> {
        let panes = self.panes(area);
        if self.overlay.is_some() || self.help || panes.width < LEAST + 2 {
            return Vec::new();
        }
        let card = self.card(area).map(|c| c.outer);
        let offer = self.offer_rect(area);
        let taken = [card, self.note_rect(area), self.welcome_rect(area), offer];
        let most = if area.height < LOW { 1 } else { MOST };
        let mut y = panes.y + 1;
        let mut shown = Vec::new();
        let next = self.next_wanting();
        for (index, toast) in self.toasts.list.iter().take(most).enumerate() {
            let mut text = toast.text.clone();
            // The key is named only while it leads there.
            let leads = match &toast.opens {
                Some(Opens::New(new)) => new.first().map(|(id, _)| id),
                _ => toast.about.as_ref().filter(|_| toast.mark.is_some()),
            };
            if leads.is_some() && leads == next.as_ref() {
                text.push_str(" · Ctrl+B g");
            }
            let sign = toast.mark.map_or(0, |_| 2);
            let room = panes.width - 2;
            let text = clip(&text, room.saturating_sub(sign + 1 + width(CROSS)));
            let wide = width(&text) + sign + 1 + width(CROSS);
            let x = panes.right() - 1 - wide;
            let mut row = Rect::new(x, y, wide, 1);
            while let Some(over) = taken.iter().flatten().find(|r| r.intersects(row)) {
                row.y = over.bottom();
            }
            if row.y + 1 >= panes.bottom() {
                break;
            }
            y = row.y + 1;
            let cross = Rect::new(row.right() - width(CROSS), row.y, width(CROSS), 1);
            shown.push(Shown {
                index,
                row,
                text,
                cross,
            });
        }
        shown
    }

    pub(super) fn render_toasts(&self, frame: &mut Frame<'_>, area: Rect) {
        for shown in self.toasts_shown(area) {
            let toast = &self.toasts.list[shown.index];
            let sign = toast.mark.map(|m| format!("{} ", m.symbol()));
            let line = Line::from(vec![
                Span::raw(" "),
                Span::styled(
                    sign.unwrap_or_default(),
                    stage_style(toast.mark, &self.theme),
                ),
                Span::raw(shown.text),
                Span::styled(CROSS, self.theme.accent()),
            ]);
            frame.render_widget(Clear, shown.row);
            frame.render_widget(Paragraph::new(line).style(self.theme.raised()), shown.row);
        }
    }

    /// Whether the press was on a message: it goes to its terminal, the cross removes it.
    pub(super) fn press_on_toast(
        &mut self,
        button: MouseButton,
        area: Rect,
        (col, row): (u16, u16),
        effects: &mut Vec<Effect>,
    ) -> bool {
        let shown = self.toasts_shown(area);
        let Some(hit) = shown.iter().find(|s| contains(s.row, col, row)) else {
            return false;
        };
        let there = self
            .event_time
            .saturating_duration_since(self.toasts.list[hit.index].since);
        if button != MouseButton::Left || there < SETTLE {
            return true;
        }
        let toast = self.toasts.list.remove(hit.index);
        if contains(hit.cross, col, row) {
            return true;
        }
        match (toast.opens, toast.about) {
            (Some(Opens::Asked(id)), _) => self.read_answer(id, effects),
            (Some(Opens::Question(id)), _) => self.read_question(Some(&id)),
            (Some(Opens::Unsent(key)), _) => self.open_unsent(key),
            (Some(Opens::Text(text)), _) => self.show_text(text),
            (Some(Opens::New(mut new)), _) => {
                let (id, _) = new.remove(0);
                self.go_to(&id, effects);
                self.say_opened(new);
            }
            (None, Some(id)) => self.go_to(&id, effects),
            (None, None) => {}
        }
        true
    }

    /// The terminals that wait for you, then the finished ones, each in the column's order, and
    /// last those a message on the screen says are new.
    fn wanting(&self) -> Vec<SessionId> {
        let all = self.terminals();
        let with = |mark| all.iter().filter(move |t| t.mark == Some(mark));
        let ids = with(Mark::Waiting).chain(with(Mark::Done));
        let mut ids: Vec<SessionId> = ids.map(|t| t.id.clone()).collect();
        for id in self.opened().filter(|id| self.pane_of(id).is_some()) {
            if !ids.contains(id) {
                ids.push(id.clone());
            }
        }
        ids
    }

    /// Where the key for it goes from here: the next one, and around.
    fn next_wanting(&self) -> Option<SessionId> {
        let all = self.wanting();
        let here = self.terminal_in_focus();
        let at = all.iter().position(|id| Some(id) == here);
        let next = match at {
            Some(at) => all.get((at + 1) % all.len()),
            None => all.first(),
        };
        next.filter(|id| Some(*id) != here).cloned()
    }

    pub(super) fn go_to_wanting(&mut self, effects: &mut Vec<Effect>) {
        match self.next_wanting() {
            Some(id) => {
                self.go_to(&id, effects);
                self.prune_opened();
            }
            None => self.notice = Some(Notice::Text(self.texts.get("tui.toast.nothing"))),
        }
    }

    /// What the status bar says of the other terminals: how many need you, or else how many
    /// have finished.
    pub(super) fn wanting_text(&self) -> Option<String> {
        let all = self.terminals();
        let here = self.terminal_in_focus();
        let count = |mark| {
            let others = all.iter().filter(|t| Some(&t.id) != here);
            others.filter(|t| t.mark == Some(mark)).count()
        };
        let (key, count) = match (count(Mark::Waiting), count(Mark::Done)) {
            (0, 0) => return None,
            (0, finished) => ("tui.status.finished", finished),
            (1, _) => ("tui.status.needs_one", 1),
            (n, _) => ("tui.status.needs", n),
        };
        Some(self.texts.fmt(key, &[("count", &count.to_string())]))
    }

    /// The most pressing sign of a tab with an agent in it, or a space for one; also that a
    /// program in it ended with an error, or that all of them ended.
    pub(super) fn tab_sign(&self, index: usize) -> Option<(char, Option<Mark>)> {
        let mut shown = Vec::new();
        collect_sessions(&self.layout.tabs.get(index)?.root, &mut shown);
        let failed = shown.iter().filter(|id| self.endings.has_failed(id));
        let failed: Vec<Option<Mark>> = failed.map(|_| Some(Mark::Failed)).collect();
        let agents = shown.iter().filter_map(|id| self.agents.of(id.as_str()));
        let marks: Vec<Option<Mark>> = agents.map(|a| a.mark).chain(failed).collect();
        let Some(mark) = marks.iter().max().copied() else {
            let ended = |id: &&SessionId| self.sessions.get(id).is_some_and(|s| s.ended.is_some());
            return (!shown.is_empty() && shown.iter().all(ended)).then_some((ENDED, None));
        };
        Some((mark.map_or(' ', Mark::symbol), mark))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use weavr_types::{Layout, Stage, workspace_key};

    use super::super::app::Workspace;
    use super::super::hits::Target;
    use super::super::keys::{MouseEvent, MouseKind};
    use super::super::view;
    use super::super::watching::questions_in;
    use super::*;
    use crate::messages::Messages;

    const AREA: Rect = Rect::new(0, 0, 80, 24);
    const HERE: &str = "C:/code/shop-api";
    const THERE: &str = "C:/code/shop-web";

    fn sid(c: char) -> SessionId {
        SessionId::parse(&format!("ses_{}", c.to_string().repeat(32))).unwrap()
    }

    /// `api` in front, `tests` in the second tab; `cart` in another workspace.
    fn app() -> App {
        let mut app = App::new(HERE.into(), Layout::new(Some(sid('a'))), Vec::new());
        app.add_session(sid('a'), "api".into(), 56, 20);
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

    fn sample(session: char, folder: &str, alias: &str, stage: Stage) -> Sample {
        Sample {
            session: sid(session).to_string(),
            workspace: workspace_key(std::path::Path::new(folder)),
            folder: folder.into(),
            alias: alias.into(),
            agent: "Claude Code".into(),
            stage: Some(stage),
            background: Some(Vec::new()),
        }
    }

    /// The three agents at these stages, long enough to be sure; how often the bell rang.
    fn stages(app: &mut App, [a, b, c]: [Stage; 3], now: Instant) -> usize {
        let all = || {
            vec![
                sample('a', HERE, "api", a),
                sample('b', HERE, "tests", b),
                sample('c', THERE, "cart", c),
            ]
        };
        (0..2).filter(|_| app.agents_seen(all(), now)).count()
    }

    fn rows(app: &App, (cols, rows): (u16, u16)) -> Vec<String> {
        let mut terminal = Terminal::new(TestBackend::new(cols, rows)).unwrap();
        terminal.draw(|f| view::render(app, f)).unwrap();
        let cells = terminal.backend().buffer().content().to_vec();
        let row = |r: &[ratatui::buffer::Cell]| r.iter().map(|c| c.symbol()).collect();
        cells.chunks(usize::from(cols)).map(row).collect()
    }

    fn texts(app: &App) -> Vec<String> {
        app.toasts.list.iter().map(|t| t.text.clone()).collect()
    }

    fn press(app: &mut App, text: &str, at: Instant) -> Vec<Effect> {
        let screen = rows(app, (AREA.width, AREA.height));
        let row = screen.iter().position(|l| l.contains(text));
        let row = row.unwrap_or_else(|| panic!("no {text}: {screen:#?}"));
        let col = screen[row].split(text).next().unwrap().chars().count() + 1;
        let press = MouseEvent {
            kind: MouseKind::Press(MouseButton::Left),
            col: u16::try_from(col).unwrap(),
            row: u16::try_from(row).unwrap(),
            mods: 0,
        };
        app.on_mouse_at(press, AREA, at)
    }

    use Stage::{Idle, Tool, Waiting};

    #[test]
    fn an_agent_that_finishes_in_another_tab_says_so_once() {
        let mut app = app();
        let now = Instant::now();
        assert_eq!(stages(&mut app, [Tool, Tool, Tool], now), 0);
        assert_eq!(stages(&mut app, [Tool, Idle, Tool], now), 1);
        assert_eq!(stages(&mut app, [Tool, Idle, Tool], now), 0);
        assert_eq!(texts(&app), ["tests finished"]);
        let screen = rows(&app, (80, 24));
        assert!(
            screen[2].contains(" ✓ tests finished · Ctrl+B g × ┃"),
            "{screen:#?}"
        );
        // The one in front is seen: only the bell.
        assert_eq!(stages(&mut app, [Idle, Idle, Tool], now), 1);
        assert_eq!(texts(&app).len(), 1);
        // A new message about a terminal takes the place of the last one.
        stages(&mut app, [Idle, Tool, Tool], now);
        assert_eq!(stages(&mut app, [Idle, Waiting, Waiting], now), 1);
        assert_eq!(
            texts(&app),
            ["cart needs you · shop-web", "tests needs you"]
        );
        // Only the one the key leads to names it.
        let screen = rows(&app, (80, 24));
        assert!(!screen[2].contains("Ctrl+B g"), "{}", screen[2]);
        assert!(
            screen[3].contains("tests needs you · Ctrl+B g"),
            "{}",
            screen[3]
        );
    }

    /// `ids` run in this folder; started elsewhere while a line is begun here.
    fn started(app: &mut App, ids: &[(char, &str)]) {
        let known = [('a', "api"), ('b', "tests")];
        let all = known.iter().chain(ids);
        let all = all.map(|(c, name)| (sid(*c), (*name).to_owned()));
        for effect in app.sync_running(all.collect()) {
            if let Effect::Attach { session, alias } = effect {
                app.add_session(session, alias, 56, 20);
            }
        }
    }

    #[test]
    fn a_terminal_that_got_a_tab_behind_is_told() {
        for language in ["en", "tr"] {
            let mut app = app();
            app.speak(Messages::for_language(language));
            let now = Instant::now();
            // What is there when the workspace opens is no news.
            started(&mut app, &[('c', "old")]);
            assert_eq!(texts(&app), [""; 0]);
            // Nor is one that is in front.
            started(&mut app, &[('c', "old"), ('d', "first")]);
            assert_eq!(texts(&app), [""; 0]);
            assert_eq!(app.terminal_in_focus(), Some(&sid('d')));

            app.on_keys(b"fix the", AREA);
            started(&mut app, &[('c', "old"), ('d', "first"), ('e', "deploy")]);
            assert_eq!(app.terminal_in_focus(), Some(&sid('d')));
            let one = match language {
                "en" => "deploy opened: click to show it",
                _ => "deploy açıldı: görmek için tıkla",
            };
            assert_eq!(texts(&app), [one]);
            let screen = rows(&app, (80, 24));
            let line = format!(" {one} · Ctrl+B g × ┃");
            assert!(screen[2].contains(&line), "{screen:#?}");
            // It takes no key.
            let effects = app.on_keys(b"x", AREA);
            assert!(
                matches!(&effects[..], [Effect::Input { session, .. }] if *session == sid('d'))
            );

            // The next ones join it.
            started(
                &mut app,
                &[
                    ('c', "old"),
                    ('d', "first"),
                    ('e', "deploy"),
                    ('f', "logs"),
                    ('0', "db"),
                ],
            );
            let three = match language {
                "en" => "logs and 2 more opened: click to show",
                _ => "logs ve 2 terminal daha açıldı: tıkla",
            };
            assert_eq!(texts(&app), [three]);
            let screen = rows(&app, (80, 24));
            let line = format!(" {three} · Ctrl+B g × ┃");
            assert!(screen[2].contains(&line), "{screen:#?}");

            // A click shows the first, and the others are still told.
            press(&mut app, "logs", now + Duration::from_secs(9));
            assert_eq!(app.terminal_in_focus(), Some(&sid('f')));
            app.tick(now + Duration::from_secs(9));
            assert_eq!(texts(&app).len(), 1);
            assert!(texts(&app)[0].starts_with("db "), "{:?}", texts(&app));
            // The key goes to the others, and then there is nothing left.
            app.on_keys(b"\x02g", AREA);
            assert_eq!(app.terminal_in_focus(), Some(&sid('0')));
            app.on_keys(b"\x02g", AREA);
            assert_eq!(app.terminal_in_focus(), Some(&sid('e')));
            app.tick(now + Duration::from_secs(10));
            assert_eq!(texts(&app), [""; 0]);
        }
    }

    /// Somebody else changed the tabs: that is no opening of the workspace.
    #[test]
    fn one_behind_is_told_after_the_layout_came_from_elsewhere() {
        for told_before in [false, true] {
            let mut app = app();
            started(&mut app, &[]);
            app.on_keys(b"fix the", AREA);
            let theirs = app.layout.clone();
            if told_before {
                started(&mut app, &[('e', "deploy")]);
            }
            app.follow(theirs);
            app.add_session(sid('a'), "api".into(), 56, 20);
            app.add_session(sid('b'), "tests".into(), 56, 20);
            app.tick(Instant::now());
            started(&mut app, &[('e', "deploy")]);
            assert_eq!(app.terminal_in_focus(), Some(&sid('a')));
            assert_eq!(texts(&app), ["deploy opened: click to show it"]);
        }
    }

    #[test]
    fn one_behind_is_told_in_the_bar_when_messages_are_off() {
        let mut app = app();
        app.settings.no_messages = true;
        started(&mut app, &[]);
        app.on_keys(b"fix the", AREA);
        started(&mut app, &[('e', "deploy"), ('f', "logs")]);
        assert_eq!(texts(&app), [""; 0]);
        let bar = app.status_bar(AREA).left.1;
        assert!(bar.contains("In new tabs: deploy, logs"), "{bar}");
    }

    /// The message was removed or its terminals were closed: the key does not lead there.
    #[test]
    fn what_is_told_no_more_is_not_gone_to() {
        for cross in [true, false] {
            let mut app = app();
            started(&mut app, &[]);
            app.on_keys(b"fix the", AREA);
            started(&mut app, &[('e', "deploy")]);
            let later = Instant::now() + Duration::from_secs(1);
            match cross {
                true => drop(press(&mut app, " × ", later)),
                false => {
                    app.layout.close_tab(2);
                    app.tick(later);
                }
            }
            assert_eq!(texts(&app), [""; 0]);
            app.on_keys(b"\x02g", AREA);
            assert_eq!(app.terminal_in_focus(), Some(&sid('a')));
        }
    }

    #[test]
    fn a_message_goes_by_itself_but_not_under_a_window() {
        let mut app = app();
        let now = Instant::now();
        let after = |seconds| now + Duration::from_secs(seconds);
        stages(&mut app, [Tool, Tool, Tool], now);
        stages(&mut app, [Tool, Idle, Tool], now);
        app.say_failed("No link.".into());
        app.tick(now);
        app.on_keys(b"\x02w", AREA);
        app.tick(after(20));
        assert_eq!(texts(&app).len(), 2, "nobody could read them");
        assert!(!rows(&app, (80, 24)).concat().contains("tests finished"));
        app.overlay = None;
        app.tick(after(25));
        assert_eq!(texts(&app).len(), 2);
        app.tick(after(27));
        assert_eq!(texts(&app), ["No link."]);
        app.tick(after(33));
        assert!(texts(&app).is_empty());
    }

    #[test]
    fn a_click_goes_there_and_the_cross_only_removes() {
        let mut app = app();
        let now = Instant::now();
        let later = now + SETTLE;
        stages(&mut app, [Tool, Tool, Tool], now);
        stages(&mut app, [Tool, Idle, Idle], now);
        assert_eq!(press(&mut app, "cart fin", now), [], "not meant yet");
        let there = Effect::OpenWorkspace { path: THERE.into() };
        assert_eq!(press(&mut app, "cart fin", later), [there]);
        press(&mut app, " × ", later);
        assert!(texts(&app).is_empty() && app.layout.active_tab == 0);
        stages(&mut app, [Tool, Tool, Tool], now);
        stages(&mut app, [Tool, Idle, Tool], now);
        press(&mut app, "tests fin", later);
        assert_eq!(app.layout.active_tab, 1);
    }

    /// The card of a question says itself how far the agent is with it.
    #[test]
    fn an_answered_question_is_told_once() {
        for (status, told) in [("running", 0), ("delivered", 1)] {
            let mut app = app();
            let now = Instant::now();
            let asked = serde_json::json!([{
                "request_id": "r1", "from": "elif", "from_device": "elif-pc", "alias": "tests",
                "session_id": sid('b').to_string(), "question": "Which port?",
                "status": status, "live": true, "draft": "8080",
            }]);
            stages(&mut app, [Idle, Tool, Idle], now);
            app.questions.update(&questions_in(&asked), now);
            assert!(app.questions.on_card().is_some());
            stages(&mut app, [Idle, Idle, Idle], now);
            assert_eq!(app.toasts.list.len(), told, "{status}");
        }
    }

    /// A question does not keep the need of an own agent from the status bar.
    #[test]
    fn a_question_and_a_waiting_agent_are_both_told_where_there_is_room() {
        let mut app = app();
        let now = Instant::now();
        stages(&mut app, [Idle, Idle, Waiting], now);
        let asked = serde_json::json!([{
            "request_id": "r1", "from": "elif", "from_device": "elif-pc", "alias": "api",
            "session_id": sid('a').to_string(), "question": "Which port?", "status": "delivered",
        }]);
        app.questions.update(&questions_in(&asked), now);
        let bar = |cols| rows(&app, (cols, 35)).pop().unwrap();
        let both = ["1 question waits: Ctrl+B q", "1 needs you: Ctrl+B g"];
        assert!(both.iter().all(|t| bar(140).contains(t)), "{}", bar(140));
        assert!(
            bar(80).contains(both[0]) && !bar(80).contains(both[1]),
            "{}",
            bar(80)
        );
    }

    #[test]
    fn the_key_goes_to_those_that_wait_then_to_the_finished_and_around() {
        let mut app = app();
        let now = Instant::now();
        app.on_keys(b"\x02g", AREA);
        assert!(rows(&app, (120, 35))[34].contains("Nothing needs you."));
        stages(&mut app, [Tool, Tool, Tool], now);
        assert_eq!(app.wanting_text(), None);
        stages(&mut app, [Tool, Idle, Waiting], now);
        assert_eq!(app.wanting_text().unwrap(), "1 needs you: Ctrl+B g");
        let there = Effect::OpenWorkspace { path: THERE.into() };
        assert_eq!(app.on_keys(b"\x02g", AREA), [there]);
        stages(&mut app, [Waiting, Idle, Tool], now);
        assert_eq!(app.wanting_text().unwrap(), "1 finished: Ctrl+B g");
        let bar = |app: &App, cols| rows(app, (cols, 24)).pop().unwrap();
        assert!(bar(&app, 80).starts_with(" 2 running · 1 finished: Ctrl+B g  "));
        app.on_keys(b"\x02g", AREA);
        assert_eq!(app.layout.active_tab, 1);
        app.on_keys(b"\x02g", AREA);
        assert_eq!(app.layout.active_tab, 0, "around");
    }

    #[test]
    fn a_tab_shows_the_sign_of_its_agent_without_moving_the_others() {
        let mut app = app();
        let now = Instant::now();
        stages(&mut app, [Tool, Tool, Tool], now);
        let top = |app: &App| rows(app, (80, 24))[0].clone();
        let places = |app: &App| {
            app.tab_bar(AREA)
                .iter()
                .map(|(r, _)| *r)
                .collect::<Vec<_>>()
        };
        assert!(top(&app).contains("2 tests … "), "{}", top(&app));
        let before = places(&app);
        stages(&mut app, [Tool, Idle, Tool], now);
        assert!(top(&app).contains("2 tests ✓ "), "{}", top(&app));
        app.agents.looked_at(sid('b').as_str());
        assert!(top(&app).contains("2 tests   "), "{}", top(&app));
        assert_eq!(places(&app), before);
    }

    #[test]
    fn without_messages_the_bell_still_rings_and_the_bar_says_the_rest() {
        let mut app = app();
        let now = Instant::now();
        app.settings.no_messages = true;
        stages(&mut app, [Tool, Tool, Tool], now);
        assert_eq!(stages(&mut app, [Tool, Idle, Tool], now), 1);
        app.say_failed("No link.".into());
        assert!(texts(&app).is_empty());
        assert!(rows(&app, (80, 24))[23].contains("No link."));
    }

    #[test]
    fn a_closed_panes_program_is_brought_back_with_a_click() {
        let mut app = app();
        app.on_keys(b"\x02x", AREA);
        assert_eq!(texts(&app), ["api keeps running"]);
        assert!(app.pane_of(&sid('a')).is_none());
        press(&mut app, "api keeps", Instant::now() + SETTLE);
        assert!(app.pane_of(&sid('a')).is_some());
    }

    #[test]
    fn messages_lie_on_nothing_else() {
        let now = Instant::now();
        for language in ["en", "tr"] {
            for size in [(120, 35), (80, 24), (56, 16), (40, 15), (24, 8)] {
                let mut app = app();
                app.speak(Messages::for_language(language));
                let asked = serde_json::json!([{
                    "request_id": "r1", "status": "delivered", "from": "elif",
                    "from_device": "elif-pc", "alias": "api",
                    "question": "Does the refund endpoint accept partial amounts?",
                }]);
                app.questions.update(&questions_in(&asked), now);
                app.browser_forgotten("Chrome is forgotten.".into());
                for n in 0..4 {
                    app.say(format!("{n} {}", "long ".repeat(20)));
                }
                let area = Rect::new(0, 0, size.0, size.1);
                let shown = app.toasts_shown(area);
                let at = format!("{language} {size:?}");
                assert!(shown.len() <= if size.1 < LOW { 1 } else { 3 }, "{at}");
                let others = [app.card(area).map(|c| c.outer), app.note_rect(area)];
                let mut end = 0;
                for s in &shown {
                    assert!(s.row.y >= end, "{at}");
                    end = s.row.bottom();
                    assert!(
                        others.iter().flatten().all(|r| !r.intersects(s.row)),
                        "{at}"
                    );
                    assert_eq!(s.row.intersection(app.panes(area)), s.row, "{at}");
                }
                rows(&app, size);
            }
        }
    }

    #[test]
    fn the_buttons_of_the_question_card_are_not_covered() {
        let mut app = app();
        let asked = serde_json::json!([{
            "request_id": "r1", "status": "delivered", "from": "elif", "question": "Kısmi iade?",
        }]);
        app.questions.update(&questions_in(&asked), Instant::now());
        app.say("x".into());
        let row = app.toasts_shown(AREA)[0].row;
        let card = app.card(AREA).unwrap();
        assert_eq!(row.y, card.outer.bottom());
        assert!(
            card.buttons
                .iter()
                .all(|b| matches!(b.2, Target::Question(_)))
        );
    }
}
