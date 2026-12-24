//! A line that was begun in a terminal: what happens elsewhere does not take the rest of it to
//! another one.

use std::time::Duration;

use weavr_types::{Layout, PaneId, SessionId};

use super::app::App;
use super::watch::Mark;

const PASTED: &[u8] = b"\x1b[200~";
/// The arrow up: a shell puts an earlier command into the line.
const RECALLED: [&[u8]; 2] = [b"\x1b[A", b"\x1bOA"];

/// Why what is typed has no terminal to go to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gone {
    /// The pane was closed elsewhere.
    Closed,
    /// The program that was asked for did not start.
    NotStarted,
}

#[derive(Debug, Default)]
pub struct Begun {
    /// The terminal that got letters since the last Enter in it.
    line: Option<SessionId>,
    /// The keys go nowhere until the person says where, and why.
    pub(super) gone: Option<Gone>,
    /// Letters stood where a program ended, or were typed there: the Enter behind them is theirs.
    rest: bool,
    /// Typed for a program that is about to start in the pane.
    early: Vec<(PaneId, Vec<u8>)>,
}

/// A program that ends this soon after a key ended by it, as a pager does with `q`.
const BY_THE_KEY: Duration = Duration::from_millis(500);

/// Whether a line is open after `bytes`; `None` when they leave it as it is, like the other arrows.
fn open_after(bytes: &[u8]) -> Option<bool> {
    if RECALLED.contains(&bytes) {
        return Some(true);
    }
    if bytes.starts_with(b"\x1b") && !bytes.starts_with(PASTED) {
        return (bytes.len() == 1).then_some(false);
    }
    match bytes.last()? {
        // Enter, and what gives up a line: Ctrl+C, Ctrl+D and Ctrl+U.
        b'\r' | b'\n' | 0x03 | 0x04 | 0x15 => Some(false),
        0x20..=0x7e | 0x80.. => Some(true),
        _ => None,
    }
}

impl App {
    /// `bytes` went to `session`.
    pub(super) fn line_goes_on(&mut self, session: &SessionId, bytes: &[u8]) {
        match open_after(bytes) {
            Some(true) => self.begun.line = Some(session.clone()),
            Some(false) => self.begun.line = None,
            None => {}
        }
    }

    /// Whether a line stands open in the terminal in use.
    pub(super) fn line_is_open(&self) -> bool {
        self.begun.line.is_some() && self.begun.line == self.running_session_in_focus()
    }

    /// Whether an Enter in the terminal in use would do something there: run what stands in its
    /// line, or answer an agent that asks.
    pub(super) fn enter_does_something(&self) -> bool {
        let id = self.terminal_in_focus();
        let asks = |id: &SessionId| self.agents.mark(id.as_str()) == Some(Mark::Waiting);
        self.line_is_open() || id.is_some_and(asks)
    }

    /// The program in `session` ended: a line that stood there has still its Enter to come.
    pub(super) fn line_is_cut(&mut self, session: &SessionId) {
        let by_the_key = self.typed_at.is_some_and(|at| at.elapsed() < BY_THE_KEY);
        if self.line_is_open() && self.begun.line.as_ref() == Some(session) && !by_the_key {
            self.begun.rest = true;
        }
    }

    /// The person ended the program in `session` themselves: nothing more comes of its line.
    pub(super) fn line_is_given_up(&mut self, session: &SessionId) {
        if self.begun.line.as_ref() == Some(session) {
            self.begun.line = None;
        }
    }

    /// Whether the person is in the middle of a line, also where its program or pane is gone.
    pub(super) fn is_within_a_line(&self) -> bool {
        self.line_is_open() || self.begun.gone.is_some() || self.begun.rest
    }

    /// The person clicked or gave a command: what comes next is for where they are then.
    pub(super) fn line_is_left(&mut self) {
        (self.begun.gone, self.begun.rest) = (None, false);
    }

    /// Whether the keys go nowhere until the person says where.
    pub(super) fn is_nowhere(&self) -> bool {
        self.begun.gone.is_some()
    }

    /// Why the keys go nowhere, and what changes it.
    pub(super) fn gone_text(&self) -> String {
        let key = match self.begun.gone {
            Some(Gone::Closed) => "tui.status.pane_closed",
            Some(Gone::NotStarted) => "tui.status.not_started",
            None => return String::new(),
        };
        self.texts.get(key)
    }

