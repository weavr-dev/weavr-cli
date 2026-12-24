//! Weavr's own updates as the settings show them (`update-1`): the switch, the version that
//! runs, and the one step that comes next (`update-2`). The local service looks and installs.

use std::time::{Duration, Instant};

use weavr_client::{Request, UpdateView};

use super::app::{App, Effect};
use super::closing::Purpose;
use super::form::{Does, Row};
use super::overlay::{Action, Overlay, Page, Panel};
use crate::ipc::GoingOnView;
use crate::messages::Messages;

/// How often the interface asks the service whether a new version waits. That reads a file;
/// it never goes to the network.
const SEEN_EVERY: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateAsk {
    /// How things are; nothing is looked up.
    See,
    Look,
    /// With automatic updates on, a look installs what it finds.
    LookAndInstall,
    Install,
    /// First it is asked what goes on.
    Restart,
    Automatic(bool),
}

impl UpdateAsk {
    pub(super) fn request(self) -> Request {
        match self {
            UpdateAsk::See | UpdateAsk::Restart => Request::UpdateStatus { look: false },
            UpdateAsk::Look => Request::UpdateStatus { look: true },
            UpdateAsk::LookAndInstall | UpdateAsk::Install => Request::UpdateNow,
            UpdateAsk::Automatic(on) => Request::UpdateAutomatic { on },
        }
    }
}

#[derive(Debug, Default)]
pub struct Updates {
    /// `None` until the service said so; one from before updates never does.
    pub view: Option<UpdateView>,
    /// What is being done for the person, who sees that it goes on.
    pub doing: Option<UpdateAsk>,
    /// Why the last thing asked for was refused, by its code.
    refused: Option<String>,
    asked: Option<Instant>,
}

/// The one step that comes next, and its text (`update-2`).
fn next(view: &UpdateView) -> (&'static str, UpdateAsk) {
    let found = view.available.is_some() || view.app_available.is_some();
    match (&view.installed, found) {
        (Some(_), _) => ("tui.updates.restart", UpdateAsk::Restart),
        (None, true) => ("tui.updates.install", UpdateAsk::Install),
        (None, false) if view.automatic => ("tui.updates.look", UpdateAsk::LookAndInstall),
        (None, false) => ("tui.updates.look", UpdateAsk::Look),
    }
}

impl App {
    /// What the row about the version says, if there is one.
    pub(super) fn update_name(&self) -> Option<String> {
        let view = self.updates.view.as_ref()?;
        Some(self.texts.get(next(view).0))
    }

    /// The settings at the row about the version.
    pub(super) fn open_updates(&mut self, effects: &mut Vec<Effect>) {
        self.open_page(Page::Settings, effects);
        if let Some(Overlay::Form(form)) = &mut self.overlay {
            let about = |row: &Row| matches!(row.does, Does::Open(Action::Update(_)));
            form.selected = form.rows.iter().position(about).unwrap_or(form.selected);
        }
    }

    /// Whether it is time to ask the service again.
    pub(super) fn updates_due(&mut self, now: Instant) -> bool {
        let recent = |asked: Instant| now.saturating_duration_since(asked) < SEEN_EVERY;
        if self.updates.asked.is_some_and(recent) {
            return false;
        }
        self.updates.asked = Some(now);
        true
    }

    /// Asks the service; one thing at a time.
    pub(super) fn ask_updates(&mut self, ask: UpdateAsk, effects: &mut Vec<Effect>) {
        if ask == UpdateAsk::Restart {
            effects.push(Effect::WhatGoesOn {
                sessions: Vec::new(),
                why: Purpose::Restart,
            });
        } else if self.updates.doing.is_none() {
            self.updates.doing = Some(ask);
            self.updates.refused = None;
            effects.push(Effect::Update(ask));
        }
    }

    /// Before the service starts again: whatever works or waits is named, and the person decides.
    pub(super) fn told_before_restart(
        &mut self,
        going: Option<Vec<GoingOnView>>,
        effects: &mut Vec<Effect>,
    ) {
        let lines = match &going {
            Some(going) if going.is_empty() => {
                effects.push(Effect::Restart);
                return;
            }
            Some(going) => self.going_lines(going),
            None => Vec::new(),
        };
        let mut lines = lines;
        lines.push(self.texts.get("tui.restart.about"));
        self.overlay = Some(Overlay::Panel(Panel {
            title: self.texts.get("tui.restart.title"),
            lines,
            items: vec![
                self.item("tui.restart.later", Action::Dismiss),
                self.item("tui.restart.now", Action::RestartWeavr),
            ],
            ..Panel::default()
        }));
    }

