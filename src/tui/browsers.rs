//! The person's own browsers in the interface (`remote-1` §4.2): the sign while one is connected, and the windows behind "Remote access" in the settings.

use std::time::{Duration, Instant};

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::widgets::{Block, Clear, Paragraph};

use super::app::{App, Effect, Notice};
use super::hits::{self, width};
use super::overlay::{Action, Input, Item, Overlay, Page, Panel, wrap};
use super::shown::NAMES_FROM;
use super::theme::Theme;
use crate::browsers::{Arrivals, lasted, shown};
use crate::ipc::{PairCode, PairState, RemoteConnected, RemoteStatus};
use crate::output::iso8601_utc;
use crate::output::now_ms;

/// How long the interface says what cutting did.
const NOTE: Duration = Duration::from_secs(20);
const NOTE_WIDTH: u16 = 72;

/// A pairing code this interface asked for.
pub struct Code {
    pub code: PairCode,
    /// The status is about this code as long as it has this number.
    pub offer: u64,
    /// Where the browser goes, and what this computer is called there.
    pub server: String,
    pub computer: String,
}

/// Remote access, as far as the interface knows it.
#[derive(Default)]
pub struct Browsers {
    /// As the service said it last.
    pub status: Option<RemoteStatus>,
    /// The running service is from before remote access.
    pub old_service: bool,
    pub code: Option<Code>,
    pub busy: bool,
    pub error: Option<String>,
    arrivals: Arrivals,
    /// The browser being forgotten, as the person sees it.
    pub forgetting: String,
    /// What cutting did, and since when that is shown.
    note: Option<(Instant, String)>,
    /// Fields with something typed in them, while what the sign opened is in their place.
    under: Vec<Overlay>,
}

impl Browsers {
    fn connected(&self) -> &[RemoteConnected] {
        self.status.as_ref().map_or(&[], |s| s.connected.as_slice())
    }

    fn note(&self) -> Option<&str> {
        let note = self.note.as_ref();
        note.filter(|(at, _)| at.elapsed() < NOTE)
            .map(|(_, text)| text.as_str())
    }

    /// What came of the code on show; `None` without one or if a newer one replaced it.
    fn outcome(&self) -> Option<&PairState> {
        let (code, status) = (self.code.as_ref()?, self.status.as_ref()?);
        (status.offer == code.offer).then_some(&status.pairing)
    }
}

impl App {
    /// The sign that a browser is connected, at the right end of the last row. On a very narrow
    /// terminal only its light is left.
    pub(super) fn sign(&self, area: Rect) -> Option<(Rect, String)> {
        if self.browsers.connected().is_empty() || area.width < 3 {
            return None;
        }
        let sign = self.texts.get("tui.marker.sign");
        let sign = match area.width >= NAMES_FROM {
            true => format!(" {sign} "),
            false => format!(" {} ", sign.chars().take(1).collect::<String>()),
        };
        let wide = width(&sign);
        let y = area.bottom().saturating_sub(1);
        Some((Rect::new(area.right() - wide, y, wide, 1), sign))
    }

    /// Drawn after everything else: nothing may cover it (WR-UI-10).
    pub(super) fn render_sign(&self, frame: &mut Frame<'_>, area: Rect) {
        if let Some((rect, sign)) = self.sign(area) {
            frame.render_widget(Clear, rect);
            let sign = Paragraph::new(sign).style(self.theme.recording());
            frame.render_widget(sign, rect);
        }
    }

    /// Where windows may be: the last row stays free, unless there are few.
    pub(super) fn window_area(&self, area: Rect) -> Rect {
        Rect {
            height: area.height - u16::from(area.height > 6),
            ..area
        }
    }

    /// The one gesture that cuts (WR-UI-10): it also turns remote access off, or the browser
    /// would be back within seconds.
    pub(super) fn cut_browsers(&mut self, effects: &mut Vec<Effect>) {
        if self.browsers.connected().is_empty() {
            self.notice = Some(Notice::Text(self.texts.get("tui.browsers.none_connected")));
        } else {
            effects.push(Effect::CutBrowsers);
        }
    }

    /// Whether a click at (`col`, `row`) is on the sign or on the note about the cut, which come
    /// before everything else.
    pub(super) fn click_sign(
        &mut self,
        area: Rect,
        (col, row): (u16, u16),
        effects: &mut Vec<Effect>,
    ) -> bool {
        let sign = self.sign(area);
        if sign.is_some_and(|(rect, _)| hits::contains(rect, col, row)) {
            self.help = false;
            if self.page().is_some_and(|(page, _)| page == Page::Connected) {
                self.overlay = None;
                self.field_again();
                return true;
            }
            if let Some(Overlay::Input(input)) = &self.overlay
                && input.is_changed()
            {
                self.browsers.under.extend(self.overlay.take());
            }
            self.open_page(Page::Connected, effects);
            return true;
        }
        let note = self.note_box(area);
        if self.overlay.is_none() && note.is_some_and(|(outer, _)| hits::contains(outer, col, row))
        {
            self.browsers.note = None;
            return true;
        }
        false
    }