    /// `session` is shown again: what is typed is for it.
    pub(super) fn line_is_found(&mut self, session: &SessionId) {
        if self.begun.line.as_ref() == Some(session) {
            self.begun.gone = None;
        }
    }

    /// Letters where a program ended; `true` when this is the Enter behind them.
    pub(super) fn ends_a_rest(&mut self, bytes: &[u8]) -> bool {
        let rest = std::mem::take(&mut self.begun.rest);
        match open_after(bytes) {
            Some(false) => rest && bytes != b"\x1b",
            Some(true) => {
                self.begun.rest = true;
                false
            }
            None => {
                self.begun.rest = rest;
                false
            }
        }
    }

    /// Keeps what is typed in a pane whose program is being started.
    pub(super) fn type_early(&mut self, pane: PaneId, bytes: &[u8]) {
        match self.begun.early.last_mut() {
            Some((to, all)) if *to == pane => all.extend(bytes),
            _ => self.begun.early.push((pane, bytes.to_vec())),
        }
    }

    /// What was typed for `session`, which has just started in `pane`.
    pub(super) fn typed_early(&mut self, pane: PaneId, session: &SessionId) -> Vec<u8> {
        let early = std::mem::take(&mut self.begun.early).into_iter();
        let (mine, others): (Vec<_>, _) = early.partition(|(to, _)| *to == pane);
        self.begun.early = others;
        let mine = mine
            .into_iter()
            .flat_map(|(_, bytes)| bytes)
            .collect::<Vec<_>>();
        self.line_goes_on(session, &mine);
        mine
    }

    /// Nothing started in `pane`, which was opened for it and is closed again: what is typed for
    /// it, also from now on, does not go to the terminal that was in use before.
    pub(super) fn nothing_started(&mut self, pane: PaneId) {
        self.begun.early.retain(|(to, _)| *to != pane);
        if self.terminal_in_focus().is_some() {
            self.begun.gone = Some(Gone::NotStarted);
        }
    }

    /// The layout with `pane`, where a program was to start, was refused: it gets another one.
    pub(super) fn start_elsewhere(&mut self, pane: PaneId) -> PaneId {
        let new = self.empty_tab();
        self.made.retain(|p| *p != pane);
        self.made.push(new);
        for (to, _) in self.begun.early.iter_mut().filter(|(to, _)| *to == pane) {
            *to = new;
        }
        new
    }

