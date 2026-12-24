//! Whether a press or an Enter was meant for what is under it now. A window that has just opened
//! or changed has other buttons in the same place: a click or key on its way was for the old ones.
//!
//! What changed by itself (a draft came, a list was loaded) takes no press for a moment, unless
//! the row is still the same and does no harm. After the person's own press only its second half
//! waits: a double click on one place. After an Enter the next one waits only where it would
//! send, share or end something. Whoever is quick is not held up.

use std::time::{Duration, Instant};

use ratatui::layout::Rect;

use super::app::App;
use super::hits::{Target, contains};
use super::keys::{KeyInput, TuiCommand};
use super::overlay::{Action, Key, Outcome, Overlay, Purpose};
use super::updates::UpdateAsk;

/// As long as the card and the messages wait.
const SETTLE: Duration = Duration::from_millis(500);
/// A key that is held repeats after up to a second, and then several times a second. The first
/// repeat looks like a second press.
const FIRST_REPEAT: Duration = Duration::from_millis(1100);
const NEXT_REPEAT: Duration = Duration::from_millis(450);
/// Nobody presses a key again as fast as this.
const NO_FINGER: Duration = Duration::from_millis(100);

/// Something in a window that does something when it is pressed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Spot {
    pub place: Rect,
    /// What it is, also when its value changed: `‹ ›` can be pressed again and again.
    pub name: String,
    /// What it does now.
    pub does: String,
}

/// The open window as a press or a key finds it.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct Seen {
    window: String,
    spots: Vec<Spot>,
    /// What the keys that choose would do.
    keys: Vec<(Key, String)>,
}

/// A window that changed by itself: when, and what of it is as it was before.
#[derive(Debug)]
struct Turned {
    at: Instant,
    same: Seen,
}

/// The last Enter.
#[derive(Debug)]
struct Entered {
    at: Instant,
    /// Where the key went down, as far as it can be told.
    home: String,
    /// It was a repeat, or taken for one.
    dropped: bool,
}

#[derive(Debug, Default)]
pub struct Meant {
    seen: Seen,
    turned: Option<Turned>,
    /// What the press that is being handled is on.
    hit: String,
    /// The last press that changed the window: when, where and on what.
    pressed: Option<(Instant, (u16, u16), String)>,
    entered: Option<Entered>,
    /// The window is a field that came back by itself, from behind the sign's menu.
    came_back: bool,
    now: Option<Instant>,
    /// The input that is being handled opened a window nobody asked for.
    unasked: bool,
}