    /// What the service answered: how things are now, or the code of a refusal.
    pub fn updates_told(&mut self, ask: UpdateAsk, answer: Result<UpdateView, String>) {
        let asked_for = ask != UpdateAsk::See;
        if asked_for {
            self.updates.doing = None;
        }
        match answer {
            Ok(mut view) => {
                // A later glance does not know what the person's look came to.
                let old = self.updates.view.take().filter(|_| !asked_for);
                if let Some(old) = old
                    && old.checked_at_ms == view.checked_at_ms
                    && view.installed.is_none()
                {
                    view.available = old.available;
                    view.app_available = old.app_available;
                    view.problem = view.problem.or(old.problem);
                }
                self.updates.view = Some(view);
            }
            Err(code) if asked_for => self.updates.refused = Some(code),
            Err(_) => {}
        }
        self.refresh_page();
    }

    /// A newer version is installed and waits for the service to start again.
    pub(super) fn update_ready(&self) -> bool {
        let view = self.updates.view.as_ref();
        view.is_some_and(|view| view.installed.is_some())
    }

    /// The rows of the settings; none while the service does not know updates.
    pub(super) fn update_rows(&self) -> Vec<Row> {
        let texts = &self.texts;
        let updates = &self.updates;
        let Some(view) = &updates.view else {
            return Vec::new();
        };
        let on = Action::Update(UpdateAsk::Automatic(!view.automatic));
        let switch = Row::new(
            texts.get("tui.updates.automatic"),
            texts.get(match view.automatic {
                true => "tui.sound.on",
                false => "tui.sound.off",
            }),
            Does::Turn(Some(on.clone()), Some(on)),
        );
        let problem = updates.refused.as_ref().or(view.problem.as_ref());
        let problem = problem.map(|code| words(texts, code));
        let running = weavr_client::number(&view.running);
        let with =
            |key: &str, build: &str| texts.fmt(key, &[("build", weavr_client::number(build))]);
        let about_look = match view.automatic {
            true => "tui.updates.about_look_install",
            false => "tui.updates.about_look",
        };
        // For reports: the number alone does not say what it was made from.
        let build = weavr_client::commit(&view.running)
            .map(|commit| texts.fmt("tui.updates.about_build", &[("commit", commit)]));
        let about_look = match build {
            Some(build) => format!("{} {build}", texts.get(about_look)),
            None => texts.get(about_look),
        };
        let (value, about) = match (&view.installed, &view.available, &problem) {
            _ if matches!(
                updates.doing,
                Some(UpdateAsk::Look | UpdateAsk::LookAndInstall)
            ) =>
            {
                (texts.get("tui.updates.looking"), String::new())
            }
            _ if matches!(updates.doing, Some(UpdateAsk::Install)) => {
                (texts.get("tui.updates.installing"), String::new())
            }
            (_, _, Some(why)) => (running.to_owned(), why.clone()),
            (Some(build), ..) => (
                with("tui.updates.ready", build),
                texts.get("tui.updates.about_ready"),
            ),
            (None, Some(build), _) => (
                with("tui.updates.available", build),
                texts.get("tui.updates.about_available"),
            ),
            (None, None, None) if view.app_available.is_some() => (
                with(
                    "tui.updates.app",
                    view.app_available.as_deref().unwrap_or_default(),
                ),
                texts.get("tui.updates.about_available"),
            ),
            (None, None, None) if view.checked_at_ms > 0 => {
                (with("tui.updates.current", running), about_look)
            }
            _ => (running.to_owned(), about_look),
        };
        let (key, ask) = next(view);
        let look = Row::new(texts.get(key), value, Does::Open(Action::Update(ask)));
        vec![
            Row::new(texts.get("tui.updates"), String::new(), Does::Heading),
            switch.about(texts.get("tui.updates.about_automatic")),
            look.about(about),
        ]
    }
}

