//! What of the open tab is on the screen: all its panes, one of them alone, or on a very small
//! terminal the focused one without its border. Drawing, clicks and the size programs get all
//! ask here. Also what stands for the left column where that has no room.

use std::time::{Duration, Instant};

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use weavr_types::{PaneId, pane_rects};

use super::app::{App, Effect, Notice, inner, model_rect, view_rect};
use super::view::stage_style;
use super::watch::Mark;

/// Under this size only the focused pane is shown, without its border.
const TINY: (u16, u16) = (20, 6);
/// With fewer rows nothing is drawn but the sign of a connected browser.
pub(super) const LEAST_ROWS: u16 = 3;
/// Under this width a tab has only the beginning of its name, and a title only a sign and a name.
pub(super) const NAMES_FROM: u16 = 40;
/// Widest a tab's text gets there.
/// `≡ 1✓` where there is no left column, and the gap after it. Its place is always the same,
/// so tabs do not move when something begins to wait.
const BURGER: u16 = 6;
/// Clicks on the same title within this time are a double click.
const DOUBLE: Duration = Duration::from_millis(500);

/// A pane on the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shown {
    pub pane: PaneId,
    pub outer: Rect,
    /// Where its program draws.
    pub inner: Rect,
}

impl Shown {
    pub fn bordered(&self) -> bool {
        self.outer != self.inner
    }
}

/// Which pane is shown alone, and the last click on a title.
#[derive(Debug, Default)]
pub struct Alone {
    pane: Option<PaneId>,
    clicked: Option<(Instant, PaneId)>,
}

impl App {
    /// The panes of the open tab that can be seen in a terminal of size `area`.
    pub fn shown_panes(&self, area: Rect) -> Vec<Shown> {
        let Some(tab) = self.layout.active() else {
            return Vec::new();
        };
        let panes = self.panes(area);
        if self.is_bare(area) {
            let only = Rect::new(area.x, area.y, area.width, area.height.saturating_sub(1));
            return vec![Shown {
                pane: tab.focus,
                outer: only,
                inner: only,
            }];
        }
        let shown = |pane, outer| Shown {
            pane,
            outer,
            inner: inner(outer),
        };
        if self.alone().is_some() {
            return vec![shown(tab.focus, panes)];
        }
        let all = pane_rects(tab, model_rect(panes)).into_iter();
        all.map(|(pane, rect)| shown(pane, view_rect(rect)))
            .collect()
    }

    /// Whether there is only room for the focused pane and the last row.
    pub(super) fn is_bare(&self, area: Rect) -> bool {
        area.width < TINY.0 || area.height < TINY.1
    }

    /// When the focused pane is shown alone: its number among the tab's panes, and theirs.
    pub(super) fn alone(&self) -> Option<(usize, usize)> {
        let tab = self.layout.active()?;
        self.alone.pane.filter(|pane| *pane == tab.focus)?;
        let whole = weavr_types::Rect {
            x: 0,
            y: 0,
            width: 1000,
            height: 1000,
        };
        let all = pane_rects(tab, whole);
        let at = all.iter().position(|(pane, _)| *pane == tab.focus)?;
        (all.len() > 1).then_some((at + 1, all.len()))
    }

    /// Whether the open tab has other panes to hide.
    pub(super) fn can_be_alone(&self) -> bool {
        let root = self.layout.active().map(|tab| &tab.root);
        !matches!(root, None | Some(weavr_types::PaneNode::Leaf { .. }))
    }

    /// Shows the focused pane alone, or all of them again. The layout stays as it is.
    pub(super) fn toggle_alone(&mut self) {
        let focus = self.layout.active().map(|tab| tab.focus);
        self.alone.pane = match self.alone() {
            Some(_) => None,
            None => focus,
        };
        if self.alone.pane.is_some() && self.alone().is_none() {
            self.alone.pane = None;
            self.notice = Some(Notice::Text(self.texts.get("tui.alone.only")));
        }
    }

    /// Splitting, closing and moving on end it: it holds as long as its pane has the focus of
    /// its tab.
    pub(super) fn settle_alone(&mut self) {
        let focused = |pane: &PaneId| self.layout.tabs.iter().any(|tab| tab.focus == *pane);
        self.alone.pane = self.alone.pane.filter(focused);
    }

