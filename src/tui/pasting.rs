//! Pasting into a terminal, whichever way it came: from the terminal Weavr runs in, or from
//! Weavr's own menu. A program that asked for it gets the text as one paste. Any other would run
//! each line at once, so the person is asked first when there is a line break.

use std::sync::Arc;

use weavr_types::{SessionId, is_shown};

use super::app::{App, Effect, Notice};
use super::hits::clip;
use super::overlay::{Action, Overlay, Panel};

/// Lines of the text the question shows, and the columns of each.
const SHOWN_LINES: usize = 5;
const SHOWN_COLS: u16 = 64;
/// Sets the text apart from what Weavr says itself.
const MARGIN: &str = "│ ";

/// The text that waits for an answer. It is not in `Debug` output, which names windows and
/// would grow with it (WR-SEC-07).
#[derive(Clone, PartialEq, Eq)]
pub struct Pasted(Arc<str>);

impl std::fmt::Debug for Pasted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} bytes", self.0.len())
    }
}

/// A line of the text as the person sees it: what would steer the terminal, hide or turn letters
/// has a sign in its place.
fn visible(line: &str) -> String {
    let sign = |c: char| match c {
        '\t' => ' ',
        '\0'..='\u{1f}' => char::from_u32(0x2400 + u32::from(c)).unwrap_or('\u{fffd}'),
        c if is_shown(c) => c,
        _ => '\u{fffd}',
    };
    // A letter can have several signs on it that take no column.
    let most = usize::from(SHOWN_COLS) * 4;
    clip(
        &line.chars().take(most).map(sign).collect::<String>(),
        SHOWN_COLS,
    )
}

impl App {
    /// The person's terminal pasted `bytes`, and no window is open.
    pub(super) fn on_paste(&mut self, bytes: &[u8], effects: &mut Vec<Effect>) {
        self.another_key();
        // The status bar says where the keys are gone.
        if self.is_nowhere() {
            return;
        }
        let text = String::from_utf8_lossy(bytes);
        if let Some(session) = self.running_session_in_focus() {
            self.agents.looked_at(session.as_str());
            match self.paste(&session, &text) {
                Some(bytes) => effects.push(Effect::Input { session, bytes }),
                None if self.overlay.is_some() => self.comes_unasked(),
                None => {}
            }
            return;
        }
        let Some(pane) = self.focused_pane() else {
            return self.pasted_nowhere();
        };
        if self.made.contains(&pane) && !has_break(&text) {
            return self.type_early(pane, text.as_bytes());
        }
        if self.ended_in(pane).is_some() {
            // The Enter behind it belongs to it and does not start the program again.
            self.ends_a_rest(text.as_bytes());
        }
        self.pasted_nowhere();
    }

    /// What `session` gets of `text`; `None` when that is nothing, or when the person is asked
    /// first. Every way to paste comes through here.
    pub fn paste(&mut self, session: &SessionId, text: &str) -> Option<Vec<u8>> {
        let Some(running) = self.running(session) else {
            self.pasted_nowhere();
            return None;
        };
        if !running.parser.screen().bracketed_paste() {
            if text.is_empty() {
                return None;
            }
            if has_break(text) {
                self.ask_to_paste(session, text);
                return None;
            }
        }
        Some(self.pasted(session, text))
    }

    /// The person said yes. Only the terminal they were asked about gets it.
    pub(super) fn paste_lines(
        &mut self,
        session: SessionId,
        text: &Pasted,
        effects: &mut Vec<Effect>,
    ) {
        if self.running(&session).is_none() || self.pane_of(&session).is_none() {
            return self.pasted_nowhere();
        }
        let bytes = self.pasted(&session, &text.0);
        effects.push(Effect::Input { session, bytes });
    }

    /// Back to the live screen, then the bytes to send.
    fn pasted(&mut self, session: &SessionId, text: &str) -> Vec<u8> {
        if let Some(s) = self.sessions.get_mut(session) {
            s.parser.screen_mut().set_scrollback(0);
        }
        let bytes = self.paste_bytes(session, text);
        self.line_goes_on(session, &bytes);
        bytes
    }