/// The sentence for a code of the service.
fn words(texts: &Messages, code: &str) -> String {
    crate::update::why_not(texts, code).message
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::panic)]
    use ratatui::layout::Rect;
    use weavr_types::Layout;

    use super::super::overlay::Overlay;
    use super::*;

    const AREA: Rect = Rect::new(0, 0, 120, 35);

    fn view() -> UpdateView {
        UpdateView {
            automatic: false,
            running: "0.1.0+aaaaaaa".into(),
            checked_at_ms: 1,
            ..UpdateView::default()
        }
    }

    fn app() -> App {
        let mut app = App::new("C:/proje".into(), Layout::new(None), Vec::new());
        app.installed = Some(Vec::new());
        app.updates_told(UpdateAsk::See, Ok(view()));
        app.on_keys(b"\x02s", AREA);
        app
    }

    /// Goes to the row and gives its label, value and what is said of it.
    fn row(app: &mut App, label: &str) -> [String; 3] {
        let Some(Overlay::Form(form)) = &mut app.overlay else {
            panic!("no settings")
        };
        let at = form.rows.iter().position(|r| r.label.starts_with(label));
        let at = at.unwrap_or_else(|| panic!("no row {label}"));
        let row = &form.rows[at];
        let said = [row.label.clone(), row.value.clone(), row.about.clone()];
        if std::mem::replace(&mut form.selected, at) != at {
            app.a_while_later(AREA);
        }
        said
    }

    #[test]
    fn the_switch_goes_to_the_service_and_shows_what_it_says() {
        let mut app = app();
        let on = UpdateView {
            automatic: true,
            ..view()
        };
        app.updates_told(UpdateAsk::See, Ok(on));
        assert_eq!(row(&mut app, "Update automatically")[1], "on");
        let off = Effect::Update(UpdateAsk::Automatic(false));
        assert_eq!(app.on_keys(b"\x1b[C", AREA), [off]);
        assert_eq!(row(&mut app, "Update automatically")[1], "on", "not yet");
        let automatic = false;
        let now = UpdateView {
            automatic,
            ..view()
        };
        app.updates_told(UpdateAsk::Automatic(false), Ok(now));
        assert_eq!(row(&mut app, "Update automatically")[1], "off");
    }

    #[test]
    fn a_look_finds_a_version_and_the_same_row_installs_it() {
        let mut app = app();
        let [_, value, about] = row(&mut app, "Check for");
        assert_eq!(value, "0.1.0 · up to date");
        assert!(about.ends_with("This is build aaaaaaa."), "{about}");
        assert_eq!(app.on_keys(b"\r", AREA), [Effect::Update(UpdateAsk::Look)]);
        assert_eq!(row(&mut app, "Check for")[1], "looking…");
        assert!(app.on_keys(b"\r", AREA).is_empty(), "one at a time");
        let available = Some("0.2.0+bbbbbbb".to_owned());
        let found = UpdateView {
            available,
            ..view()
        };
        app.updates_told(UpdateAsk::Look, Ok(found));
        assert!(!app.update_ready());
        // The regular glance does not forget it.
        app.updates_told(UpdateAsk::See, Ok(view()));
        let [_, value, about] = row(&mut app, "Download");
        assert_eq!(value, "0.2.0");
        assert!(about.contains("No terminal ends"), "{about}");
        // An Enter that was meant for the look installs nothing.
        assert_eq!(app.on_keys(b"\r", AREA), []);
        app.a_while_later(AREA);
        assert_eq!(
            app.on_keys(b"\r", AREA),
            [Effect::Update(UpdateAsk::Install)]
        );
        let installed = Some("0.2.0+bbbbbbb".to_owned());
        let done = UpdateView {
            installed,
            ..view()
        };
        app.updates_told(UpdateAsk::Install, Ok(done));
        assert!(app.update_ready());
        let [_, value, about] = row(&mut app, "Restart Weavr now");
        assert_eq!(value, "0.2.0 is ready");
        assert!(about.contains("go on"), "{about}");
        assert_eq!(update_buttons(&app), 1);
        app.overlay = None;
        assert!(app.status_bar(AREA).left.1.contains("↑ New version ready"));
    }

    fn update_buttons(app: &App) -> usize {
        let button = |r: &&Row| matches!(r.does, Does::Open(Action::Update(_)));
        app.update_rows().iter().filter(button).count()
    }

    #[test]
    fn with_automatic_updates_a_look_installs_too() {
        let mut app = app();
        let on = UpdateView {
            automatic: true,
            ..view()
        };
        app.updates_told(UpdateAsk::See, Ok(on));
        row(&mut app, "Check for");
        let look = UpdateAsk::LookAndInstall;
        assert_eq!(app.on_keys(b"\r", AREA), [Effect::Update(look)]);
        assert!(matches!(look.request(), Request::UpdateNow));
        assert_eq!(row(&mut app, "Check for")[1], "looking…");
        assert_eq!(update_buttons(&app), 1);
    }

    #[test]
    fn a_new_version_of_the_app_alone_is_offered_too() {
        let mut app = app();
        let found = UpdateView {
            app_available: Some("0.3.0+ccccccc".into()),
            ..view()
        };
        app.updates_told(UpdateAsk::Look, Ok(found));
        app.updates_told(UpdateAsk::See, Ok(view()));
        let [_, value, _] = row(&mut app, "Download");
        assert_eq!(value, "the app 0.3.0");
    }

    #[test]
    fn a_restart_asks_only_when_something_goes_on() {
        let mut app = app();
        let mut effects = Vec::new();
        app.ask_updates(UpdateAsk::Restart, &mut effects);
        let (sessions, why) = (Vec::new(), Purpose::Restart);
        assert_eq!(effects, [Effect::WhatGoesOn { sessions, why }]);
        let told = |app: &mut App, going| {
            let mut effects = Vec::new();
            let now = Instant::now();
            app.told_what_goes_on(Purpose::Restart, &[], going, now, &mut effects);
            effects
        };
        assert_eq!(told(&mut app, Some(vec![])), [Effect::Restart]);
        let works = GoingOnView {
            session_id: "ses_1".into(),
            alias: "api".into(),
            what: "Claude Code".into(),
            stage: Some(weavr_types::Stage::Thinking),
            agent: true,
        };
        for (going, line) in [
            (Some(vec![works]), "api: Claude Code is working."),
            (None, "What runs"),
        ] {
            assert!(told(&mut app, going).is_empty());
            let Some(Overlay::Panel(panel)) = &app.overlay else {
                panic!("no question")
            };
            assert!(panel.lines[0].starts_with(line), "{:?}", panel.lines);
            assert_eq!(panel.items[panel.selected].action, Action::Dismiss);
            assert_eq!(panel.items[1].action, Action::RestartWeavr);
        }
        let mut effects = Vec::new();
        app.act(Action::RestartWeavr, AREA, &mut effects);
        assert_eq!(effects, [Effect::Restart]);
    }

    #[test]
    fn a_refusal_is_said_in_words_and_an_old_service_has_no_rows() {
        let mut app = app();
        row(&mut app, "Check for");
        app.on_keys(b"\r", AREA);
        app.updates_told(UpdateAsk::Look, Err("update_unreachable".into()));
        let [_, value, about] = row(&mut app, "Check for");
        assert_eq!(value, "0.1.0");
        assert!(about.contains("weavr.dev could not be reached"), "{about}");
        app.a_while_later(AREA);
        let problem = Some("update_not_a_release".to_owned());
        app.on_keys(b"\r", AREA);
        app.updates_told(UpdateAsk::Look, Ok(UpdateView { problem, ..view() }));
        app.updates_told(UpdateAsk::See, Ok(view()));
        let [_, _, about] = row(&mut app, "Check for");
        assert!(about.contains("built by hand"), "{about}");
        let mut old = App::new("C:/proje".into(), Layout::new(None), Vec::new());
        old.updates_told(UpdateAsk::See, Err("unsupported_request".into()));
        assert!(old.update_rows().is_empty() && !old.update_ready());
    }

    #[test]
    fn the_service_is_asked_once_a_minute() {
        let mut app = app();
        let start = Instant::now();
        assert!(app.updates_due(start));
        assert!(!app.updates_due(start + Duration::from_secs(59)));
        assert!(app.updates_due(start + Duration::from_secs(60)));
    }
}
