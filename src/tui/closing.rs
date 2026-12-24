//! Closing a tab or a pane (`session-10`, 2.2): what nobody misses ends with it after a few
//! seconds in which it can be taken back, and where something goes on a question comes first.

use std::time::{Duration, Instant};

use weavr_types::{PaneId, SessionId, Stage, Tab};

use super::app::{App, Effect, Notice};
use super::overlay::{Action, Overlay, Panel};
use crate::ipc::GoingOnView;

/// How long it can be taken back; the programs run on until then.
pub(super) const TAKE_BACK: Duration = Duration::from_secs(8);

/// What is closed. A tab is named by one of its panes: its place may change meanwhile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Closing {
    Pane(PaneId),
    Tab(PaneId),
}

/// Why it is asked what goes on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Purpose {
    Close(Closing),
    /// Weavr itself is to start again.
    Restart,
}

/// Closed a moment ago.
#[derive(Debug)]
struct Closed {
    sessions: Vec<SessionId>,
    /// Where it was, unless the tabs came from somewhere else since.
    place: Option<(usize, Tab)>,
    at: Instant,
}

#[derive(Debug, Default)]
pub struct Closings {
    closed: Vec<Closed>,
    /// The workspace was left: nothing of it can be taken back any more.
    left: Vec<SessionId>,
}

impl Closings {
    /// Whether it is about to end, so that no list shows it.
    pub fn has(&self, id: &SessionId) -> bool {
        self.closed.iter().any(|c| c.sessions.contains(id))
    }

    /// The tabs are not the ones it was closed in.
    pub fn forget_places(&mut self) {
        for closed in &mut self.closed {
            closed.place = None;
        }
    }

    pub fn leave(&mut self) {
        let closed = self.closed.drain(..);
        self.left.extend(closed.flat_map(|c| c.sessions));
    }
}

impl App {
    /// Its tab, and the running terminals that go with it.
    fn closes(&self, what: Closing) -> Option<(usize, Vec<SessionId>)> {
        let (Closing::Pane(pane) | Closing::Tab(pane)) = what;
        let holds = |tab: &Tab| tab.root.leaf(pane).is_some();
        let index = self.layout.tabs.iter().position(holds)?;
        let sessions = match what {
            Closing::Tab(_) => self.running_in_tab(index),
            Closing::Pane(pane) => {
                let one = self.session_in(pane).cloned().into_iter();
                one.filter(|id| self.running(id).is_some()).collect()
            }
        };
        Some((index, sessions))
    }

    pub(super) fn tab_closing(&self, index: usize) -> Option<Closing> {
        let (pane, _) = *self.layout.tabs.get(index)?.root.leaves().first()?;
        Some(Closing::Tab(pane))
    }

    fn take_away(&mut self, what: Closing, effects: &mut Vec<Effect>) {
        match (what, self.closes(what)) {
            (Closing::Pane(pane), _) => self.layout.close(pane),
            (Closing::Tab(_), Some((index, _))) => self.layout.close_tab(index),
            (Closing::Tab(_), None) => {}
        }
        effects.push(Effect::SaveLayout);
    }

    /// The person closes it: with something running, the service says first what goes on.
    pub(super) fn close(&mut self, what: Closing, effects: &mut Vec<Effect>) {
        match self.closes(what) {
            None => {}
            Some((_, sessions)) if sessions.is_empty() => self.take_away(what, effects),
            Some((_, sessions)) => effects.push(Effect::WhatGoesOn {
                sessions,
                why: Purpose::Close(what),
            }),
        }
    }

    /// What goes on in `sessions`; `None` when the service could not say it. Then everything
    /// may, and it is asked.
    pub fn told_what_goes_on(
        &mut self,
        why: Purpose,
        sessions: &[SessionId],
        going: Option<Vec<GoingOnView>>,
        now: Instant,
        effects: &mut Vec<Effect>,
    ) {
        let what = match why {
            Purpose::Close(what) => what,
            Purpose::Restart => return self.told_before_restart(going, effects),
        };
        // The person went on to something else.
        let changed = self.closes(what).is_none_or(|(_, now)| now != sessions);
        if changed || self.overlay.is_some() {
            return;
        }
        let ask = self.settings.ask_before_closing;
        match going {
            Some(going) if going.is_empty() && !ask => {
                self.close_for_now(what, now, effects);
            }
            going => self.ask_to_close(what, sessions, &going.unwrap_or_default()),
        }
    }