    /// Shows the field again that the sign's menu took the place of.
    pub(super) fn field_again(&mut self) {
        if self.overlay.is_none() {
            self.overlay = self.browsers.under.pop();
        }
    }

    /// The fields that are open, the one in front first.
    pub(super) fn fields(&mut self) -> impl Iterator<Item = &mut Input> {
        let under = self.browsers.under.iter_mut().rev();
        let all = self.overlay.iter_mut().chain(under);
        all.filter_map(|open| match open {
            Overlay::Input(input) => Some(input),
            _ => None,
        })
    }

    /// Drops the fields that wait behind the sign's menu, but for those that `stay`.
    pub(super) fn keep_fields(&mut self, stay: impl Fn(&Overlay) -> bool) {
        self.browsers.under.retain(stay);
    }

    /// The service's word on remote access; `None` when it gives none. `true` if a browser came
    /// since the last time: that rings, also with the sounds turned off, as it is a warning.
    #[must_use]
    pub fn browsers_told(&mut self, status: Option<RemoteStatus>) -> bool {
        let last = status.as_ref().map(|s| s.last_arrival);
        self.browsers.status = status;
        if self.page().is_some_and(|(page, _)| page == Page::Connected) {
            self.refresh_page();
        }
        last.is_some_and(|last| self.browsers.arrivals.news(last))
    }

    /// A browser was forgotten here; `text` says what that did.
    pub fn browser_forgotten(&mut self, text: String) {
        self.browsers.note = Some((Instant::now(), text));
    }

    /// Remote access was turned off here; `text` says what that did.
    pub fn browsers_cut(&mut self, text: String) {
        self.browsers.note = Some((Instant::now(), text));
        self.browsers.code = None;
        if let Some(status) = &mut self.browsers.status {
            status.on = false;
            status.connected.clear();
        }
    }

    /// The note about the cut: where it is, and its lines.
    fn note_box(&self, area: Rect) -> Option<(Rect, Vec<String>)> {
        let on_page = matches!(
            &self.overlay,
            Some(Overlay::Panel(panel)) if panel.page == Some(Page::Browsers)
        );
        let text = self.browsers.note().filter(|_| !on_page)?;
        let panes = self.panes(area);
        let width = NOTE_WIDTH.min(panes.width.saturating_sub(2));
        let mut lines = wrap(text, width.saturating_sub(4));
        // At the top, as people type further down; a question's card has that place first.
        let top = self
            .card(area)
            .map_or(panes.y + 1, |card| card.outer.y + card.outer.height);
        // Cut short where there is little room: its beginning still says what happened.
        let room = (panes.y + panes.height).checked_sub(top + 3)?;
        lines.truncate(usize::from(room));
        let height = u16::try_from(lines.len()).ok()?.checked_add(2)?;
        let x = panes.x + panes.width - width - 1;
        (!lines.is_empty()).then(|| (Rect::new(x, top, width, height), lines))
    }

    pub(super) fn note_rect(&self, area: Rect) -> Option<Rect> {
        self.note_box(area).map(|(outer, _)| outer)
    }

    pub(super) fn render_note(&self, frame: &mut Frame<'_>, area: Rect, theme: &Theme) {
        let Some((outer, lines)) = self.note_box(area) else {
            return;
        };
        frame.render_widget(Clear, outer);
        let block = Block::bordered().border_style(theme.warning_line());
        frame.render_widget(block.style(theme.raised()), outer);
        for (y, line) in (outer.y + 1..).zip(lines) {
            let row = Rect::new(outer.x + 2, y, outer.width - 4, 1);
            frame.render_widget(Paragraph::new(line), row);
        }
    }

    /// Whether a browser is connected now.
    pub(super) fn is_watched(&self) -> bool {
        !self.browsers.connected().is_empty()
    }

    fn logged_in(&self) -> bool {
        self.team.account.is_some() && !self.team.lost()
    }

    pub(super) fn browsers_on(&self) -> bool {
        let status = self.browsers.status.as_ref();
        self.logged_in() && status.is_some_and(|status| status.on)
    }

    pub(super) fn browsers_lines(&self) -> Vec<String> {
        let texts = &self.texts;
        if !self.logged_in() {
            return vec![texts.get("tui.browsers.login")];
        }
        if self.browsers.old_service {
            return vec![texts.get("error.older_service")];
        }
        let mut lines: Vec<String> = self.browsers.error.iter().cloned().collect();
        lines.extend(self.browsers.note().map(str::to_owned));
        if !lines.is_empty() {
            lines.push(String::new());
        }
        let Some(status) = self.browsers.status.as_ref().filter(|s| s.on) else {
            lines.push(texts.get("tui.browsers.about"));
            return lines;
        };
        lines.push(texts.get("remote.on"));
        lines.extend(status.connected.iter().map(|c| {
            let (name, time) = (
                shown(&c.label, &c.browser_id),
                lasted(texts, now_ms() - c.since_ms),
            );
            texts.fmt("remote.connected", &[("browser", &name), ("time", &time)])
        }));
        if status.browsers.is_empty() {
            lines.push(texts.get("tui.browsers.none"));
        }
        lines
    }