/// What sends, shares, ends or removes something, or lets somebody in. Without a catch-all: whoever
/// adds an action says here which kind it is.
fn does_harm(action: &Action) -> bool {
    match action {
        Action::Skill { .. }
        | Action::OpenInvite { .. }
        | Action::Decide(..)
        | Action::TakeBack(_)
        | Action::ShareNow
        | Action::StopSharing { .. }
        | Action::TurnBrowsersOn
        | Action::TurnBrowsersOff
        | Action::PairBrowser
        | Action::ForgetBrowser(_)
        | Action::CancelLogin
        | Action::Update(UpdateAsk::Install)
        | Action::Paste(_)
        | Action::PasteLines(..)
        | Action::ClosePane(_)
        | Action::CloseTab(_)
        | Action::CloseEndedTabs
        | Action::NoneContinues
        | Action::TeachLater
        | Action::Terminate(_)
        | Action::EndAndClose(..)
        | Action::ToBackground(_)
        | Action::RestartWeavr
        | Action::ForgetWorkspace(_) => true,
        Action::Do(command) => matches!(
            command,
            TuiCommand::ClosePane
                | TuiCommand::CloseTab
                | TuiCommand::Background
                | TuiCommand::CutBrowsers
        ),
        Action::Dismiss
        | Action::OpenPage(_)
        | Action::Copy(_)
        | Action::Browse(_)
        | Action::OpenLink(_)
        | Action::Connect
        | Action::AskServer
        | Action::LoadTeam
        | Action::UseTeam(_)
        | Action::AskTeamName
        | Action::AskJoinCode
        | Action::AskInvite { .. }
        | Action::SetTheme(_)
        | Action::SetLanguage(_)
        | Action::ToggleSound
        | Action::ToggleMessages
        | Action::OwnAnswer(_)
        | Action::Later(_)
        | Action::AskTeammate(_)
        | Action::ReadAnswer(_)
        | Action::OpenUnsent(_)
        | Action::OpenShare(_)
        | Action::Choose(_)
        | Action::Update(
            UpdateAsk::See
            | UpdateAsk::Look
            | UpdateAsk::LookAndInstall
            | UpdateAsk::Automatic(_)
            | UpdateAsk::Restart,
        )
        | Action::CopyPairCode
        | Action::AskForgetBrowser { .. }
        | Action::TakeBackClosed
        | Action::ToggleAskClosing
        | Action::ToggleGoingOn
        | Action::SplitSide(_)
        | Action::SplitStacked(_)
        | Action::NewTab
        | Action::NewTerminal(_)
        | Action::Start(..)
        | Action::Restart(_)
        | Action::Continue(_)
        | Action::ContinueAll
        | Action::ChooseToContinue
        | Action::RenameTab(_)
        | Action::MoveTab(..)
        | Action::MoveWorkspace(..)
        | Action::ShowSession(_)
        | Action::RenameSession(_)
        | Action::DescribeSession(_)
        | Action::AskTerminate(_)
        | Action::GoTo(_)
        | Action::GoToTab(_)
        | Action::LookAt(..)
        | Action::ToggleF1
        | Action::ToggleSkillOffer
        | Action::ShowUpdates
        | Action::MouseHelp
        | Action::FontHelp
        | Action::OpenWorkspace(_)
        | Action::NewWorkspace
        | Action::RenameWorkspace(_) => false,
    }
}

impl Outcome {
    fn does_harm(&self) -> bool {
        match self {
            Outcome::Run(action) => does_harm(action),
            Outcome::Submit(purpose, _) => {
                purpose.is_message() || matches!(purpose, Purpose::InviteLogin { .. })
            }
            _ => false,
        }
    }
}

fn within(limit: Duration, since: Option<Instant>, now: Instant) -> bool {
    since.is_some_and(|since| now.saturating_duration_since(since) < limit)
}

impl Overlay {
    /// Which window it is, whatever it shows.
    fn name(&self) -> String {
        match self {
            Overlay::Panel(panel) => match panel.page {
                Some(page) => format!("{page:?}"),
                None => format!("menu {}", panel.title),
            },
            Overlay::Input(input) => format!("{:?}", input.purpose),
            Overlay::Form(form) => format!("{:?}", form.page),
            Overlay::Palette(_) => "commands".to_owned(),
            Overlay::Launcher(_) => "launcher".to_owned(),
        }
    }

    fn spots(&self, area: Rect) -> Vec<Spot> {
        match self {
            Overlay::Panel(panel) => {
                let items = panel.rects(area).items.into_iter();
                let spot = |(place, index): (Rect, usize)| {
                    let does = format!("{:?}", panel.items[index].action);
                    let name = does.clone();
                    Spot { place, name, does }
                };
                items.map(spot).collect()
            }
            Overlay::Input(input) => input.spots(area),
            Overlay::Form(form) => form.spots(area),
            Overlay::Palette(palette) => palette.spots(area),
            Overlay::Launcher(launcher) => launcher.spots(area),
        }
    }

    /// Whether the key chooses something. Text that was typed is sent as it stands.
    fn chooses(&self, key: Key) -> bool {
        match (self, key) {
            (Overlay::Input(input), Key::Enter) => input.has_picked(),
            (_, Key::Enter)
            | (Overlay::Form(_), Key::Left | Key::Right)
            | (Overlay::Launcher(_), Key::Char('1'..='9')) => true,
            _ => false,
        }
    }

    /// What the key would do.
    fn outcome(&self, key: Key, area: Rect) -> Outcome {
        self.clone().key(key, area)
    }