    fn close_for_now(&mut self, what: Closing, now: Instant, effects: &mut Vec<Effect>) {
        let Some((index, sessions)) = self.closes(what) else {
            return;
        };
        let place = self.layout.tabs.get(index).cloned().map(|tab| (index, tab));
        let names = self.names_of(&sessions);
        for id in &sessions {
            self.endings.wanted(id);
        }
        self.take_away(what, effects);
        self.closings.closed.push(Closed {
            sessions,
            place,
            at: now,
        });
        let text = self.texts.fmt("tui.toast.closed", &[("name", &names)]);
        self.say_to_take_back(text, TAKE_BACK);
    }

    fn names_of(&self, sessions: &[SessionId]) -> String {
        let names = sessions.iter().filter_map(|id| self.name_of(id));
        names.collect::<Vec<_>>().join(", ")
    }

    /// One line for each: `api: Claude Code is working`.
    pub(super) fn going_lines(&self, going: &[GoingOnView]) -> Vec<String> {
        let line = |one: &GoingOnView| {
            let id = SessionId::parse(&one.session_id).ok();
            let name = id.as_ref().and_then(|id| self.name_of(id));
            let key = match (&one.stage, one.what.is_empty()) {
                (_, true) => "tui.closing.unknown",
                (Some(Stage::Waiting), _) => "tui.closing.waits",
                (Some(Stage::Idle), _) => "tui.closing.background",
                _ if one.agent => "tui.closing.works",
                _ => "tui.closing.runs",
            };
            let words = [("name", name.unwrap_or(&one.alias)), ("what", &one.what)];
            self.texts.fmt(key, &words)
        };
        going.iter().map(line).collect()
    }

    fn ask_to_close(&mut self, what: Closing, sessions: &[SessionId], going: &[GoingOnView]) {
        let names = self.names_of(sessions);
        let mut lines = self.going_lines(going);
        if lines.is_empty() {
            lines.push(self.texts.fmt("tui.closing.ask", &[("name", &names)]));
        }
        let end = Action::EndAndClose(what, sessions.to_vec());
        self.overlay = Some(Overlay::Panel(Panel {
            title: self.texts.fmt("tui.closing.title", &[("name", &names)]),
            lines,
            items: vec![
                self.item("tui.closing.keep", Action::ToBackground(what)),
                self.item("tui.menu.terminate_now", end),
                self.item("tui.closing.cancel", Action::Dismiss),
            ],
            ..Panel::default()
        }));
    }

    /// Only what the person was asked about: the panes may have changed meanwhile.
    pub(super) fn end_and_close(
        &mut self,
        what: Closing,
        asked: &[SessionId],
        effects: &mut Vec<Effect>,
    ) {
        if self.closes(what).is_none_or(|(_, now)| now != asked) {
            return;
        }
        for session in asked.iter().cloned() {
            self.line_is_given_up(&session);
            self.endings.wanted(&session);
            effects.push(Effect::Terminate { session });
        }
        self.take_away(what, effects);
    }

    /// Closes it and ends nothing.
    pub(super) fn leave_running(&mut self, what: Closing, effects: &mut Vec<Effect>) {
        let Some((_, sessions)) = self.closes(what) else {
            return;
        };
        self.take_away(what, effects);
        for id in sessions {
            self.say_goes_on(id);
        }
    }

    /// Those that can no longer be taken back: the service ends the idle ones among them.
    pub fn closings_due(&mut self, now: Instant) -> Vec<Effect> {
        let mut due = std::mem::take(&mut self.closings.left);
        self.closings.closed.retain(|closed| {
            let over = now.saturating_duration_since(closed.at) >= TAKE_BACK;
            if over {
                due.extend(closed.sessions.iter().cloned());
            }
            !over
        });
        if due.is_empty() {
            return Vec::new();
        }
        if self.closings.closed.is_empty() {
            self.forget_closed_toast();
        }
        for id in &due {
            self.line_is_given_up(id);
        }
        vec![Effect::EndIdle { sessions: due }]
    }

    /// They began something in the last moment and go on.
    pub fn told_kept(&mut self, kept: Vec<(SessionId, String)>) {
        for (id, alias) in kept {
            self.endings.unwanted(&id);
            let name = self.name_of(&id).map_or(alias, str::to_owned);
            self.say_still_runs(id, &name);
        }
    }