    /// Whether a click at (`col`, `row`) was the second on the same title: that pane is then
    /// shown alone, or no longer.
    pub(super) fn click_title(&mut self, area: Rect, (col, row): (u16, u16)) -> bool {
        let on_title = |s: &&Shown| {
            s.bordered() && s.outer.y == row && (s.outer.x..s.outer.right()).contains(&col)
        };
        let shown = self.shown_panes(area);
        let Some(pane) = shown.iter().find(on_title).map(|s| s.pane) else {
            self.alone.clicked = None;
            return false;
        };
        let now = self.event_time;
        let second =
            self.alone.clicked.take().is_some_and(|(at, last)| {
                last == pane && now.saturating_duration_since(at) <= DOUBLE
            });
        if second {
            self.focus(pane);
            self.toggle_alone();
        } else {
            self.alone.clicked = Some((now, pane));
        }
        second
    }

    /// Hides the left column, or shows it again, from now on.
    pub(super) fn toggle_column(&mut self, area: Rect, effects: &mut Vec<Effect>) {
        if super::tree::sidebar_width(area.width) == 0 {
            self.notice = Some(Notice::Text(self.texts.get("tui.column.no_room")));
            return;
        }
        self.settings.no_column = !self.settings.no_column;
        effects.push(Effect::SaveSettings);
    }

    /// The button that stands for the left column where there is none.
    pub(super) fn burger(&self, area: Rect) -> Option<Rect> {
        let panes = self.panes(area);
        (panes.x == area.x && !self.is_bare(area))
            .then(|| Rect::new(area.x, panes.y - 1, BURGER.min(area.width), 1))
    }

    /// How many terminals elsewhere wait, failed or have finished, with the more pressing sign.
    /// An answer that nobody has read counts with those that finished, a question that got none
    /// with those that failed.
    fn elsewhere(&self) -> Option<(usize, Mark)> {
        let here = self.terminal_in_focus().cloned();
        let all = self.terminals();
        let others = all.iter().filter(|t| Some(&t.id) != here.as_ref());
        let marks: Vec<Mark> = others.filter_map(|t| t.mark).collect();
        [Mark::Waiting, Mark::Failed, Mark::Done]
            .into_iter()
            .find_map(|mark| {
                let answers = match mark {
                    Mark::Done => self.asking.unread_answers(),
                    Mark::Failed => self.asking.unread() - self.asking.unread_answers(),
                    _ => 0,
                };
                let count = marks.iter().filter(|m| **m == mark).count() + answers;
                (count > 0).then_some((count, mark))
            })
    }