    /// What the sign opens: who is connected, and how to end it.
    pub(super) fn connected_panel(&self) -> Panel {
        let texts = &self.texts;
        let each = self.browsers.connected().iter().map(|c| {
            let name = shown(&c.label, &c.browser_id);
            format!("{name} · {}", lasted(texts, now_ms() - c.since_ms))
        });
        let also = texts.get("tui.marker.also_off");
        let settings = Action::OpenPage(Page::Browsers);
        Panel {
            page: Some(Page::Connected),
            // In the corner, above the sign.
            at: Some((u16::MAX, u16::MAX)),
            title: texts.get("tui.marker.connected"),
            lines: each.chain([String::new(), also]).collect(),
            items: vec![
                self.item("tui.marker.disconnect", Action::TurnBrowsersOff),
                self.item("tui.marker.settings", settings),
            ],
            ..Panel::default()
        }
    }

    pub(super) fn browsers_items(&self) -> Vec<Item> {
        let mut items = Vec::new();
        if !self.logged_in() {
            items.push(self.item("tui.browsers.go_login", Action::OpenPage(Page::Team)));
        } else if self.browsers.old_service {
            // Nothing to offer until the service is a newer one.
        } else if let Some(status) = self.browsers.status.as_ref().filter(|s| s.on) {
            items.push(self.item("tui.browsers.pair", Action::OpenPage(Page::PairBrowser)));
            items.extend(status.browsers.iter().map(|b| {
                let name = shown(&b.label, &b.id);
                let used = iso8601_utc(b.last_used_at_ms);
                let day = used.get(..10).unwrap_or_default();
                let args = [("browser", name.as_str()), ("day", day)];
                let label = self.texts.fmt("tui.browsers.forget", &args);
                let id = b.id.clone();
                Item::new(label, Action::AskForgetBrowser { id, name })
            }));
            items.push(self.item("tui.browsers.turn_off", Action::TurnBrowsersOff));
        } else if self.browsers.status.is_some() {
            items.push(self.item("tui.browsers.turn_on", Action::TurnBrowsersOn));
        }
        items.push(self.item("tui.menu.back", Action::OpenPage(Page::Settings)));
        items
    }

    /// What a paired browser may do comes before the code; then the code and where it goes;
    /// then what came of it.
    pub(super) fn pair_lines(&self) -> Vec<String> {
        let texts = &self.texts;
        let mut lines: Vec<String> = self.browsers.error.iter().cloned().collect();
        let Some(code) = &self.browsers.code else {
            lines.extend([
                texts.get("remote.allows"),
                String::new(),
                texts.get("tui.pair.only_yours"),
            ]);
            return lines;
        };
        let ended = match self.browsers.outcome() {
            Some(PairState::Waiting { expires_in_secs }) => {
                let left = format!("{}:{:02}", expires_in_secs / 60, expires_in_secs % 60);
                lines.extend([
                    texts.fmt("tui.pair.open", &[("server", &code.server)]),
                    texts.fmt("tui.pair.choose", &[("name", &code.computer)]),
                    texts.get("tui.pair.type"),
                    String::new(),
                    code.code.0.clone(),
                    String::new(),
                    texts.fmt("tui.pair.waits", &[("left", &left)]),
                ]);
                return lines;
            }
            Some(PairState::Paired { browser_id, label }) => {
                let name = shown(label, browser_id);
                lines.push(texts.fmt("tui.pair.paired", &[("browser", &name)]));
                return lines;
            }
            Some(PairState::Expired) => "tui.pair.expired",
            Some(PairState::UsedUp) => "tui.pair.used_up",
            Some(PairState::NotSaved) => "error.pair_not_saved",
            Some(PairState::None | PairState::Withdrawn) => "error.pair_withdrawn",
            None => "error.pair_replaced",
        };
        lines.push(texts.get(ended));
        lines
    }

    pub(super) fn pair_items(&self) -> Vec<Item> {
        let back = self.item("tui.menu.back", Action::OpenPage(Page::Browsers));
        let first = match (&self.browsers.code, self.browsers.outcome()) {
            (None, _) => Some(self.item("tui.pair.make", Action::PairBrowser)),
            (_, Some(PairState::Waiting { .. })) => {
                Some(self.item("tui.pair.copy", Action::CopyPairCode))
            }
            (_, Some(PairState::Paired { .. })) => None,
            (_, Some(PairState::None | PairState::Withdrawn)) => None,
            _ => Some(self.item("tui.pair.again", Action::PairBrowser)),
        };
        first.into_iter().chain([back]).collect()
    }

    /// Before one of the windows opens: what is over is not shown again.
    pub(super) fn open_browsers(&mut self) {
        self.browsers.error = None;
        let waits = matches!(self.browsers.outcome(), Some(PairState::Waiting { .. }));
        if !waits {
            self.browsers.code = None;
        }
    }

