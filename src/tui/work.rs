//! A piece of an agent's background work in a window (`adapter-11`): what it was started for and
//! what it has done so far. The service reads it; this only shows it.

use weavr_types::{Child, SessionId, Work};

use super::app::{App, Effect};
use super::overlay::{Action, Page, Panel};

/// The work whose window is open.
#[derive(Debug, Clone)]
pub struct Looked {
    id: String,
    label: String,
    session: SessionId,
    /// `None` until the service has said something.
    work: Option<Work>,
    /// The service does not know it any more, or never did.
    gone: bool,
}

/// Rows keep the spaces they begin with, which breaking them would take away.
fn indented(row: &str) -> String {
    let text = row.trim_start_matches(' ');
    format!("{}{text}", "\u{a0}".repeat(row.len() - text.len()))
}

impl App {
    /// Opens the window of `child`; `false` when there is nothing to see of it but its terminal.
    pub(super) fn look_at(
        &mut self,
        session: &SessionId,
        child: &Child,
        effects: &mut Vec<Effect>,
    ) -> bool {
        let Some(id) = child.id.clone() else {
            return false;
        };
        effects.push(Effect::LookAt { id: id.clone() });
        self.looked = Some(Looked {
            id,
            label: self.child_label(child),
            session: session.clone(),
            work: None,
            gone: false,
        });
        self.open_page(Page::Work, effects);
        true
    }

    /// The work to ask the service about again, while its window is open.
    pub(super) fn looked_at(&self) -> Option<&str> {
        let (page, _) = self.page()?;
        let looked = self.looked.as_ref().filter(|_| page == Page::Work)?;
        // What ended says nothing new.
        let ended = looked.work.as_ref().is_some_and(|w| !w.running);
        (!ended && !looked.gone).then_some(&looked.id)
    }

    /// The service's answer; `None` when it does not know the work.
    pub(super) fn work_came(&mut self, id: &str, work: Option<Work>) {
        let Some(looked) = self.looked.as_mut().filter(|l| l.id == id) else {
            return;
        };
        looked.gone = work.is_none();
        looked.work = work.or(looked.work.take());
        if self.page().is_some_and(|(page, _)| page == Page::Work) {
            self.refresh_page();
        }
    }

    pub(super) fn work_window(&self) -> Panel {
        let Some(looked) = &self.looked else {
            return Panel::default();
        };
        let work = looked.work.as_ref();
        let state = match work {
            _ if looked.gone => "tui.work.ended",
            Some(work) if !work.running => "tui.work.ended",
            _ => "tui.work.running",
        };
        let mut lines = Vec::new();
        if let Some(about) = work.and_then(|w| w.about.as_deref()) {
            lines.extend(about.lines().map(indented));
            lines.push(String::new());
        }
        match work {
            Some(work) if !work.rows.is_empty() => {
                lines.extend(work.rows.iter().map(|r| indented(r)));
            }
            None if !looked.gone => lines.push(self.texts.get("tui.work.reading")),
            _ => lines.push(self.texts.get("tui.work.nothing")),
        }
        Panel {
            page: Some(Page::Work),
            title: format!("{} · {}", looked.label, self.texts.get(state)),
            lines,
            items: vec![
                self.item("tui.work.terminal", Action::GoTo(looked.session.clone())),
                self.item("tui.menu.close", Action::Dismiss),
            ],
            // Follows the output until its owner scrolls up.
            scroll: usize::MAX,
            wide: true,
            ..Panel::default()
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use weavr_types::Kind;

    use super::super::overlay::Overlay;
    use super::super::testing::{rows, sid};
    use super::*;

    const AREA: ratatui::layout::Rect = ratatui::layout::Rect::new(0, 0, 80, 24);

    fn app(language: &str) -> App {
        let layout = weavr_types::Layout::new(Some(sid('a')));
        let mut app = App::new("C:/code/shop-api".into(), layout, vec![]);
        app.speak(crate::messages::Messages::for_language(language));
        app.add_session(sid('a'), "api".into(), 80, 24);
        app
    }

    fn shell() -> Child {
        Child {
            id: Some("b1".into()),
            ..Child::new(Kind::Shell, Some("Build".into()))
        }
    }

    fn work(number: usize, running: bool) -> Option<Work> {
        Some(Work {
            kind: Kind::Shell,
            name: Some("Build".into()),
            about: Some("npm run build".into()),
            rows: (1..=number).map(|n| format!("row {n}")).collect(),
            running,
        })
    }

    fn opened() -> App {
        let mut app = app("en");
        let mut effects = Vec::new();
        assert!(app.look_at(&sid('a'), &shell(), &mut effects));
        assert_eq!(effects, [Effect::LookAt { id: "b1".into() }]);
        app
    }

    fn text(app: &App) -> String {
        rows(app, (AREA.width, AREA.height)).join("\n")
    }

    /// `adapter-11` AC-1.
    #[test]
    fn the_window_shows_the_command_and_follows_its_output() {
        let mut app = opened();
        assert_eq!(app.looked_at(), Some("b1"));
        app.work_came("b1", work(2, true));
        let shown = text(&app);
        for part in ["$ Build · running", "npm run build", "row 2"] {
            assert!(shown.contains(part), "{part}: {shown}");
        }
        app.work_came("b1", work(90, true));
        assert!(text(&app).contains("row 90"), "{}", text(&app));
        // Its owner reads further up: it stays there.
        app.on_keys(b"\x1b[5~", AREA);
        app.work_came("b1", work(120, true));
        let shown = text(&app);
        assert!(!shown.contains("row 120") && shown.contains("↓"), "{shown}");
        // Back at the end it follows again.
        for _ in 0..12 {
            app.on_keys(b"\x1b[6~", AREA);
        }
        app.work_came("b1", work(150, true));
        assert!(text(&app).contains("row 150"), "{}", text(&app));
    }

    #[test]
    fn an_ended_work_stays_readable_and_is_not_asked_about_again() {
        let mut app = opened();
        app.work_came("b1", work(2, false));
        assert!(text(&app).contains("$ Build · ended"), "{}", text(&app));
        assert_eq!(app.looked_at(), None);
        let mut app = opened();
        app.work_came("b1", work(2, true));
        app.work_came("b1", None);
        let shown = text(&app);
        assert!(
            shown.contains("ended") && shown.contains("row 2"),
            "{shown}"
        );
        assert_eq!(app.looked_at(), None);
    }

    #[test]
    fn another_work_or_a_closed_window_takes_no_answer() {
        let mut app = opened();
        app.work_came("b2", work(2, true));
        assert!(!text(&app).contains("row 2"));
        app.on_keys(b"\x1b", AREA);
        app.on_idle(AREA);
        assert!(!matches!(app.overlay, Some(Overlay::Panel(_))));
        assert_eq!(app.looked_at(), None);
        app.work_came("b1", work(2, true));
        assert!(app.overlay.is_none(), "it does not open by itself");
    }

    /// `adapter-11` AC-4.
    #[test]
    fn work_without_an_id_has_no_window() {
        let mut app = app("en");
        let mut effects = Vec::new();
        let child = Child::new(Kind::Shell, Some("Build".into()));
        assert!(!app.look_at(&sid('a'), &child, &mut effects));
        assert!(effects.is_empty() && app.overlay.is_none());
    }

    #[test]
    fn rows_keep_their_indentation() {
        assert_eq!(indented("  a  b"), "\u{a0}\u{a0}a  b");
        assert_eq!(indented(""), "");
    }
}