    fn pasted_nowhere(&mut self) {
        self.notice = Some(Notice::Text(self.texts.get("tui.paste.nowhere")));
    }

    fn ask_to_paste(&mut self, session: &SessionId, text: &str) {
        let shown = text.replace("\r\n", "\n").replace('\r', "\n");
        let count = shown.lines().count();
        let (title, runs) = match count {
            1 => (self.texts.get("tui.paste.title_one"), "tui.paste.runs_one"),
            _ => {
                let count = [("count", &*count.to_string())];
                (self.texts.fmt("tui.paste.title", &count), "tui.paste.runs")
            }
        };
        let mut lines = vec![self.texts.get(runs), String::new()];
        let first = shown.lines().take(SHOWN_LINES);
        lines.extend(first.map(|line| format!("{MARGIN}{}", visible(line))));
        if count > SHOWN_LINES {
            lines.push(format!("{MARGIN}…"));
        }
        let paste = Action::PasteLines(session.clone(), Pasted(text.into()));
        self.overlay = Some(Overlay::Panel(Panel {
            title,
            lines,
            items: vec![
                self.item("tui.paste.not", Action::Dismiss),
                self.item("tui.paste.now", paste),
            ],
            ..Panel::default()
        }));
    }
}

fn has_break(text: &str) -> bool {
    text.contains(['\r', '\n'])
}