    fn chosen_by(&self, area: Rect) -> Vec<(Key, String)> {
        let keys = [Key::Enter, Key::Left, Key::Right].into_iter();
        let keys = keys.chain(('1'..='9').map(Key::Char));
        let chosen = keys.filter(|key| self.chooses(*key));
        let done = |key| (key, format!("{:?}", self.outcome(key, area)));
        chosen.map(done).collect()
    }
}

impl App {
    /// `now` for the input that is handled next.
    pub(super) fn input_at(&mut self, area: Rect, now: Instant) {
        self.look_at_window(area, now);
        self.meant.now = Some(now);
    }

    fn seen(&self, area: Rect) -> Seen {
        let windows = self.window_area(area);
        match &self.overlay {
            Some(open) => Seen {
                window: open.name(),
                spots: open.spots(windows),
                keys: open.chosen_by(windows),
            },
            None if self.help => Seen {
                window: "help".to_owned(),
                ..Seen::default()
            },
            None => Seen::default(),
        }
    }

    /// Notices what changed since the last input: that was not the person.
    pub fn look_at_window(&mut self, area: Rect, now: Instant) {
        let mut seen = self.seen(area);
        if seen == self.meant.seen {
            return;
        }
        std::mem::swap(&mut seen, &mut self.meant.seen);
        // What changed twice in that time was the same all the while, or it was not.
        let before = match self.meant.turned.take() {
            Some(turned) if now.saturating_duration_since(turned.at) < SETTLE => turned.same,
            _ => seen,
        };
        let new = &self.meant.seen;
        let mut same = before;
        if same.window != new.window {
            same = Seen::default();
        }
        same.spots.retain(|spot| new.spots.contains(spot));
        same.keys.retain(|key| new.keys.contains(key));
        self.meant.turned = Some(Turned { at: now, same });
    }

    /// What was the same before the window changed by itself, while that is recent.
    fn just_turned(&self) -> Option<&Seen> {
        let turned = self.meant.turned.as_ref()?;
        let recent = within(SETTLE, Some(turned.at), self.meant.now?);
        recent.then_some(&turned.same)
    }

    /// This input opened a window the person did not ask for, as a paste does. Like one that came
    /// by itself it takes no press for a moment.
    pub(super) fn comes_unasked(&mut self) {
        let turned = |at| Turned {
            at,
            same: Seen::default(),
        };
        self.meant.turned = self.meant.now.map(turned);
        self.meant.unasked = true;
    }

    /// What is at `at`: a button by its name, or beside all of them, in or out of the window.
    fn part_at(&self, area: Rect, (col, row): (u16, u16)) -> String {
        let window = &self.meant.seen.window;
        if let Some(key) = self.hint_at(area, (col, row)) {
            return format!("{window}: {key:?}");
        }
        let mut spots = self.meant.seen.spots.iter();
        if let Some(spot) = spots.find(|s| contains(s.place, col, row)) {
            return format!("{window}: {}", spot.name);
        }
        let part = match self.press_outcome(area, (col, row)) {
            Some(Outcome::Close) => "outside",
            _ => "",
        };
        format!("{window}: {part}")
    }

    fn press_outcome(&self, area: Rect, (col, row): (u16, u16)) -> Option<Outcome> {
        let windows = self.window_area(area);
        let mut open = self.overlay.clone()?;
        Some(open.click(windows, col, row))
    }

    /// Whether the press is on something that was there all the while and does no harm.
    fn is_the_same(&self, same: &Seen, area: Rect, (col, row): (u16, u16)) -> bool {
        let mut spots = same.spots.iter();
        let harm = || {
            self.press_outcome(area, (col, row))
                .is_some_and(|o| o.does_harm())
        };
        spots.any(|s| contains(s.place, col, row)) && !harm()
    }

    /// The window went by itself and there is a field again that was behind it.
    pub(super) fn field_came_back(&mut self) {
        self.meant.came_back = true;
    }

    /// A press that is always meant: it is on what nothing covers.
    pub(super) fn press_on_top(&mut self, area: Rect, at: (u16, u16)) {
        self.meant.hit = self.part_at(area, at);
    }