    /// Takes back what was closed last.
    pub(super) fn take_back(&mut self, effects: &mut Vec<Effect>) {
        let Some(closed) = self.closings.closed.pop() else {
            self.notice = Some(Notice::Text(self.texts.get("tui.closing.nothing")));
            return;
        };
        self.forget_closed_toast();
        for id in &closed.sessions {
            self.endings.unwanted(id);
        }
        match closed.place {
            Some((index, tab)) => {
                self.layout.put_back(index, tab);
                if let Some(focus) = self.layout.active().map(|tab| tab.focus) {
                    self.focus(focus);
                }
                effects.push(Effect::SaveLayout);
            }
            None => {
                for id in closed.sessions {
                    self.bring_back(id, effects);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use ratatui::layout::Rect;
    use weavr_types::{Layout, SplitDir};

    use super::super::keys::{MouseButton, MouseEvent, MouseKind};
    use super::super::testing::{rows, sid};
    use super::*;
    use crate::messages::Messages;

    const SIZE: (u16, u16) = (110, 24);
    const AREA: Rect = Rect::new(0, 0, 110, 24);

    /// Two tabs: `api` and `web` side by side in the first one, `log` in the second.
    fn app() -> App {
        let mut app = App::new(
            "C:/code/shop".into(),
            Layout::new(Some(sid('a'))),
            Vec::new(),
        );
        app.speak(Messages::for_language("en"));
        app.add_session(sid('a'), "api".into(), 80, 24);
        let first = app.layout.active().unwrap().focus;
        let second = app.layout.split(first, SplitDir::SideBySide).unwrap();
        app.assign(second, sid('b'), "web".into(), 40, 24);
        let third = app.layout.new_tab("2");
        app.assign(third, sid('c'), "log".into(), 80, 24);
        app.layout.active_tab = 0;
        app
    }

    fn going(id: char, what: &str, stage: Option<Stage>, agent: bool) -> GoingOnView {
        GoingOnView {
            session_id: sid(id).to_string(),
            alias: "x".into(),
            what: what.into(),
            stage,
            agent,
        }
    }

    fn whys(effects: &[Effect]) -> (Vec<SessionId>, Purpose) {
        match effects {
            [Effect::WhatGoesOn { sessions, why }] => (sessions.clone(), why.clone()),
            other => panic!("asks the service first: {other:?}"),
        }
    }

    /// Closes the tab at `index`, and the service answers with `going`.
    fn close_tab(app: &mut App, index: usize, going: Option<Vec<GoingOnView>>) -> Vec<Effect> {
        let mut effects = Vec::new();
        app.act(Action::CloseTab(index), AREA, &mut effects);
        let (sessions, why) = whys(&effects);
        let mut effects = Vec::new();
        app.told_what_goes_on(why, &sessions, going, Instant::now(), &mut effects);
        effects
    }

    fn panel(app: &App) -> &Panel {
        match &app.overlay {
            Some(Overlay::Panel(panel)) => panel,
            other => panic!("no question: {other:?}"),
        }
    }

    #[test]
    fn an_idle_terminal_goes_with_its_tab_a_few_seconds_later() {
        let mut app = app();
        let start = Instant::now();
        assert_eq!(close_tab(&mut app, 1, Some(vec![])), [Effect::SaveLayout]);
        assert_eq!(app.layout.tabs.len(), 1);
        assert!(app.overlay.is_none(), "nothing to ask");
        let shown = rows(&app, SIZE).concat();
        assert!(shown.contains("log closed. Click to undo"), "{shown}");
        assert!(app.hidden_sessions().is_empty(), "no list has it any more");
        assert!(app.terminals().iter().all(|t| t.id != sid('c')));
        assert!(app.closings_due(start + TAKE_BACK / 2).is_empty());
        let sessions = vec![sid('c')];
        let later = Instant::now() + TAKE_BACK;
        assert_eq!(app.closings_due(later), [Effect::EndIdle { sessions }]);
        assert!(app.closings_due(later).is_empty(), "once");
    }

    #[test]
    fn taken_back_it_is_as_it_was() {
        let mut app = app();
        let before = app.layout.clone();
        close_tab(&mut app, 0, Some(vec![]));
        assert_eq!(app.on_keys(b"\x02u", AREA), [Effect::SaveLayout]);
        assert_eq!(app.layout, before);
        assert!(app.closings_due(Instant::now() + TAKE_BACK).is_empty());
        assert!(!rows(&app, SIZE).concat().contains("Click to undo"));
        app.on_keys(b"\x02u", AREA);
        assert!(rows(&app, SIZE).concat().contains("Nothing to undo"));
    }

    #[test]
    fn a_pane_comes_back_beside_the_other_one() {
        let mut app = app();
        let before = app.layout.clone();
        let (sessions, why) = whys(&app.on_keys(b"\x02x", AREA));
        assert_eq!(sessions, [sid('b')]);
        let mut effects = Vec::new();
        app.told_what_goes_on(why, &sessions, Some(vec![]), Instant::now(), &mut effects);
        assert_eq!(app.layout.tabs[0].root.leaves().len(), 1);
        app.act(Action::TakeBackClosed, AREA, &mut effects);
        assert_eq!(app.layout, before);
    }

    #[test]
    fn in_a_workspace_that_was_left_or_changed_the_tab_is_not_put_back() {
        let mut app = app();
        close_tab(&mut app, 1, Some(vec![]));
        let theirs = app.layout.clone();
        app.follow(theirs);
        app.act(Action::TakeBackClosed, AREA, &mut Vec::new());
        assert_eq!(app.layout.tabs.len(), 2, "a tab of its own");
        assert!(app.pane_of(&sid('c')).is_some());
        app.add_session(sid('c'), "log".into(), 80, 24);
        close_tab(&mut app, 1, Some(vec![]));
        app.switch("C:/code/other".into(), Layout::new(None));
        let sessions = vec![sid('c')];
        let due = app.closings_due(Instant::now());
        assert_eq!(due, [Effect::EndIdle { sessions }], "it does not wait");
    }

    #[test]
    fn a_tab_with_several_terminals_asks_once_and_says_what_goes_on() {
        let mut app = app();
        let going = vec![
            going('a', "Claude Code", Some(Stage::Thinking), true),
            going('b', "cargo", None, false),
        ];
        assert!(close_tab(&mut app, 0, Some(going)).is_empty());
        assert_eq!(app.layout.tabs.len(), 2, "still there");
        let asked = panel(&app);
        assert_eq!(asked.title, "Close api, web");
        let lines = ["api: Claude Code is working.", "web: cargo is running."];
        assert_eq!(asked.lines, lines);
        let first = &asked.items[asked.selected].action;
        assert!(matches!(first, Action::ToBackground(_)), "ends nothing");
        let end = asked.items[1].action.clone();
        let mut effects = Vec::new();
        app.act(end, AREA, &mut effects);
        let ended = [sid('a'), sid('b')].map(|session| Effect::Terminate { session });
        assert_eq!(effects[..2], ended);
        assert_eq!(app.layout.tabs.len(), 1);
    }

    #[test]
    fn what_changed_since_the_question_is_not_ended() {
        let mut app = app();
        close_tab(&mut app, 0, None);
        let end = panel(&app).items[1].action.clone();
        let first = app.layout.active().unwrap().root.leaves()[0].0;
        app.layout.close(first);
        let mut effects = Vec::new();
        app.act(end, AREA, &mut effects);
        assert!(effects.is_empty(), "{effects:?}");
    }

    #[test]
    fn it_asks_when_nobody_can_say_and_when_the_person_wants_it() {
        let mut app = app();
        close_tab(&mut app, 1, None);
        assert_eq!(panel(&app).lines, ["End log, or keep it running?"]);
        app.overlay = None;
        app.settings.ask_before_closing = true;
        close_tab(&mut app, 1, Some(vec![]));
        assert_eq!(panel(&app).items.len(), 3);
    }

    #[test]
    fn in_the_background_nothing_ends() {
        let mut app = app();
        let mut effects = app.on_keys(b"\x02B", AREA);
        assert_eq!(effects, [Effect::SaveLayout]);
        assert_eq!(app.hidden_sessions(), [sid('b')]);
        assert!(rows(&app, SIZE).concat().contains("web keeps running"));
        effects = app.closings_due(Instant::now() + TAKE_BACK * 2);
        assert!(effects.is_empty());
    }

    #[test]
    fn one_that_began_something_is_kept_and_that_is_said() {
        let mut app = app();
        close_tab(&mut app, 1, Some(vec![]));
        app.closings_due(Instant::now() + TAKE_BACK);
        app.told_kept(vec![(sid('c'), "log".into())]);
        assert!(rows(&app, SIZE).concat().contains("log keeps running"));
        assert_eq!(app.hidden_sessions(), [sid('c')]);
    }

    #[test]
    fn the_middle_button_closes_a_tab() {
        let mut app = app();
        let bar = &rows(&app, SIZE)[0];
        let col = bar[..bar.find("log").unwrap()].chars().count();
        let event = MouseEvent {
            kind: MouseKind::Press(MouseButton::Middle),
            col: u16::try_from(col).unwrap(),
            row: 0,
            mods: 0,
        };
        let (sessions, _) = whys(&app.on_mouse_at(event, AREA, Instant::now()));
        assert_eq!(sessions, [sid('c')]);
    }

    #[test]
    fn a_pane_whose_program_ended_just_goes() {
        let mut app = app();
        app.on_ended(&sid('b'), Some(0));
        assert_eq!(app.on_keys(b"\x02x", AREA), [Effect::SaveLayout]);
        assert_eq!(app.layout.tabs[0].root.leaves().len(), 1);
    }
}