    /// Takes `layout`, which somebody else changed, but stays where the person is.
    pub(super) fn stay_in(&mut self, layout: Layout) {
        let (here, pane) = (self.terminal_in_focus().cloned(), self.focused_pane());
        // Its program may have ended meanwhile.
        let open = here.is_some() && self.begun.line == here || self.begun.rest;
        let synced = self.synced;
        let mut closings = std::mem::take(&mut self.closings);
        closings.forget_places();
        self.switch(self.workspace.clone(), layout);
        self.closings = closings;
        // The workspace is not being opened: what comes now is new.
        self.synced = synced;
        let Some(here) = here else {
            // An empty pane.
            let tab = pane.and_then(|p| {
                self.layout
                    .tabs
                    .iter()
                    .position(|t| t.root.leaf(p).is_some())
            });
            if let (Some(pane), Some(tab)) = (pane, tab)
                && self.session_in(pane).is_none()
            {
                self.layout.active_tab = tab;
                self.focus(pane);
            }
            return;
        };
        match self.pane_of(&here) {
            Some((tab, pane)) => {
                self.layout.active_tab = tab;
                self.focus(pane);
            }
            None if open => self.begun.gone = Some(Gone::Closed),
            None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use crate::tui::testing::sid;
    use std::time::{Duration, Instant};

    use ratatui::layout::Rect;
    use weavr_types::{Layout, SessionId, SplitDir, Stage};

    use super::super::app::{App, Effect};
    use super::super::keys::{MouseButton, MouseEvent, MouseKind};
    use super::super::overlay::Action;
    use super::super::watch::Sample;

    const AREA: Rect = Rect::new(0, 0, 100, 30);
    const GONE: &str = "Pane closed: click where you want to go on";
    const NOTHING: &str = "Nothing started: click where you want to go on";

    /// "api" has the keyboard, "tests" is beside it, "logs" is in a second tab.
    fn app() -> App {
        let mut layout = Layout::new(Some(sid('a')));
        let left = layout.active().unwrap().focus;
        let right = layout.split(left, SplitDir::SideBySide).unwrap();
        layout.assign(right, sid('b'));
        let other = layout.new_tab("2");
        layout.assign(other, sid('c'));
        layout.active_tab = 0;
        layout.tabs[0].focus = left;
        let mut app = App::new("C:/code/shop-api".into(), layout, Vec::new());
        for (id, name) in [('a', "api"), ('b', "tests"), ('c', "logs")] {
            app.add_session(sid(id), name.into(), 40, 20);
        }
        app.sync_running(running(&['a', 'b', 'c']));
        app.fit_sessions(AREA);
        app
    }

    fn running(ids: &[char]) -> Vec<(SessionId, String)> {
        ids.iter().map(|c| (sid(*c), c.to_string())).collect()
    }

    type Got = Vec<(SessionId, String)>;

    /// What reached each terminal, and everything else that was done.
    fn typed(app: &mut App, text: &str, now: Instant) -> (Got, Vec<Effect>) {
        let (mut got, mut rest): (Got, _) = (Vec::new(), Vec::new());
        for key in text.chars() {
            for effect in app.on_keys_at(key.to_string().as_bytes(), AREA, now) {
                match effect {
                    Effect::Input { session, bytes } => {
                        let text = String::from_utf8(bytes).unwrap();
                        match got.last_mut() {
                            Some((to, all)) if *to == session => all.push_str(&text),
                            _ => got.push((session, text)),
                        }
                    }
                    other => rest.push(other),
                }
            }
        }
        (got, rest)
    }

    #[test]
    fn what_was_ended_on_purpose_starts_again_with_the_first_enter() {
        let past = Instant::now() - Duration::from_secs(20);
        let mut app = app();
        typed(&mut app, "fix the", past);
        app.act(Action::Terminate(sid('a')), AREA, &mut Vec::new());
        app.on_ended(&sid('a'), Some(1));
        app.look_at_ended(past);
        let effects = app.on_keys_at(b"\r", AREA, Instant::now());
        assert!(matches!(effects[..], [Effect::Start { .. }]), "{effects:?}");
    }

    #[test]
    fn the_rest_of_a_line_whose_program_ended_goes_to_no_new_terminal() {
        let past = Instant::now() - Duration::from_secs(20);
        let mut app = app();
        typed(&mut app, "git pu", past);
        app.typed_at = Some(past);
        app.on_ended(&sid('a'), Some(1));
        app.sync_running(running(&['b', 'c', 'd']));
        app.add_session(sid('d'), "new".into(), 40, 20);
        assert_eq!(app.terminal_in_focus(), Some(&sid('a')));
        assert_eq!(typed(&mut app, "sh 1\r", Instant::now()).0, []);
    }

    /// Adds the views again, as after `follow`.
    fn follow(app: &mut App, layout: Layout) {
        app.follow(layout);
        for id in ['a', 'b', 'c'] {
            app.add_session(sid(id), id.to_string(), 40, 20);
        }
    }

    fn sample(id: char, stage: Stage) -> Sample {
        Sample {
            session: sid(id).to_string(),
            workspace: "c:/code/shop-api".into(),
            alias: "tests".into(),
            agent: "Claude Code".into(),
            stage: Some(stage),
            ..Default::default()
        }
    }

    type Event = fn(&mut App);
    const EVENTS: [(&str, Event); 8] = [
        ("another tab is in front elsewhere", |app| {
            let mut theirs = app.layout.clone();
            theirs.active_tab = 1;
            follow(app, theirs);
        }),
        ("another pane has the focus elsewhere", |app| {
            let mut theirs = app.layout.clone();
            theirs.tabs[0].focus = app.pane_of(&sid('b')).unwrap().1;
            follow(app, theirs);
        }),
        ("a tab was closed and one was opened", |app| {
            let mut theirs = app.layout.clone();
            theirs.close_tab(1);
            let pane = theirs.new_tab("new");
            theirs.assign(pane, sid('c'));
            theirs.tabs.swap(0, 1);
            theirs.active_tab = 0;
            follow(app, theirs);
        }),
        ("a terminal starts elsewhere", |app| {
            app.sync_running(running(&['a', 'b', 'c', 'd']));
        }),
        ("the one beside it ends", |app| {
            app.on_ended(&sid('b'), Some(1))
        }),
        ("its neighbour goes, with the tab", |app| {
            let mut theirs = app.layout.clone();
            theirs.close(app.pane_of(&sid('b')).unwrap().1);
            follow(app, theirs);
        }),
        ("an agent beside it waits for somebody", |app| {
            let start = Instant::now();
            app.agents_seen(vec![sample('b', Stage::Working)], start);
            for n in 1..9 {
                let at = start + Duration::from_secs(n);
                app.agents_seen(vec![sample('b', Stage::Waiting)], at);
            }
        }),
        ("something could not be done", |app| {
            app.tell("The service refused it.".into())
        }),
    ];

    #[test]
    fn whatever_happens_a_line_arrives_whole() {
        for (what, event) in EVENTS {
            let mut app = app();
            // Whoever thinks for a while has not finished the line.
            let before = Instant::now() - Duration::from_secs(20);
            let (mut got, _) = typed(&mut app, "git pu", before);
            event(&mut app);
            let now = Instant::now();
            app.look_at_window(AREA, now);
            let (more, rest) = typed(&mut app, "sh 1\r", now + Duration::from_millis(20));
            got.extend(more);
            let to: Vec<_> = got.iter().map(|(id, _)| id.clone()).collect();
            assert!(to.iter().all(|id| *id == sid('a')), "{what}: {got:?}");
            let all: String = got.into_iter().map(|(_, text)| text).collect();
            assert_eq!(all, "git push 1\r", "{what}");
            assert_eq!(rest, [], "{what}");
            assert!(app.overlay.is_none(), "{what}");
        }
    }

    /// With nothing begun a new terminal comes to the front as before.
    #[test]
    fn a_new_terminal_comes_to_the_front_after_a_whole_line() {
        let mut app = app();
        typed(
            &mut app,
            "git status\r",
            Instant::now() - Duration::from_secs(20),
        );
        app.sync_running(running(&['a', 'b', 'c', 'd']));
        assert_eq!(app.terminal_in_focus(), Some(&sid('d')));
    }

    #[test]
    fn the_rest_of_a_line_does_not_go_to_a_neighbour() {
        let back: [(&str, Event); 3] = [
            ("an arrow", |app| drop(app.on_keys(b"\x02\x1b[C", AREA))),
            ("a click", |app| {
                let kind = MouseKind::Press(MouseButton::Left);
                let event = MouseEvent {
                    kind,
                    col: 60,
                    row: 10,
                    mods: 0,
                };
                app.on_mouse(event, AREA);
            }),
            ("a command", |app| drop(app.on_keys(b"\x021", AREA))),
        ];
        for (what, back) in back {
            let mut app = app();
            let now = Instant::now();
            typed(&mut app, "git pu", now);
            let mut theirs = app.layout.clone();
            theirs.close(app.pane_of(&sid('a')).unwrap().1);
            follow(&mut app, theirs);
            assert!(app.status_bar(AREA).left.1.contains(GONE), "{what}");
            let (got, rest) = typed(&mut app, "sh 1\r1\r", now + Duration::from_secs(3));
            assert_eq!((got, rest), (vec![], vec![]), "{what}");
            assert!(app.status_bar(AREA).left.1.contains(GONE), "still said");
            let narrow = Rect::new(0, 0, 80, 24);
            assert!(app.status_bar(narrow).left.1.contains(GONE), "{what}");
            back(&mut app);
            assert!(!app.status_bar(AREA).left.1.contains(GONE), "{what}");
            let (got, _) = typed(&mut app, "ls", now + Duration::from_secs(5));
            assert_eq!(got, [(sid('b'), "ls".to_owned())], "{what}");
        }
    }

    /// All of it came at once: the program starts only after that.
    #[test]
    fn what_is_typed_for_a_program_that_is_starting_waits_for_it() {
        let mut app = app();
        let effects = app.on_keys(b"\x02cecho 1\r", AREA);
        let [Effect::SaveLayout, Effect::Start { pane, .. }] = effects[..] else {
            panic!("{effects:?}")
        };
        let new = app.start_elsewhere(pane);
        assert_ne!(new, pane);
        app.assign(new, sid('d'), "cmd".into(), 40, 20);
        assert_eq!(app.typed_early(new, &sid('d')), b"echo 1\r");
        assert_eq!(app.typed_early(new, &sid('d')), b"");
        // Nothing could be started: it goes nowhere, and neither does the rest of it.
        let effects = app.on_keys(b"\x02cgit pu", AREA);
        let [Effect::SaveLayout, Effect::Start { pane, .. }] = effects[..] else {
            panic!("{effects:?}")
        };
        app.start_failed(pane);
        assert_eq!(app.on_keys(b"sh 1\r", AREA), []);
    }

    /// In an editor or an agent Esc is part of the typing, and the rest comes after it.
    #[test]
    fn an_esc_in_the_middle_of_it_changes_nothing() {
        let mut app = app();
        let now = Instant::now();
        typed(&mut app, "ihello", now);
        let mut theirs = app.layout.clone();
        theirs.close(app.pane_of(&sid('a')).unwrap().1);
        follow(&mut app, theirs);
        app.on_keys_at(b"\x1b", AREA, now + Duration::from_millis(800));
        assert_eq!(app.on_idle(AREA), []);
        let (got, rest) = typed(&mut app, ":wq\r", now + Duration::from_secs(1));
        assert_eq!((got, rest), (vec![], vec![]));
        assert!(app.status_bar(AREA).left.1.contains(GONE));
    }

    /// The keys come one by one, and nothing could be started for them.
    #[test]
    fn what_is_typed_after_a_refused_start_goes_nowhere() {
        let mut app = app();
        let now = Instant::now();
        app.on_keys_at(b"\x02", AREA, now);
        let effects = app.on_keys_at(b"c", AREA, now);
        let Some(Effect::Start { pane, .. }) = effects.last() else {
            panic!("{effects:?}")
        };
        app.start_failed(*pane);
        let (got, rest) = typed(&mut app, "git push\r", now + Duration::from_millis(200));
        assert_eq!((got, rest), (vec![], vec![]));
        for width in [80, 100] {
            let bar = app.status_bar(Rect::new(0, 0, width, 24)).left.1;
            assert!(bar.contains(NOTHING), "{bar}");
        }
        app.on_keys(b"\x021", AREA);
        let (got, _) = typed(&mut app, "ls", now + Duration::from_secs(5));
        assert_eq!(got, [(sid('a'), "ls".to_owned())]);
    }

    /// With messages off the bar has the reason first, and what to do from the next key on.
    #[test]
    fn the_reason_of_a_refused_start_is_not_hidden() {
        let mut app = app();
        app.settings.no_messages = true;
        let effects = app.on_keys(b"\x02c", AREA);
        let Some(Effect::Start { pane, .. }) = effects.last() else {
            panic!("{effects:?}")
        };
        app.start_failed(*pane);
        app.tell("The folder is gone.".into());
        let bar = app.status_bar(AREA).left.1;
        assert!(bar.contains("The folder is gone."), "{bar}");
        assert_eq!(app.on_keys(b"l", AREA), []);
        assert!(app.status_bar(AREA).left.1.contains(NOTHING));
    }

    /// The layout was refused after the start, and the terminal got another tab.
    #[test]
    fn a_new_terminal_that_got_another_tab_takes_keys_at_once() {
        let mut app = app();
        let effects = app.on_keys(b"\x02cgit pu", AREA);
        let Some(Effect::Start { pane, .. }) = effects.last() else {
            panic!("{effects:?}")
        };
        let mut theirs = app.layout.clone();
        theirs.close(*pane);
        app.assign(*pane, sid('d'), "cmd".into(), 40, 20);
        assert_eq!(app.typed_early(*pane, &sid('d')), b"git pu");
        follow(&mut app, theirs);
        app.bring_back(sid('d'), &mut Vec::new());
        app.add_session(sid('d'), "cmd".into(), 40, 20);
        let (got, _) = typed(&mut app, "sh 1\r", Instant::now());
        assert_eq!(got, [(sid('d'), "sh 1\r".to_owned())]);
    }

    /// Its program ended first, and then its pane was closed; or the line came with the arrow up.
    #[test]
    fn nor_when_two_things_happen_to_it() {
        for (text, ends) in [("git pu", true), ("\x1b[A", false)] {
            let mut app = app();
            let now = Instant::now();
            app.on_keys_at(text.as_bytes(), AREA, now);
            if ends {
                app.on_ended(&sid('a'), Some(0));
            }
            let mut theirs = app.layout.clone();
            theirs.close(app.pane_of(&sid('a')).unwrap().1);
            follow(&mut app, theirs);
            let (got, rest) = typed(&mut app, "sh 1\r", now + Duration::from_secs(3));
            assert_eq!((got, rest), (vec![], vec![]), "{text}");
        }
    }

    /// Enter starts an ended program again; the end of a line that was begun does not.
    #[test]
    fn the_rest_of_a_line_starts_nothing_again() {
        let mut app = app();
        let start = Instant::now();
        typed(&mut app, "git pu", start);
        app.on_ended(&sid('a'), Some(1));
        app.look_at_ended(start);
        let (got, rest) = typed(&mut app, "sh 1\r", start + Duration::from_secs(3));
        assert_eq!((got, rest), (vec![], vec![]));
        let (_, rest) = typed(&mut app, "\r", start + Duration::from_secs(5));
        assert_eq!(rest.len(), 1, "a single Enter does: {rest:?}");
    }

    /// The whole line stood there when it ended, and only its Enter comes now.
    #[test]
    fn the_enter_of_a_line_that_stood_there_starts_nothing_again() {
        let long_ago = Instant::now() - Duration::from_secs(20);
        let later = Instant::now() + Duration::from_secs(3);
        let mut app = app();
        typed(&mut app, "git push 1", long_ago);
        app.on_ended(&sid('a'), Some(1));
        app.look_at_ended(long_ago);
        assert_eq!(typed(&mut app, "\r", later), (vec![], vec![]));
        let (_, rest) = typed(&mut app, "\r", later + Duration::from_secs(1));
        assert_eq!(rest.len(), 1, "a single Enter does: {rest:?}");

        // A key that ended it, like the q of a pager, was no line …
        let mut app = self::app();
        typed(&mut app, "q", Instant::now());
        app.on_ended(&sid('a'), Some(0));
        app.look_at_ended(long_ago);
        assert_eq!(typed(&mut app, "\r", later).1.len(), 1);

        // … and whoever went to another pane has left the line behind.
        let mut app = self::app();
        typed(&mut app, "git push 1", long_ago);
        app.on_ended(&sid('a'), Some(1));
        app.on_ended(&sid('b'), Some(1));
        app.look_at_ended(long_ago);
        app.on_keys_at(b"\x02\x1b[C", AREA, later);
        assert_eq!(app.terminal_in_focus(), Some(&sid('b')));
        assert_eq!(typed(&mut app, "\r", later).1.len(), 1);
    }

    /// A held key works where it was pressed. Its first repeat looks like a second press, so
    /// one may go where it does no harm.
    #[test]
    fn a_held_enter_stays_where_it_was_pressed() {
        let enters = |app: &mut App, start: Instant, first: u64| {
            let mut all = Vec::new();
            for ms in (0..40).map(|i| first + i * 33) {
                all.extend(app.on_keys_at(b"\r", AREA, start + Duration::from_millis(ms)));
            }
            all
        };
        for first in [250, 500, 1000] {
            // It ended the program, and does not start it again.
            let (mut app, start) = (app(), Instant::now());
            typed(&mut app, "exit\r", start);
            app.on_ended(&sid('a'), Some(0));
            app.look_at_ended(start - Duration::from_secs(1));
            assert_eq!(enters(&mut app, start, first), [], "{first}");

            // It chose something in a window, and the terminal behind it is a shell …
            let (mut app, start) = (self::app(), Instant::now());
            app.act(Action::AskTerminate(sid('b')), AREA, &mut Vec::new());
            app.a_while_later(AREA);
            assert_eq!(app.on_keys_at(b"\r", AREA, start), []);
            assert!(app.overlay.is_none());
            assert!(enters(&mut app, start, first).len() <= 1, "{first}");

            // … or one with half a line in it, or an agent that asks for permission.
            for agent in [false, true] {
                let (mut app, start) = (self::app(), Instant::now());
                match agent {
                    false => drop(typed(&mut app, "rm notes", start)),
                    true => {
                        app.agents_seen(vec![sample('a', Stage::Working)], start);
                        for n in 1..9 {
                            let at = start + Duration::from_secs(n);
                            app.agents_seen(vec![sample('a', Stage::Waiting)], at);
                        }
                    }
                }
                app.act(Action::AskTerminate(sid('b')), AREA, &mut Vec::new());
                app.a_while_later(AREA);
                app.on_keys_at(b"\r", AREA, start);
                assert!(app.overlay.is_none(), "{:?}", app.overlay);
                assert_eq!(enters(&mut app, start, first), [], "{first} {agent}");
                let later = start + Duration::from_millis(first + 40 * 33 + 600);
                assert_eq!(app.on_keys_at(b"\r", AREA, later).len(), 1, "pressed again");
            }
        }
    }
}