    /// Whether a press does anything; asked before each.
    pub(super) fn press_is_meant(&mut self, area: Rect, at: (u16, u16)) -> bool {
        let Some(now) = self.meant.now else {
            return true;
        };
        self.meant.hit = self.part_at(area, at);
        // The button that opened this window, once more: that starts a shell, and says so.
        let outside = self.meant.hit == "launcher: outside";
        if outside && self.target_at(area, at.0, at.1) == Some(Target::NewTab) {
            return true;
        }
        if let Some(same) = self.just_turned()
            && !self.is_the_same(same, area, at)
        {
            return false;
        }
        // A menu opens beside the mouse: its first row is one row further.
        let again = |(since, (col, row), hit): &(Instant, (u16, u16), String)| {
            within(SETTLE, Some(*since), now)
                && at.1 == *row
                && at.0.abs_diff(*col) <= 1
                && self.meant.hit != *hit
        };
        !self.meant.pressed.as_ref().is_some_and(again)
    }

    /// After input, which changed what it changed on purpose. `press`: where it was.
    pub(super) fn input_done(&mut self, area: Rect, press: Option<(u16, u16)>) {
        if press.is_some() {
            // Whoever clicks does not hold a key.
            self.meant.entered = None;
        }
        let unasked = std::mem::take(&mut self.meant.unasked);
        let seen = self.seen(area);
        if seen == self.meant.seen {
            return;
        }
        let old = std::mem::replace(&mut self.meant.seen, seen);
        if old.window != self.meant.seen.window && !unasked {
            // Whoever went on to another one is not surprised by it.
            self.meant.turned = None;
            self.meant.came_back = false;
        }
        if let (Some(at), Some(now)) = (press, self.meant.now) {
            let hit = std::mem::take(&mut self.meant.hit);
            self.meant.pressed = Some((now, at, hit));
        }
    }

    /// Whether a key does anything in the open window; asked before each.
    pub(super) fn key_is_meant(&mut self, key: Key, area: Rect) -> bool {
        let Some(open) = &self.overlay else {
            return true;
        };
        let outcome = open.outcome(key, self.window_area(area));
        let (harm, place) = (outcome.does_harm(), open.name());
        if key != Key::Enter {
            // Nobody holds two keys.
            self.meant.entered = None;
        }
        let same = |same: &Seen| same.keys.contains(&(key, format!("{outcome:?}")));
        let turned = self.just_turned();
        // These keys were for the menu that was there a moment ago. What is typed goes on.
        let came = self.meant.came_back && turned.is_some();
        let ends = came && matches!(key, Key::Enter | Key::Esc);
        if ends || open.chooses(key) && turned.is_some_and(|t| harm || !same(t)) {
            if let (Key::Enter, Some(at)) = (key, self.meant.now) {
                let (home, dropped) = (String::new(), true);
                self.meant.entered = Some(Entered { at, home, dropped });
            }
            return false;
        }
        key != Key::Enter || self.enter_belongs(place, harm)
    }

    /// The same for an Enter that goes to the terminal in use.
    pub(super) fn enter_is_meant(&mut self) -> bool {
        let pane = self.focused_pane();
        let ended = pane.and_then(|pane| self.ended_in(pane)).is_some();
        let harm = ended || self.terminal_in_focus().is_none() || self.enter_does_something();
        let place = format!("{pane:?} {:?} {ended}", self.terminal_in_focus());
        self.enter_belongs(place, harm)
    }

    /// Another key than Enter goes to the terminal in use.
    pub(super) fn another_key(&mut self) {
        self.meant.entered = None;
    }

    /// Whether an Enter for `place` was pressed there, or may have been where it does no `harm`.
    fn enter_belongs(&mut self, place: String, harm: bool) -> bool {
        let Some(now) = self.meant.now else {
            return true;
        };
        let last = self.meant.entered.take();
        let since = |last: &Entered| now.saturating_duration_since(last.at);
        let limit = |last: &Entered| match (harm, last.dropped) {
            (false, _) => NO_FINGER,
            (true, true) => NEXT_REPEAT,
            (true, false) => FIRST_REPEAT,
        };
        let away = last.filter(|last| last.home != place && since(last) < FIRST_REPEAT);
        let dropped = away.as_ref().is_some_and(|last| since(last) < limit(last));
        // One that did something here may still be the first repeat of a key held elsewhere.
        let home = away.map_or(place, |last| last.home);
        self.meant.entered = Some(Entered {
            at: now,
            home,
            dropped,
        });
        !dropped
    }