impl Overlay {
    /// Whether it asks about a paste: that is about a terminal, wherever its tab is.
    pub(super) fn asks_to_paste(&self) -> bool {
        let Overlay::Panel(panel) = self else {
            return false;
        };
        let paste = |action: &Action| matches!(action, Action::PasteLines(..));
        panel.items.iter().any(|item| paste(&item.action))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use std::time::{Duration, Instant};

    use ratatui::layout::Rect;
    use weavr_types::{Layout, SplitDir};

    use super::super::keys::{MouseButton, MouseEvent, MouseKind};
    use super::super::overlay::{Input, Purpose};
    use super::*;
    use crate::messages::Messages;

    const AREA: Rect = Rect::new(0, 0, 100, 30);
    const ASKS: &[u8] = b"\x1b[?2004h";
    const NOWHERE: &str = "Nothing was pasted: no program runs there.";

    fn sid(c: char) -> SessionId {
        SessionId::parse(&format!("ses_{}", c.to_string().repeat(32))).unwrap()
    }

    /// "api" has the keyboard, "tests" is beside it.
    fn app() -> App {
        let mut layout = Layout::new(Some(sid('a')));
        let left = layout.active().unwrap().focus;
        let right = layout.split(left, SplitDir::SideBySide).unwrap();
        layout.assign(right, sid('b'));
        layout.tabs[0].focus = left;
        let mut app = App::new("C:/code/shop-api".into(), layout, Vec::new());
        for (id, name) in [('a', "api"), ('b', "tests")] {
            app.add_session(sid(id), name.into(), 40, 20);
        }
        app.fit_sessions(AREA);
        app
    }

    fn paste_at(app: &mut App, text: &str, now: Instant) -> Vec<Effect> {
        let bytes = format!("\x1b[200~{text}\x1b[201~");
        app.on_keys_at(bytes.as_bytes(), AREA, now)
    }

    fn paste(app: &mut App, text: &str) -> Vec<Effect> {
        paste_at(app, text, Instant::now())
    }

    fn sent(id: char, text: &str) -> Vec<Effect> {
        let (session, bytes) = (sid(id), text.into());
        vec![Effect::Input { session, bytes }]
    }

    fn question(app: &App) -> &Panel {
        match &app.overlay {
            Some(Overlay::Panel(panel)) => panel,
            other => panic!("{other:?}"),
        }
    }

    fn said(app: &App) -> String {
        match &app.notice {
            Some(Notice::Text(text)) => text.clone(),
            other => panic!("{other:?}"),
        }
    }

    /// Chooses "Paste" once the window has been looked at.
    fn yes(app: &mut App) -> Vec<Effect> {
        app.a_while_later(AREA);
        app.on_keys(b"\x1b[B\r", AREA)
    }

    #[test]
    fn several_lines_go_to_an_agent_as_one_paste() {
        let mut app = app();
        app.on_output(&sid('a'), ASKS);
        let effects = paste(&mut app, "fix this:\r\n  a\n  b\x1b[201\n");
        assert_eq!(
            effects,
            sent('a', "\x1b[200~fix this:\r  a\r  b\x1b[201\r\x1b[201~")
        );
        assert!(app.overlay.is_none());
        // Nothing of it was sent off, so its line is still open.
        assert!(app.line_is_open());
        // An agent looks for a picture when an empty text is pasted.
        assert_eq!(paste(&mut app, ""), sent('a', "\x1b[200~\x1b[201~"));
    }

    #[test]
    fn one_line_goes_to_a_shell_as_it_is() {
        let mut app = app();
        // Neither the prefix nor F1 in it is Weavr's.
        assert_eq!(
            paste(&mut app, "git \x02c\x1bOP"),
            sent('a', "git \x02c\x1bOP")
        );
        assert!(app.overlay.is_none());
        assert_eq!(paste(&mut app, ""), vec![]);
        // The menu's item takes the same way.
        assert_eq!(app.paste(&sid('b'), "ls"), Some(b"ls".to_vec()));
    }

    #[test]
    fn line_breaks_are_asked_about_before_a_shell_gets_them() {
        for (text, title, runs) in [
            ("a\r\nb\nc", "Paste 3 lines?", "Each line runs at once."),
            ("a\rb\r", "Paste 2 lines?", "Each line runs at once."),
            ("ls\n", "Paste 1 line?", "It runs at once."),
            ("\r\n", "Paste 1 line?", "It runs at once."),
        ] {
            for menu in [false, true] {
                let mut app = app();
                match menu {
                    true => assert_eq!(app.paste(&sid('a'), text), None),
                    false => assert_eq!(paste(&mut app, text), vec![]),
                }
                let asked = question(&app);
                assert_eq!((&*asked.title, &*asked.lines[0]), (title, runs));
                let actions: Vec<_> = asked.items.iter().map(|i| &i.action).collect();
                assert!(
                    matches!(actions[..], [Action::Dismiss, Action::PasteLines(..)]),
                    "as before ending a program: {actions:?}"
                );
                assert_eq!(asked.selected, 0);
                let text = text.replace("\r\n", "\r").replace('\n', "\r");
                assert_eq!(yes(&mut app), sent('a', &text));
                assert!(app.overlay.is_none());
            }
        }
        let mut app = app();
        app.speak(Messages::for_language("tr"));
        paste(&mut app, "a\nb\nc");
        assert_eq!(question(&app).title, "3 satır yapıştırılsın mı?");
        assert_eq!(question(&app).lines[0], "Her satır hemen çalışır.");
    }

    #[test]
    fn a_paste_that_is_not_wanted_goes_nowhere() {
        for no in [&b"\r"[..], b"\x1b"] {
            let mut app = app();
            paste(&mut app, "a\nb");
            app.a_while_later(AREA);
            let mut effects = app.on_keys(no, AREA);
            effects.extend(app.on_idle(AREA));
            assert_eq!(effects, []);
            assert!(app.overlay.is_none());
        }
    }

    #[test]
    fn the_question_shows_the_first_lines_and_nothing_raw() {
        let mut app = app();
        let long = "x".repeat(500);
        let text = format!("  a\tb\x1b[31m\u{202e}c\x07\n{long}\n\n4\n5\n6\n7");
        paste(&mut app, &text);
        let shown = &question(&app).lines[2..];
        assert_eq!(shown[0], "│   a b␛[31m\u{fffd}c␇");
        assert_eq!(shown[1].chars().count(), 2 + usize::from(SHOWN_COLS));
        assert!(shown[1].ends_with("x…"));
        assert_eq!(shown[2..], ["│ ", "│ 4", "│ 5", "│ …"]);
        // The window is named in `Debug` output; the text is not.
        assert!(!format!("{:?}", app.overlay).contains("xxx"));
        // What is sent is the text itself.
        assert_eq!(yes(&mut app), sent('a', &text.replace('\n', "\r")));
    }

    /// Whoever pastes and presses Enter at once meant neither row.
    #[test]
    fn the_question_takes_no_press_for_a_moment() {
        for menu in [false, true] {
            let start = Instant::now();
            let after = |ms| start + Duration::from_millis(ms);
            let asked = || {
                let mut app = app();
                match menu {
                    true => {
                        app.on_keys_at(b"l", AREA, start);
                        assert_eq!(app.paste(&sid('a'), "a\nb"), None);
                        app.look_at_window(AREA, start);
                    }
                    false => drop(paste_at(&mut app, "a\nb", start)),
                }
                app
            };
            let mut app = asked();
            assert_eq!(app.on_keys_at(b"\x1b[B\r", AREA, after(200)), []);
            assert!(app.overlay.is_some(), "menu: {menu}");
            assert_eq!(
                app.on_keys_at(b"\r", AREA, after(1500)),
                sent('a', "a\rb"),
                "menu: {menu}"
            );
            // A click anywhere.
            for ms in [100, 400] {
                for (col, row) in (0..30).flat_map(|row| (0..100).step_by(7).map(move |c| (c, row)))
                {
                    let mut app = asked();
                    let kind = MouseKind::Press(MouseButton::Left);
                    let mods = 0;
                    let press = MouseEvent {
                        kind,
                        col,
                        row,
                        mods,
                    };
                    assert_eq!(app.on_mouse_at(press, AREA, after(ms)), []);
                    assert!(app.overlay.is_some(), "{col},{row}");
                }
            }
        }
        // Read together with the paste.
        let mut app = app();
        assert_eq!(app.on_keys(b"\x1b[200~a\nb\x1b[201~\x1b[B\r", AREA), vec![]);
        assert!(app.overlay.is_some());
    }

    #[test]
    fn it_goes_to_the_terminal_it_was_meant_for_or_to_none() {
        // The focus went elsewhere meanwhile.
        let mut app = app();
        paste(&mut app, "a\nb");
        let mut theirs = app.layout.clone();
        theirs.tabs[0].focus = app.pane_of(&sid('b')).unwrap().1;
        app.follow(theirs);
        for id in ['a', 'b'] {
            app.add_session(sid(id), id.to_string(), 40, 20);
        }
        assert!(app.overlay.is_some(), "the question is still open");
        assert_eq!(yes(&mut app), sent('a', "a\rb"));

        // Its program ended, or its pane was closed.
        type Event = fn(&mut App);
        let events: [Event; 2] = [
            |app| app.on_ended(&sid('a'), Some(0)),
            |app| {
                let pane = app.pane_of(&sid('a')).unwrap().1;
                app.layout.close(pane);
            },
        ];
        for event in events {
            let mut app = self::app();
            paste(&mut app, "a\nb");
            event(&mut app);
            assert_eq!(yes(&mut app), []);
            assert_eq!(said(&app), NOWHERE);
        }
    }

    #[test]
    fn a_paste_starts_nothing() {
        // In an empty pane, which a digit or Enter would start something in.
        for text in ["1", "a\nb", "\r"] {
            let mut empty = App::new("C:/p".into(), Layout::new(None), Vec::new());
            empty.fit_sessions(AREA);
            assert_eq!(paste(&mut empty, text), [], "{text:?}");
            assert_eq!(said(&empty), NOWHERE);
            assert!(empty.overlay.is_none());
        }
        // Where a program ended, and neither does the Enter behind it.
        let past = Instant::now() - Duration::from_secs(20);
        let mut app = app();
        app.on_ended(&sid('a'), Some(0));
        app.look_at_ended(past);
        assert_eq!(paste(&mut app, "\r"), []);
        assert_eq!(paste(&mut app, "git push"), []);
        assert_eq!(app.on_keys(b"\r", AREA), []);
        assert_eq!(app.on_keys(b"\r", AREA).len(), 1, "a single Enter does");
        // The card of the first run stays, and the shell behind it is asked about.
        let mut app = self::app();
        app.greet();
        assert_eq!(paste(&mut app, "a\n\n\n\n"), []);
        assert!(app.welcome.is_some() && app.overlay.is_some());
    }

    #[test]
    fn one_line_waits_for_a_program_that_is_starting_and_several_do_not() {
        for (text, early) in [("ls", "ls"), ("ls\nrm", "")] {
            let mut app = app();
            let all = format!("\x02c\x1b[200~{text}\x1b[201~");
            let effects = app.on_keys(all.as_bytes(), AREA);
            let [Effect::SaveLayout, Effect::Start { pane, .. }] = effects[..] else {
                panic!("{effects:?}")
            };
            assert_eq!(app.typed_early(pane, &sid('d')), early.as_bytes());
        }
    }

    #[test]
    fn a_paste_after_the_prefix_is_a_paste() {
        let mut app = app();
        assert_eq!(app.on_keys(b"\x02", AREA), []);
        assert_eq!(paste(&mut app, "x"), sent('a', "x"));
        assert!(!app.prefix_armed());
    }

    #[test]
    fn a_window_takes_a_paste_only_where_something_is_typed() {
        type Open = fn(&mut App);
        let lists: [Open; 4] = [
            |app| app.act(Action::AskTerminate(sid('a')), AREA, &mut Vec::new()),
            |app| drop(app.on_keys(b"\x02 ", AREA)),
            |app| drop(app.on_keys(b"\x02s", AREA)),
            |app| drop(app.on_keys(b"\x02?", AREA)),
        ];
        for (index, open) in lists.into_iter().enumerate() {
            let mut app = app();
            open(&mut app);
            app.a_while_later(AREA);
            let before = (app.overlay.clone(), app.help);
            assert!(before.0.is_some() || before.1, "{index}");
            assert_eq!(paste(&mut app, "end\x1b[B\r1"), [], "{index}");
            assert_eq!((app.overlay.clone(), app.help), before, "{index}");
        }
        // The line breaks of a message to somebody stay in it as spaces.
        let mut app = app();
        let purpose = Purpose::OwnAnswer("r1".into());
        let input = Input::new("t".into(), "h".into(), purpose, "");
        app.overlay = Some(Overlay::Input(input));
        assert_eq!(paste(&mut app, "port\r80"), []);
        let Some(Overlay::Input(input)) = &app.overlay else {
            panic!("{:?}", app.overlay)
        };
        assert_eq!(input.value(), "port 80");
    }

    #[test]
    fn a_paste_into_the_find_field_stays_there() {
        let mut app = app();
        app.on_output(&sid('a'), b"one two one");
        app.open_find(AREA);
        assert_eq!(paste(&mut app, "one"), []);
        let hints = app.find_hints(200).unwrap();
        assert!(hints[0].0.contains("1 of 2"), "{hints:?}");
        assert!(app.overlay.is_none());
    }

    #[test]
    fn a_paste_that_never_ends_does_not_hold_the_keys_for_ever() {
        let (mut app, start) = (app(), Instant::now());
        let after = |ms| start + Duration::from_millis(ms);
        assert_eq!(app.on_keys_at(b"\x1b[200~git ", AREA, start), []);
        // It is still coming.
        assert_eq!(app.on_keys_at(b"pu", AREA, after(1500)), []);
        let due = app.escape_due().unwrap();
        assert!(
            due > after(3000) && due < after(5000),
            "after the last of it"
        );
        assert_eq!(app.on_idle(AREA), sent('a', "git pu"));
        assert!(app.escape_due().is_none());
        assert_eq!(app.on_keys_at(b"l", AREA, after(6000)), sent('a', "l"));
    }

    #[test]
    fn a_paste_that_is_too_long_is_told() {
        let mut app = app();
        let text = "a\n".repeat(super::super::keys::MAX_PASTE);
        assert!(paste(&mut app, &text).is_empty());
        assert_eq!(said(&app), "Nothing was pasted: the text is too long.");
        assert!(app.overlay.is_none());
    }
}