    pub(super) fn render_burger(&self, frame: &mut Frame<'_>, area: Rect) {
        let Some(rect) = self.burger(area) else {
            return;
        };
        let mut line = vec![Span::styled("≡", self.theme.accent())];
        if let Some((count, mark)) = self.elsewhere() {
            let count = count.min(99);
            let text = format!(" {count}{}", mark.symbol());
            line.push(Span::styled(text, stage_style(Some(mark), &self.theme)));
        }
        frame.render_widget(Paragraph::new(Line::from(line)), rect);
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use weavr_types::{Layout, SessionId, SplitDir, Stage, workspace_key};

    use super::super::hits::Target;
    use super::super::keys::{MouseButton, MouseEvent, MouseKind};
    use super::super::view;
    use super::super::watch::Sample;
    use super::*;
    use crate::messages::Messages;

    const AREA: Rect = Rect::new(0, 0, 80, 24);

    fn sid(c: char) -> SessionId {
        SessionId::parse(&format!("ses_{}", c.to_string().repeat(32))).unwrap()
    }

    /// `api`, `web` and `db` side by side, `web` with the keyboard.
    fn app() -> App {
        let mut app = App::new(
            "C:/code/shop-api".into(),
            Layout::new(Some(sid('a'))),
            Vec::new(),
        );
        app.add_session(sid('a'), "api".into(), 17, 20);
        let web = app.layout.split(PaneId(0), SplitDir::SideBySide).unwrap();
        app.assign(web, sid('b'), "web".into(), 17, 20);
        let db = app.layout.split(web, SplitDir::Stacked).unwrap();
        app.assign(db, sid('c'), "db".into(), 17, 20);
        app.focus(web);
        app.fit_sessions(AREA);
        app
    }

    fn rows(app: &App, area: Rect) -> Vec<String> {
        let mut terminal = Terminal::new(TestBackend::new(area.width, area.height)).unwrap();
        terminal.draw(|f| view::render(app, f)).unwrap();
        let cells = terminal.backend().buffer().content().to_vec();
        let row = |r: &[ratatui::buffer::Cell]| r.iter().map(|c| c.symbol()).collect();
        cells.chunks(usize::from(area.width)).map(row).collect()
    }

    fn press(col: u16, row: u16) -> MouseEvent {
        MouseEvent {
            kind: MouseKind::Press(MouseButton::Left),
            col,
            row,
            mods: 0,
        }
    }

    #[test]
    fn a_pane_alone_leaves_the_layout_and_the_hidden_programs_as_they_are() {
        let mut app = app();
        let saved = app.layout.clone();
        assert_eq!(app.on_keys(b"\x02z", AREA), []);
        assert_eq!(app.layout, saved);
        let resized = app.fit_sessions(AREA);
        let whole = Effect::Resize {
            session: sid('b'),
            cols: 56,
            rows: 20,
        };
        assert_eq!(resized, [whole]);
        let screen = rows(&app, AREA);
        assert!(screen[1].contains("web · alone, 2 of 3"), "{}", screen[1]);
        assert!(!screen.concat().contains(" api ┐"));
        // Its program gets the mouse where it draws.
        app.on_output(&sid('b'), b"\x1b[?1000h\x1b[?1006h");
        let effects = app.on_mouse(press(70, 20), AREA);
        let Some(Effect::Input { session, bytes }) = effects.first() else {
            panic!("{effects:?}")
        };
        assert_eq!((session, &bytes[..]), (&sid('b'), &b"\x1b[<0;48;19M"[..]));
        app.on_keys(b"\x02z", AREA);
        assert_eq!(app.shown_panes(AREA).len(), 3);
    }

    #[test]
    fn moving_splitting_and_closing_end_it() {
        for keys in [&b"\x02\x1b[D"[..], b"\x02x", b"\x02%"] {
            let mut app = app();
            app.on_keys(b"\x02z", AREA);
            assert_eq!(app.shown_panes(AREA).len(), 1);
            for effect in app.on_keys(keys, AREA) {
                if let Effect::Start { pane, .. } = effect {
                    app.assign(pane, sid('d'), "new".into(), 10, 10);
                }
            }
            app.fit_sessions(AREA);
            assert!(app.shown_panes(AREA).len() > 1, "{keys:?}");
            app.focus(PaneId(0));
            assert!(app.alone().is_none());
        }
        // Another tab does not: it is as it was when one comes back.
        let mut app = app();
        app.on_keys(b"\x02z", AREA);
        app.layout.new_tab("2");
        app.fit_sessions(AREA);
        assert!(app.alone().is_none());
        app.on_keys(b"\x021", AREA);
        app.fit_sessions(AREA);
        assert_eq!(app.alone(), Some((2, 3)));
    }

    #[test]
    fn a_double_click_on_a_title_shows_it_alone_and_back() {
        let mut app = app();
        let start = Instant::now();
        let at = |app: &mut App, ms: u64, col| {
            app.on_mouse_at(press(col, 1), AREA, start + Duration::from_millis(ms));
        };
        at(&mut app, 0, 26);
        assert_eq!(app.shown_panes(AREA).len(), 3);
        at(&mut app, 200, 26);
        assert_eq!(app.alone(), Some((1, 3)));
        at(&mut app, 300, 26);
        assert_eq!(
            app.alone(),
            Some((1, 3)),
            "a third click is a new first one"
        );
        at(&mut app, 2000, 26);
        at(&mut app, 2200, 26);
        assert_eq!(app.shown_panes(AREA).len(), 3);
    }

    #[test]
    fn one_pane_has_nothing_to_hide() {
        let mut app = App::new("C:/x".into(), Layout::new(Some(sid('a'))), Vec::new());
        app.add_session(sid('a'), "api".into(), 56, 20);
        app.on_keys(b"\x02z", AREA);
        assert!(app.alone().is_none());
        assert!(rows(&app, AREA)[23].contains("only one pane"));
    }

    /// Without the left column the message is gone after a while; these two stay.
    #[test]
    fn an_unread_answer_shows_on_a_narrow_screen_until_it_is_read() {
        let narrow = Rect::new(0, 0, 58, 24);
        let answer = |unread| {
            serde_json::json!([{"request_id": "r1", "owner": "deniz", "alias": "api",
                "status": "answered", "answer": "Port 8080", "unread": unread, "tell": true}])
        };
        for language in ["en", "tr"] {
            let mut app = app();
            app.speak(crate::messages::Messages::for_language(language));
            app.questions_asked(&answer(true));
            let screen = rows(&app, narrow);
            assert!(screen[0].starts_with("≡ 1✓"), "{}", screen[0]);
            let said = app.texts.get("tui.status.answer");
            assert!(screen[23].contains(&said), "{}", screen[23]);
            app.questions_asked(&answer(false));
            let screen = rows(&app, narrow);
            assert!(screen[0].starts_with("≡   "), "{}", screen[0]);
            assert!(!screen[23].contains(&said), "{}", screen[23]);
        }
    }

    #[test]
    fn a_digit_goes_to_its_tab() {
        let mut app = app();
        app.layout.new_tab("2");
        assert_eq!(app.on_keys(b"\x021", AREA), [Effect::SaveLayout]);
        assert_eq!(app.layout.active_tab, 0);
        assert_eq!(app.on_keys(b"\x023", AREA), []);
        assert!(rows(&app, AREA)[23].contains("no tab 3"));
    }

    #[test]
    fn the_column_hides_and_stays_hidden() {
        let mut app = app();
        assert_eq!(app.on_keys(b"\x02b", AREA), [Effect::SaveSettings]);
        assert!(app.settings.no_column);
        let screen = rows(&app, AREA);
        assert!(screen[0].starts_with("≡      web"), "{}", screen[0]);
        assert_eq!(app.shown_panes(AREA)[0].outer.x, 0);
        assert_eq!(app.target_at(AREA, 0, 0), Some(Target::Commands));
        // Where a program has the mouse, it is told the right place.
        app.focus(PaneId(0));
        app.on_output(&sid('a'), b"\x1b[?1000h\x1b[?1006h");
        let effects = app.on_mouse(press(5, 5), AREA);
        assert!(
            matches!(&effects[..], [Effect::Input { bytes, .. }] if bytes == b"\x1b[<0;5;4M"),
            "{effects:?}"
        );
        app.on_keys(b"\x02b", AREA);
        assert!(!app.settings.no_column);
        // Too small for it anyway.
        app.on_keys(b"\x02b", Rect::new(0, 0, 60, 24));
        assert!(!app.settings.no_column);
    }

    #[test]
    fn nothing_breaks_or_overlaps_on_any_small_terminal() {
        for language in ["en", "tr"] {
            for cols in [120, 80, 79, 72, 71, 56, 40, 39, 20, 19, 10, 1] {
                for lines in 1..=24 {
                    let mut app = app();
                    app.speak(Messages::for_language(language));
                    let other = app.layout.new_tab("2");
                    app.assign(other, sid('d'), "tests".into(), 20, 20);
                    app.layout.active_tab = 0;
                    let waits = |stage| Sample {
                        session: sid('d').to_string(),
                        workspace: workspace_key(&app.workspace),
                        folder: app.workspace.clone(),
                        alias: "tests".into(),
                        agent: "OpenCode".into(),
                        stage: Some(stage),
                        background: Some(Vec::new()),
                    };
                    let sample = waits(Stage::Waiting);
                    app.agents_seen(vec![sample.clone()], Instant::now());
                    let area = Rect::new(0, 0, cols, lines);
                    app.fit_sessions(area);
                    let at = format!("{language} {cols}x{lines}");
                    let screen = rows(&app, area);
                    let bar = app.status_bar(area);
                    let mut end = bar.left.0.right();
                    for (rect, ..) in &bar.right {
                        assert!(rect.x >= end, "{at}");
                        end = rect.right();
                    }
                    assert!(end <= cols, "{at}");
                    let targets = app.targets(area);
                    for (i, (a, _)) in targets.iter().enumerate() {
                        assert_eq!(a.intersection(area), *a, "{at}");
                        assert!(
                            targets[i + 1..].iter().all(|(b, _)| !a.intersects(*b)),
                            "{at}"
                        );
                    }
                    let shown = app.shown_panes(area);
                    for (i, a) in shown.iter().enumerate() {
                        let rest = &shown[i + 1..];
                        assert!(rest.iter().all(|b| !a.outer.intersects(b.outer)), "{at}");
                        assert_eq!(a.outer.intersection(area), a.outer, "{at}");
                    }
                    if cols >= NAMES_FROM && lines >= TINY.1 {
                        let all = screen.concat();
                        let word = app.texts.get("tui.short.waiting");
                        assert!(all.contains('!') || all.contains(&word), "{at}: {all}");
                    }
                    if cols < TINY.0 || lines < TINY.1 {
                        assert_eq!(shown.len(), 1, "{at}");
                        assert!(!shown[0].bordered(), "{at}");
                    }
                }
            }
        }
    }
}