    pub(super) fn browser_action(&mut self, action: Action, effects: &mut Vec<Effect>) {
        self.browsers.error = None;
        match action {
            // The one before is still on its way.
            Action::TurnBrowsersOn | Action::PairBrowser if self.browsers.busy => {}
            Action::TurnBrowsersOn => {
                self.browsers.busy = true;
                self.browsers.note = None;
                effects.push(Effect::TurnBrowsersOn);
            }
            Action::TurnBrowsersOff => effects.push(Effect::CutBrowsers),
            Action::PairBrowser => {
                self.browsers.busy = true;
                effects.push(Effect::PairBrowser);
            }
            Action::CopyPairCode => {
                if let Some(code) = &self.browsers.code {
                    self.notice = Some(Notice::Copied(code.code.0.chars().count()));
                    effects.push(Effect::CopyPairCode);
                }
            }
            Action::AskForgetBrowser { id, name } => {
                let ask = self.texts.fmt("tui.browsers.ask", &[("browser", &name)]);
                self.overlay = Some(Overlay::Panel(Panel {
                    title: self.texts.get("tui.browsers.ask_title"),
                    lines: vec![ask],
                    items: vec![
                        self.item("tui.browsers.keep", Action::OpenPage(Page::Browsers)),
                        self.item("tui.browsers.forget_now", Action::ForgetBrowser(id)),
                    ],
                    ..Panel::default()
                }));
            }
            Action::ForgetBrowser(id) => {
                let mut known = self.browsers.status.iter().flat_map(|s| &s.browsers);
                let name = known.find(|b| b.id == id).map(|b| shown(&b.label, &b.id));
                self.browsers.forgetting = name.unwrap_or_else(|| id.clone());
                self.browsers.note = None;
                effects.push(Effect::ForgetBrowser { id });
                self.open_page(Page::Browsers, effects);
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use weavr_types::{Layout, SessionId, SplitDir};

    use super::super::view::render;
    use super::*;
    use crate::ipc::RemoteBrowser;
    use crate::messages::Messages;

    const AREA: Rect = Rect {
        x: 0,
        y: 0,
        width: 80,
        height: 24,
    };
    const CUT: &[Effect] = &[Effect::CutBrowsers];
    const CODE: &str = "7K3M-Q2XV-9TBD-H4NE";

    fn sid(c: char) -> SessionId {
        SessionId::parse(&format!("ses_{}", c.to_string().repeat(32))).unwrap()
    }

    fn rows(app: &App, area: Rect) -> Vec<String> {
        let mut terminal = Terminal::new(TestBackend::new(area.width, area.height)).unwrap();
        terminal.draw(|f| render(app, f)).unwrap();
        let buf = terminal.backend().buffer();
        let row = |y| (0..area.width).map(|x| buf[(x, y)].symbol()).collect();
        (0..area.height).map(row).collect()
    }

    fn screen(app: &App) -> String {
        rows(app, AREA).join("\n")
    }

    fn has_sign(app: &App) -> bool {
        rows(app, AREA)[23].ends_with(" ● REC ")
    }

    /// The window's text without its border and line breaks.
    fn said(app: &App) -> String {
        let text = screen(app).replace(['│', '┃'], " ");
        text.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    /// Logged in, with a running session and remote access on.
    fn app() -> App {
        let mut app = App::new(
            "C:/proje/ön-yüz".into(),
            Layout::new(Some(sid('a'))),
            Vec::new(),
        );
        app.speak(Messages::for_language("tr"));
        app.add_session(sid('a'), "api".into(), 56, 20);
        app.team.account = Some(("elif".into(), "https://weavr.example.org".into()));
        let _ = app.browsers_told(Some(status(&[])));
        app.fit_sessions(AREA);
        app
    }

    fn status(connected: &[&str]) -> RemoteStatus {
        let connected = connected.iter().enumerate();
        RemoteStatus {
            on: true,
            connected: connected
                .map(|(i, label)| RemoteConnected {
                    browser_id: format!("rbr_{i}112131415161718191a1b1c"),
                    label: (*label).into(),
                    since_ms: now_ms() - 65 * 60_000,
                })
                .collect(),
            ..RemoteStatus::default()
        }
    }

    fn with_browser() -> App {
        let mut app = app();
        let _ = app.browsers_told(Some(status(&["Chrome · Android"])));
        app
    }

    fn press(app: &mut App, col: u16, row: u16) -> Vec<Effect> {
        let report = format!("\x1b[<0;{};{}M", col + 1, row + 1);
        app.on_keys(report.as_bytes(), AREA)
    }

    /// Clicks where the text is on the screen.
    fn click(app: &mut App, text: &str) -> Vec<Effect> {
        let all = rows(app, AREA);
        let found = all.iter().enumerate().find_map(|(y, row)| {
            let at = row.find(text)?;
            Some((hits::width(&row[..at]) + 1, u16::try_from(y).unwrap()))
        });
        let (col, row) = found.unwrap_or_else(|| panic!("no {text:?} in\n{}", all.join("\n")));
        app.a_while_later(AREA);
        press(app, col, row)
    }

    /// Opens what the sign leads to.
    fn press_sign(app: &mut App) {
        app.a_while_later(AREA);
        assert!(press(app, 75, 23).is_empty(), "a click cuts nothing off");
        assert_eq!(app.overlay_page(), Some(Page::Connected));
        app.a_while_later(AREA);
    }

    #[test]
    fn the_menu_of_the_sign_names_every_browser_also_with_a_long_or_no_name() {
        let long = "x".repeat(64);
        let mut app = app();
        let _ = app.browsers_told(Some(status(&[&long, "Safari", ""])));
        press_sign(&mut app);
        let all = said(&app);
        for part in ["Tarayıcı bağlı", "xxxxxxxx", "Safari · ", "rbr_21121"] {
            assert!(all.contains(part), "{part}: {all}");
        }
        assert_eq!(all.matches("1 saat 5 dakikadır").count(), 3, "{all}");
        assert!(all.contains("uzaktan erişim de kapanır"), "{all}");
        assert_eq!(click(&mut app, "Bağlantıyı kes"), CUT);
        assert!(app.overlay.is_none());
        let mut app = with_browser();
        press_sign(&mut app);
        click(&mut app, "Uzaktan erişim ayarları");
        assert_eq!(app.overlay_page(), Some(Page::Browsers));
    }

    /// Neither a program in a terminal nor a window of the interface gets over the sign, and a
    /// program's imitation stays in its pane.
    #[test]
    fn nothing_covers_the_sign() {
        let mut app = with_browser();
        assert!(has_sign(&app));
        let same = |app: &App, what: &str| assert!(has_sign(app), "{what}:\n{}", screen(app));
        // Everywhere on its screen, and past its end.
        let mut noise = String::from("\x1b[?1049h\x1b[r");
        for row in 1..=40 {
            noise += &format!("\x1b[{row};1H{}", "#".repeat(200));
        }
        app.on_output(&sid('a'), noise.as_bytes());
        same(&app, "output");
        let _ = app.browsers_told(Some(status(&[])));
        app.on_output(&sid('a'), "\x1b[2J\x1b[40;1H ● REC ".as_bytes());
        assert!(!has_sign(&app), "only in its pane");
        let _ = app.browsers_told(Some(status(&["Chrome · Android"])));

        for keys in [
            "\x02?", "\x02s", "\x02w", "\x02m", "\x02t", "\x02,", "\x02 ", "\x02 t", "\x02/x",
            "\x02y",
        ] {
            app.on_keys(keys.as_bytes(), AREA);
            same(&app, keys);
            app.help = false;
            app.overlay = None;
        }
        let items = (0..40).map(|i| Item::new(format!("{i}"), Action::CloseTab(i)));
        app.overlay = Some(Overlay::Panel(Panel {
            at: Some((70, 21)),
            lines: vec!["x".into(); 40],
            items: items.collect(),
            ..Panel::default()
        }));
        same(&app, "a menu that is too long");
        app.overlay = None;
        app.browsers.note = Some((Instant::now(), "y".repeat(400)));
        same(&app, "the note");
        app.browsers.note = None;
        app.notice = Some(Notice::Text("z".repeat(400)));
        same(&app, "a long message");
        app.on_keys(b"\x02", AREA);
        app.tick(Instant::now() + super::super::keysheet::SHEET_AFTER);
        assert!(screen(&app).contains("Ctrl+B, sonra"));
        same(&app, "the key sheet");
    }

    /// WR-UI-10: one key, or the sign and its menu, whatever is open. Nothing of it reaches a
    /// session.
    #[test]
    fn a_browser_is_cut_off_from_everywhere() {
        let open: [fn(&mut App); 7] = [
            |_| {},
            |app| app.help = true,
            |app| {
                app.on_keys(b"\x02 metin", AREA);
            },
            |app| app.open_page(Page::Settings, &mut Vec::new()),
            |app| {
                app.on_keys(b"\x02,", AREA);
            },
            |app| app.show_text("x".into()),
            |app| {
                app.on_keys(b"\x02/metin", AREA);
            },
        ];
        for open in open {
            let mut app = with_browser();
            open(&mut app);
            assert!(app.on_keys(b"\x02", AREA).is_empty());
            assert_eq!(app.on_keys(b"k", AREA), CUT);
            let mut app = with_browser();
            open(&mut app);
            press_sign(&mut app);
            assert_eq!(click(&mut app, "Bağlantıyı kes"), CUT);
        }
        let mut app = app();
        assert!(app.on_keys(b"\x02k", AREA).is_empty());
        assert!(
            said(&app).contains("Şu an bağlı tarayıcı yok"),
            "{}",
            said(&app)
        );
        assert!(press(&mut app, 75, 23).is_empty());
        assert!(app.overlay.is_none());
    }

    /// What was typed is still there after a look at the browsers.
    #[test]
    fn a_field_comes_back_when_the_menu_of_the_sign_closes() {
        for leave in [&b"\x1b"[..], b"\r"] {
            let mut app = with_browser();
            app.on_keys("\x02,yarım".as_bytes(), AREA);
            press_sign(&mut app);
            app.on_keys(leave, AREA);
            app.on_idle(AREA);
            assert!(screen(&app).contains("yarım"), "{}", screen(&app));
        }
        let mut app = with_browser();
        app.on_keys("\x02,yarım".as_bytes(), AREA);
        press_sign(&mut app);
        let _ = app.browsers_told(Some(status(&[])));
        app.refresh_page();
        assert!(screen(&app).contains("yarım"), "nobody is connected");
    }

    /// What the settings say of remote access.
    fn remote_row(app: &App) -> String {
        let Some(Overlay::Form(form)) = &app.overlay else {
            panic!("no settings")
        };
        let row = form.rows.iter().find(|r| r.label == "Uzaktan erişim…");
        row.map(|r| r.value.clone()).unwrap_or_default()
    }

    /// The panes keep their size, and the settings say how it stands.
    #[test]
    fn a_connected_browser_takes_no_row() {
        let mut app = with_browser();
        assert!(app.fit_sessions(AREA).is_empty());
        click(&mut app, "Ayarlar");
        assert_eq!(remote_row(&app), "açık");
    }

    /// The person never read a manual and uses the mouse (AC-4).
    #[test]
    fn ac_4_the_settings_turn_it_on_pair_and_forget_by_mouse() {
        let mut app = app();
        let _ = app.browsers_told(Some(RemoteStatus::default()));
        click(&mut app, "Ayarlar");
        assert_eq!(remote_row(&app), "kapalı");
        assert!(click(&mut app, "Uzaktan erişim…").is_empty());
        assert!(
            said(&app).contains("telefonundan kullanırsın"),
            "says what it is for"
        );
        assert_eq!(click(&mut app, " Aç "), [Effect::TurnBrowsersOn]);
        app.browsers.busy = false;
        let _ = app.browsers_told(Some(status(&[])));
        app.refresh_page();
        assert!(said(&app).contains("Sıradaki adım: tarayıcı eşleştir"));

        // What the browser may do comes before the code.
        assert!(click(&mut app, "Tarayıcı eşleştir").is_empty());
        for part in [
            "onlara yazar",
            "90 gün",
            "senin yapabildiğin her şeyi yapabilir",
            "kendi tarayıcına",
        ] {
            assert!(said(&app).contains(part), "{part}: {}", said(&app));
        }
        assert_eq!(
            click(&mut app, "Eşleştirme kodunu göster"),
            [Effect::PairBrowser]
        );
        offered(
            &mut app,
            PairState::Waiting {
                expires_in_secs: 299,
            },
        );
        for part in [CODE, "https://weavr.example.org", "İş bilgisayarı", "4:59"] {
            assert!(said(&app).contains(part), "{part}: {}", said(&app));
        }
        assert_eq!(click(&mut app, "Kodu kopyala"), [Effect::CopyPairCode]);
        assert!(!format!("{:?}", app.overlay).contains("7K3M"));

        let label = "Chrome · Android".to_owned();
        let id = "rbr_1112131415161718191a1b1c".to_owned();
        offered(
            &mut app,
            PairState::Paired {
                browser_id: id.clone(),
                label: label.clone(),
            },
        );
        assert!(said(&app).contains("Eşleşti: Chrome · Android"));
        assert!(!said(&app).contains(CODE));
        let mut now = status(&[]);
        now.browsers = vec![RemoteBrowser {
            id: id.clone(),
            label,
            paired_at_ms: 1_766_400_000_000,
            last_used_at_ms: 1_766_400_000_000,
        }];
        let _ = app.browsers_told(Some(now));
        click(&mut app, "Geri");
        assert!(app.browsers.code.is_none(), "it is over");

        assert!(click(&mut app, "Unut: Chrome").is_empty(), "asks first");
        assert!(said(&app).contains("Chrome · Android unutulsun mu?"));
        assert_eq!(click(&mut app, " Unut "), [Effect::ForgetBrowser { id }]);
        assert_eq!(app.browsers.forgetting, "Chrome · Android");
        // What that did is said on the page it goes back to.
        app.browser_forgotten("Unutuldu: Chrome".into());
        app.refresh_page();
        assert!(said(&app).contains("Unutuldu: Chrome"), "{}", said(&app));
        assert_eq!(click(&mut app, "Kapat ve bağlı"), CUT);
    }

    fn offered(app: &mut App, pairing: PairState) {
        app.browsers.busy = false;
        app.browsers.code = Some(Code {
            code: PairCode(CODE.into()),
            offer: 3,
            server: "https://weavr.example.org".into(),
            computer: "İş bilgisayarı".into(),
        });
        let _ = app.browsers_told(Some(RemoteStatus {
            offer: 3,
            pairing,
            ..status(&[])
        }));
        app.refresh_page();
        app.a_while_later(AREA);
    }

    #[test]
    fn ac_4_the_same_by_keyboard() {
        let mut app = app();
        let _ = app.browsers_told(Some(RemoteStatus::default()));
        app.on_keys(b"\x02s", AREA);
        app.on_keys("\x1b[B".repeat(8).as_bytes(), AREA);
        app.on_keys(b"\r", AREA);
        app.a_while_later(AREA);
        assert_eq!(app.on_keys(b"\r", AREA), [Effect::TurnBrowsersOn]);
        app.browsers.busy = false;
        let _ = app.browsers_told(Some(status(&[])));
        app.refresh_page();
        app.a_while_later(AREA);
        assert!(app.on_keys(b"\r", AREA).is_empty());
        app.a_while_later(AREA);
        assert_eq!(app.on_keys(b"\r", AREA), [Effect::PairBrowser]);
        offered(&mut app, PairState::Waiting { expires_in_secs: 9 });
        assert!(said(&app).contains("0:09"));
        assert_eq!(app.on_keys(b"\r", AREA), [Effect::CopyPairCode]);
        app.on_keys(b"\x1b[B\r", AREA);
        assert_eq!(app.on_keys(b"\x1b[B\r", AREA), CUT);
    }

    #[test]
    fn a_code_that_is_over_offers_a_new_one() {
        for (state, text) in [
            (PairState::Expired, "süresi doldu"),
            (PairState::UsedUp, "yanlış kod denendi"),
            (PairState::NotSaved, "kaydedilemedi"),
        ] {
            let mut app = app();
            app.open_page(Page::PairBrowser, &mut Vec::new());
            offered(&mut app, state);
            assert!(said(&app).contains(text), "{}", said(&app));
            assert!(!said(&app).contains(CODE));
            assert_eq!(click(&mut app, "Yeni kod göster"), [Effect::PairBrowser]);
        }
        // Somebody asked for another one elsewhere.
        let mut app = app();
        app.open_page(Page::PairBrowser, &mut Vec::new());
        offered(&mut app, PairState::Waiting { expires_in_secs: 9 });
        app.browsers.status.as_mut().unwrap().offer = 4;
        app.refresh_page();
        assert!(!said(&app).contains(CODE), "{}", said(&app));
    }

    #[test]
    fn without_an_account_the_window_leads_to_the_login() {
        let mut app = app();
        app.team.account = None;
        app.open_page(Page::Browsers, &mut Vec::new());
        assert!(said(&app).contains("önce giriş yap"), "{}", said(&app));
        assert!(!said(&app).contains(" Aç "));
        click(&mut app, " Giriş yap ");
        assert_eq!(app.overlay_page(), Some(Page::Team));
    }

    impl App {
        fn overlay_page(&self) -> Option<Page> {
            match &self.overlay {
                Some(Overlay::Panel(panel)) => panel.page,
                _ => None,
            }
        }
    }

    /// §3.1 item 7: said once, and nothing to click away.
    #[test]
    fn after_a_cut_the_interface_says_what_may_go_on() {
        let mut app = with_browser();
        let dir = tempfile::tempdir().unwrap();
        let paths = crate::paths::StatePaths::at(dir.path());
        let done = crate::ipc::RemoteCut {
            saved: true,
            used: true,
            typed_in: vec!["api".into(), "derleme".into()],
        };
        let text = crate::browsers::cut(&app.texts, &paths, &done, crate::browsers::FEW);
        app.browsers_cut(text);
        for part in [
            "Uzaktan erişim kapatıldı",
            "hâlâ çalışıyor olabilir",
            "bitir: api, derleme",
            "ele geçirilmiş say",
        ] {
            // Without the left column, whose rows would stand between the words.
            let beside = |l: &str| l.chars().skip(22).collect::<String>();
            let text: Vec<String> = screen(&app).lines().map(beside).collect();
            let text = text.join(" ").replace(['│', '┃'], " ");
            let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
            assert!(text.contains(part), "{part}: {text}");
        }
        assert!(!has_sign(&app));
        // Typing goes on as before.
        let typed = app.on_keys(b"ls", AREA);
        assert!(matches!(&typed[..], [Effect::Input { .. }]));
        assert!(said(&app).contains("hâlâ çalışıyor"));
        let mut clicked = with_browser();
        clicked.browsers_cut("bitti".into());
        assert!(click(&mut clicked, "bitti").is_empty());
        assert!(!said(&clicked).contains("bitti"));
        // Little room: at least how it begins.
        app.fit_sessions(Rect::new(0, 0, 80, 9));
        let small = rows(&app, Rect::new(0, 0, 80, 9)).join(" ");
        assert!(small.contains("Uzaktan erişim kapatıldı"), "{small}");
        app.browsers.note.as_mut().unwrap().0 -= NOTE;
        assert!(!said(&app).contains("hâlâ çalışıyor"));
    }

    #[test]
    fn a_browser_that_comes_rings_once() {
        let mut app = app();
        let said = |last_arrival, labels: &[&str]| {
            Some(RemoteStatus {
                last_arrival,
                ..status(labels)
            })
        };
        assert!(app.browsers_told(said(7, &["Chrome"])));
        assert!(!app.browsers_told(said(7, &["Chrome"])));
        assert!(!app.browsers_told(None));
        assert!(!app.browsers_told(said(7, &[])));
        // Gone again before this interface asked.
        assert!(app.browsers_told(said(9, &[])));
        // The service started anew.
        assert!(!app.browsers_told(said(0, &[])));
        assert!(app.browsers_told(said(12, &["Chrome"])));
        // The first word an interface hears.
        let mut opened = App::new("C:/proje".into(), Layout::new(None), Vec::new());
        assert!(!opened.browsers_told(said(12, &["Chrome"])));
    }

    /// §3.7 item 2, AC-12.
    #[test]
    fn ac_12_a_pane_shows_the_browsers_size_and_says_so() {
        let mut app = app();
        let size = |app: &App, id| {
            let (rows, cols) = app.sessions[&sid(id)].parser.screen().size();
            (rows.get(), cols.get())
        };
        let split = app.layout.focused_split();
        app.add_session(sid('b'), "web".into(), 20, 20);
        app.layout.assign(split, sid('b'));
        app.fit_sessions(AREA);
        app.on_resized(&sid('a'), (120, 50), true);
        // Drawn for 120 columns: in the pane's own size it would wrap.
        let line = format!("BAŞ{}SON\r\nikinci", "-".repeat(100));
        app.on_snapshot(&sid('a'), line.as_bytes());
        let all = rows(&app, AREA);
        assert!(
            all[2].contains("BAŞ---") && !screen(&app).contains("SON"),
            "{}",
            screen(&app)
        );
        assert!(all[3].contains("ikinci"));
        assert!(
            !all[2].split('│').next_back().unwrap().contains("--"),
            "only its pane"
        );
        assert!(screen(&app).contains("boyut tarayıcıda"));
        // A new size of the window is told, and changes nothing here.
        let wide = Rect::new(0, 0, 100, 30);
        assert_eq!(app.fit_sessions(wide).len(), 2);
        assert_eq!(size(&app, 'a'), (50, 120));
        assert_eq!(size(&app, 'b').0, 26);
        app.on_resized(&sid('a'), (37, 26), false);
        assert_eq!(size(&app, 'a').0, 26);
        assert!(!screen(&app).contains("boyut tarayıcıda"));
    }

    trait FocusedSplit {
        fn focused_split(&mut self) -> weavr_types::PaneId;
    }

    impl FocusedSplit for Layout {
        fn focused_split(&mut self) -> weavr_types::PaneId {
            let focus = self.active().unwrap().focus;
            self.split(focus, SplitDir::SideBySide).unwrap()
        }
    }

    /// Not a check: prints the screens for a person to look at.
    #[test]
    #[ignore = "prints screens"]
    fn screens() {
        for language in ["tr", "en"] {
            for (width, height) in [(80, 24), (120, 30)] {
                let area = Rect::new(0, 0, width, height);
                let mut app = with_browser();
                app.speak(Messages::for_language(language));
                let show = |app: &App, what: &str| {
                    println!(
                        "== {language} {width} {what}\n{}",
                        rows(app, area).join("\n")
                    );
                };
                app.fit_sessions(area);
                app.on_output(&sid('a'), b"> npm run build\r\nready in 2.1 s\r\n> ");
                show(&app, "marker");
                app.open_page(Page::Settings, &mut Vec::new());
                show(&app, "settings");
                let mut on = status(&["Chrome · Android"]);
                on.browsers = vec![RemoteBrowser {
                    id: "rbr_1".into(),
                    label: "Chrome · Android".into(),
                    paired_at_ms: 1_766_400_000_000,
                    last_used_at_ms: 1_766_400_000_000,
                }];
                let _ = app.browsers_told(Some(on));
                app.open_page(Page::Browsers, &mut Vec::new());
                show(&app, "browsers");
                let _ = app.browsers_told(Some(RemoteStatus::default()));
                app.refresh_page();
                show(&app, "browsers off");
                app.open_page(Page::PairBrowser, &mut Vec::new());
                show(&app, "pair");
                offered(
                    &mut app,
                    PairState::Waiting {
                        expires_in_secs: 299,
                    },
                );
                show(&app, "code");
                app.overlay = None;
                let paths = crate::paths::StatePaths::at(std::path::Path::new("C:/weavr"));
                let names = ["api".to_owned()];
                let done = crate::ipc::RemoteCut {
                    saved: true,
                    used: true,
                    typed_in: names.to_vec(),
                };
                let few = crate::browsers::FEW;
                app.browsers_cut(crate::browsers::cut(&app.texts, &paths, &done, few));
                app.on_resized(&sid('a'), (45, 30), true);
                show(&app, "cut, and a pane with the browser's size");
                app.browsers.note = None;
                let done = crate::ipc::RemoteCut {
                    typed_in: vec!["api".into()],
                    ..done
                };
                let text = crate::browsers::forgotten(&app.texts, &paths, "Chrome", &done, few);
                app.browser_forgotten(text);
                let _ = app.browsers_told(Some(status(&[])));
                app.open_page(Page::Browsers, &mut Vec::new());
                show(&app, "forgotten");
                app.overlay = None;
                app.browsers.note = None;
                let _ = app.browsers_told(Some(status(&["Chrome"])));
                app.help = true;
                show(&app, "help");
            }
        }
    }
}