    /// Whether a window has just closed by itself, as after sharing: an Enter was for that.
    pub(super) fn enter_is_late(&self) -> bool {
        self.meant.seen.window.is_empty() && self.just_turned().is_some()
    }

    /// A click on a hint stands for its key and is no key that is held.
    pub(super) fn press_hint(&mut self, key: Key) -> [KeyInput; 1] {
        self.meant.entered = None;
        [key.typed()]
    }
}

#[cfg(test)]
impl App {
    /// The person has looked at what is open for a while.
    pub(super) fn a_while_later(&mut self, area: Rect) {
        self.meant = Meant {
            seen: self.seen(area),
            ..Meant::default()
        };
    }

    fn open_window(&self) -> Option<String> {
        self.overlay.as_ref().map(Overlay::name)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use serde_json::json;
    use weavr_types::{Layout, SessionId, SplitDir};

    use super::super::app::Effect;
    use super::super::form::Does;
    use super::super::keys::{MouseButton, MouseEvent, MouseKind};
    use super::super::overlay::{Action, Page};
    use super::super::questions::Decision;
    use super::super::watching::question_in;
    use super::*;
    use crate::output::now_ms;
    use crate::team::Overview;

    const AREA: Rect = Rect::new(0, 0, 100, 30);

    fn sid() -> SessionId {
        SessionId::parse(&format!("ses_{}", "a".repeat(32))).unwrap()
    }

    fn app() -> App {
        let layout = Layout::new(Some(sid()));
        let mut app = App::new("C:/code/shop-api".into(), layout, Vec::new());
        app.add_session(sid(), "api".into(), 70, 20);
        app.team.account = Some(("deniz".into(), "https://ornek.test".into()));
        let member = |login: &str| (login.to_owned(), "member".to_owned());
        app.team.overview = Some(Overview::Team {
            id: "team_1".into(),
            name: "Atlas".into(),
            invites: true,
            members: vec![member("deniz"), member("elif"), member("can")],
            others: Vec::new(),
        });
        app.fit_sessions(AREA);
        app
    }

    fn after(start: Instant, ms: u64) -> Instant {
        start + Duration::from_millis(ms)
    }

    fn press(
        app: &mut App,
        button: MouseButton,
        (col, row): (u16, u16),
        now: Instant,
    ) -> Vec<Effect> {
        let event = MouseEvent {
            kind: MouseKind::Press(button),
            col,
            row,
            mods: 0,
        };
        app.on_mouse_at(event, AREA, now)
    }

    fn left(app: &mut App, at: (u16, u16), now: Instant) -> Vec<Effect> {
        press(app, MouseButton::Left, at, now)
    }

    /// The first cell of what does `wanted` in the open window.
    fn on(app: &App, wanted: impl Fn(&str) -> bool) -> (u16, u16) {
        let seen = app.seen(AREA);
        let spot = seen.spots.iter().find(|s| wanted(&s.name));
        let place = spot.unwrap_or_else(|| panic!("{seen:?}")).place;
        (place.x + 3, place.y)
    }

    /// Everywhere the menu can open: a second click on "End the program…" would often be on a
    /// button of the window that has just opened.
    #[test]
    fn a_double_click_in_a_menu_ends_nothing() {
        let ends = |e: &Effect| matches!(e, Effect::Terminate { .. });
        let start = Instant::now();
        let mut would = 0;
        for (col, row) in (2..28).flat_map(|row| (24..98).step_by(9).map(move |c| (c, row))) {
            let mut app = app();
            press(&mut app, MouseButton::Right, (col, row), start);
            if app.overlay.is_none() {
                continue;
            }
            let (x, y) = on(&app, |name| name.starts_with("AskTerminate"));
            for x in [x, x + 8] {
                let mut app = self::app();
                press(&mut app, MouseButton::Right, (col, row), start);
                // Quick, but elsewhere: a person knows the menu.
                left(&mut app, (x, y), after(start, 150));
                let asked = app.open_window();
                assert!(asked.as_ref().is_some_and(|w| !w.is_empty()), "{x},{y}");
                for ms in [270, 390] {
                    let effects = left(&mut app, (x, y), after(start, ms));
                    assert!(!effects.iter().any(ends), "{x},{y}: {effects:?}");
                }
                assert_eq!(app.open_window(), asked, "it is still there to read");
                let effects = left(&mut app, (x, y), after(start, 900));
                would += usize::from(effects.iter().any(ends));
            }
        }
        assert!(would > 0, "no place tried is one that counts");
    }

    #[test]
    fn a_quick_click_somewhere_else_is_not_held_up() {
        let (mut app, start) = (app(), Instant::now());
        press(&mut app, MouseButton::Right, (30, 10), start);
        let first = app.seen(AREA).spots[0].place;
        assert_eq!((first.x, first.y), (31, 11), "right beside the mouse");
        let effects = left(&mut app, (first.x, first.y), after(start, 60));
        assert_eq!(effects, [Effect::Paste { session: sid() }]);

        // Again and again on one arrow, and on the button that starts a shell the second time.
        app.act(Action::OpenPage(Page::Settings), AREA, &mut Vec::new());
        app.a_while_later(AREA);
        let settings = app.seen(AREA).spots;
        let sound = settings.iter().find(|s| s.does.contains("ToggleSound"));
        let row = sound.unwrap().place;
        let mut saved = 0;
        for step in 0..3 {
            let effects = left(
                &mut app,
                (row.x + 40, row.y),
                after(start, 1000 + step * 90),
            );
            saved += usize::from(effects.contains(&Effect::SaveSettings));
        }
        assert_eq!(saved, 3);
        app.overlay = None;
        app.a_while_later(AREA);
        let new = app.tab_bar(AREA);
        let new = new.iter().find(|(_, t)| *t == Target::NewTab).unwrap().0;
        left(&mut app, (new.x, new.y), after(start, 3000));
        // The tools were looked for meanwhile.
        app.tools_found(Vec::new(), Vec::new());
        let effects = left(&mut app, (new.x, new.y), after(start, 3120));
        assert!(
            effects.iter().any(|e| matches!(e, Effect::Start { .. })),
            "{effects:?}"
        );
    }

    fn give(app: &mut App, status: &str, now: Instant) {
        let question = json!({
            "request_id": "r1", "from": "elif", "from_device": "elif-pc", "alias": "api",
            "question": "Which port?", "status": status, "stage": null, "draft": "8080",
            "detail": null, "expires_ms": now_ms() + 23 * 3_600_000,
        });
        let list: Vec<_> = question_in(&question).into_iter().collect();
        app.questions.update(&list, now);
        app.refresh_page();
    }

    /// The draft comes while a click or Enter is on its way, drawn already or not.
    #[test]
    fn what_changed_by_itself_takes_no_press_for_a_moment() {
        let decides = |e: &Effect| matches!(e, Effect::Decide { .. });
        for before in ["running", "delivered"] {
            for drawn in [false, true] {
                let start = Instant::now();
                let changed = || {
                    let mut app = app();
                    give(&mut app, before, start);
                    app.on_keys_at(b"\x02q", AREA, start);
                    give(&mut app, "draft", after(start, 900));
                    if drawn {
                        app.look_at_window(AREA, after(start, 900));
                    }
                    app
                };
                let mut app = changed();
                for spot in app.seen(AREA).spots {
                    let mut app = changed();
                    let place = (spot.place.x + 2, spot.place.y);
                    let effects = left(&mut app, place, after(start, 1000));
                    assert!(!effects.iter().any(decides), "{spot:?}: {effects:?}");
                    let closed = app.overlay.is_none();
                    assert!(!closed || !spot.name.contains("Decide"), "{spot:?}");
                }
                app.on_keys_at(b"\x1b[B", AREA, after(start, 1100));
                assert_eq!(app.on_keys_at(b"\r", AREA, after(start, 1110)), []);
                assert_eq!(app.open_window().as_deref(), Some("Question"));
                // The same again changes nothing, and nobody has to wait for it.
                give(&mut app, "draft", after(start, 1650));
                app.look_at_window(AREA, after(start, 1650));
                let send = on(&app, |name| name.contains("Release"));
                let effects = left(&mut app, send, after(start, 1700));
                let sent = Decision::Release(None);
                assert!(
                    matches!(&effects[..], [Effect::Decide { decision, .. }] if *decision == sent),
                    "{effects:?}"
                );
            }
        }
    }

    /// Whoever is quick with the keyboard loses no key where it only opens or chooses.
    #[test]
    fn a_second_enter_works_at_once_where_it_does_no_harm() {
        let (mut app, start) = (app(), Instant::now());
        // The menu, down to "New terminal beside it…".
        app.on_keys_at(b"\x02m", AREA, start);
        app.on_keys_at(b"\x1b[B\x1b[B\x1b[B", AREA, after(start, 300));
        app.on_keys_at(b"\r", AREA, after(start, 400));
        assert_eq!(app.open_window().as_deref(), Some("launcher"));
        let effects = app.on_keys_at(b"\r", AREA, after(start, 550));
        let started = |e: &Effect| matches!(e, Effect::Start { .. });
        assert!(effects.iter().any(started), "{effects:?}");
    }

    /// The first repeat comes after a quarter of a second to a second, the next ones fast.
    #[test]
    fn a_held_enter_ends_and_opens_nothing_to_others() {
        let held = |app: &mut App, start: Instant, first: u64| {
            let mut all = Vec::new();
            for i in 0..60 {
                all.extend(app.on_keys_at(b"\r", AREA, after(start, first + i * 33)));
            }
            all
        };
        for first in [250, 500, 1000] {
            let (mut app, start) = (app(), Instant::now());
            app.on_keys_at(b"\x02 end the program", AREA, start);
            app.on_keys_at(b"\r", AREA, after(start, 500));
            assert!(app.overlay.is_some());
            let effects = held(&mut app, after(start, 500), first);
            assert!(
                effects.iter().all(|e| matches!(e, Effect::Input { .. })),
                "{effects:?}"
            );
            assert!(effects.len() <= 1, "{first}: {effects:?}");

            // The first button there lets browsers in.
            let (mut app, start) = (self::app(), Instant::now());
            let _ = app.browsers_told(Some(weavr_client::RemoteStatus::default()));
            app.on_keys_at(b"\x02s", AREA, start);
            let settings = |app: &App| match &app.overlay {
                Some(Overlay::Form(form)) => form.rows[form.selected].does.clone(),
                other => panic!("{other:?}"),
            };
            let remote = Does::Open(Action::OpenPage(Page::Browsers));
            while settings(&app) != remote {
                app.on_keys_at(b"\x1b[B", AREA, after(start, 100));
            }
            app.on_keys_at(b"\r", AREA, after(start, 1000));
            assert_eq!(app.open_window().as_deref(), Some("Browsers"));
            assert_eq!(held(&mut app, after(start, 1000), first), [], "{first}");
            // Let go and pressed again.
            let effects = app.on_keys_at(b"\r", AREA, after(start, 1000 + first + 59 * 33 + 500));
            assert_eq!(effects, [Effect::TurnBrowsersOn]);
        }
    }

    /// The rows about updates came: the ones above them are where they were.
    #[test]
    fn a_row_that_stayed_the_same_needs_no_wait() {
        let (mut app, start) = (app(), Instant::now());
        app.installed = Some(Vec::new());
        app.act(Action::OpenPage(Page::Settings), AREA, &mut Vec::new());
        app.a_while_later(AREA);
        let sound = |app: &App| {
            let seen = app.seen(AREA).spots;
            seen.iter()
                .find(|s| s.does.contains("ToggleSound"))
                .unwrap()
                .place
        };
        let (saves, before) = ([Effect::SaveSettings], sound(&app));
        app.refresh_page();
        app.settings.no_messages = true;
        app.refresh_page();
        app.look_at_window(AREA, start);
        assert_eq!(sound(&app), before);
        assert_eq!(app.on_keys_at(b"\x1b[C", AREA, after(start, 50)), saves);
        app.settings.no_messages = false;
        app.refresh_page();
        app.look_at_window(AREA, after(start, 100));
        let place = (before.x + 40, before.y);
        assert_eq!(left(&mut app, place, after(start, 150)), saves);
    }

    #[test]
    fn enter_after_another_key_is_meant_at_once() {
        let (mut app, start) = (app(), Instant::now());
        app.on_keys_at(b"\x02 ", AREA, start);
        app.on_keys_at(b"rename this terminal", AREA, after(start, 100));
        app.on_keys_at(b"\r", AREA, after(start, 200));
        let effects = app.on_keys_at(b"web", AREA, after(start, 300));
        assert_eq!(effects, []);
        let effects = app.on_keys_at(b"\r", AREA, after(start, 400));
        let named = |e: &Effect| matches!(e, Effect::RenameSession { alias, .. } if alias == "web");
        assert!(effects.iter().any(named), "{effects:?} {:?}", app.overlay);
    }

    /// Sharing takes a moment, and the window closes when it is done.
    #[test]
    fn a_second_enter_for_a_window_that_closed_is_not_typed() {
        let (mut app, start) = (app(), Instant::now());
        app.act(Action::OpenPage(Page::Settings), AREA, &mut Vec::new());
        app.a_while_later(AREA);
        app.overlay = None;
        app.look_at_window(AREA, start);
        assert_eq!(app.on_keys_at(b"\r", AREA, after(start, 100)), []);
        let typed = |e: &[Effect]| matches!(e, [Effect::Input { .. }]);
        assert!(typed(&app.on_keys_at(b"l", AREA, after(start, 200))));
        assert!(typed(&app.on_keys_at(b"\r", AREA, after(start, 700))));
    }

    /// The window changed by itself and was then closed with Esc: the next Enter is the shell's.
    #[test]
    fn enter_after_the_person_closed_the_window_is_typed() {
        let (mut app, start) = (app(), Instant::now());
        app.act(Action::OpenPage(Page::Settings), AREA, &mut Vec::new());
        app.look_at_window(AREA, start);
        app.on_keys_at(b"\x1b", AREA, after(start, 50));
        app.on_idle(AREA);
        assert!(app.overlay.is_none());
        let effects = app.on_keys_at(b"\r", AREA, after(start, 350));
        assert!(matches!(effects[..], [Effect::Input { .. }]), "{effects:?}");
    }

    /// The press that closed the window is not half a press for the program behind it.
    #[test]
    fn a_double_click_on_close_does_not_reach_the_terminal() {
        let (mut app, start) = (app(), Instant::now());
        app.on_output(&sid(), b"\x1b[?1000h\x1b[?1006h");
        app.act(Action::AskTerminate(sid()), AREA, &mut Vec::new());
        app.a_while_later(AREA);
        let close = on(&app, |name| name == "Dismiss");
        assert_eq!(left(&mut app, close, start), []);
        assert!(app.overlay.is_none());
        assert_eq!(left(&mut app, close, after(start, 120)), []);
        assert!(!left(&mut app, close, after(start, 700)).is_empty());
    }

    /// Another window changed the tabs: the half-written answer is not typed into a terminal.
    #[test]
    fn a_layout_from_elsewhere_leaves_the_open_field_and_closes_a_menu() {
        let mut app = app();
        app.act(Action::OwnAnswer("r1".into()), AREA, &mut Vec::new());
        app.on_keys(b"Port 80", AREA);
        let mut layout = Layout::new(Some(sid()));
        let pane = layout.active().unwrap().focus;
        layout.split(pane, SplitDir::SideBySide).unwrap();
        app.follow(layout.clone());
        app.on_keys(b"80", AREA);
        let Some(Overlay::Input(input)) = &app.overlay else {
            panic!("{:?}", app.overlay)
        };
        assert_eq!(input.value(), "Port 8080");
        app.act(Action::AskTerminate(sid()), AREA, &mut Vec::new());
        app.follow(layout.clone());
        assert!(app.overlay.is_none());
        app.act(Action::OpenPage(Page::Settings), AREA, &mut Vec::new());
        app.follow(layout);
        assert!(app.overlay.is_some());
    }
}
