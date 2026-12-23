//! Questions that could not be sent. Nothing opens by itself for one: the keyboard may be with a
//! terminal again. A message says so, and its text waits in the list of questions until the
//! person opens it.

use super::app::App;
use super::overlay::{Action, Item};
use super::toasts::Opens;
use crate::team::TeamShare;

/// How many are kept; the oldest go first.
const MOST: usize = 12;

/// A question that did not reach its teammate, as far as is known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unsent {
    pub key: u64,
    pub share: TeamShare,
    pub text: String,
    /// Why, as the field says it.
    reason: String,
    /// The person has opened it: nothing points to it any more.
    seen: bool,
}

#[derive(Debug, Default)]
pub struct AllUnsent {
    /// The newest first.
    list: Vec<Unsent>,
    next: u64,
    /// The one that is in the open field.
    open: Option<u64>,
}

impl AllUnsent {
    /// How many the person has not looked at.
    pub fn unseen(&self) -> usize {
        self.list.iter().filter(|u| !u.seen).count()
    }

    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    /// The newest one for this terminal.
    pub fn to(&self, share: &TeamShare) -> Option<&Unsent> {
        let same = |u: &&Unsent| u.share.session_id == share.session_id;
        self.list.iter().find(same)
    }

    pub fn unseen_to(&self, share: &TeamShare) -> bool {
        self.to(share).is_some_and(|u| !u.seen)
    }

    /// Another field is open now.
    pub fn leave(&mut self) {
        self.open = None;
    }

    /// The one in the field is on its way again.
    pub fn sending(&mut self) {
        if let Some(open) = self.open.take() {
            self.list.retain(|u| u.key != open);
        }
    }
}

impl App {
    /// Keeps the text and says that it was not sent; a click opens the field with it.
    pub(super) fn keep_unsent(&mut self, share: TeamShare, text: &str, reason: String) {
        // The question may have gone out all the same when the service did not answer.
        let key = match reason == self.texts.get("tui.unsent.no_reply") {
            true => "tui.unsent.unsure",
            false => "tui.unsent.said",
        };
        let said = self.texts.fmt(key, &[("target", &self.share_name(&share))]);
        let unsent = &mut self.asking.unsent;
        unsent.next += 1;
        let key = unsent.next;
        let new = Unsent {
            key,
            share,
            text: text.to_owned(),
            reason,
            seen: false,
        };
        unsent.list.insert(0, new);
        unsent.list.truncate(MOST);
        self.say_to_open(Opens::Unsent(key), said);
    }

    /// The field with the text of the question, and why it was not sent.
    pub(super) fn open_unsent(&mut self, key: u64) {
        let mut list = self.asking.unsent.list.iter_mut();
        let Some(unsent) = list.find(|u| u.key == key) else {
            return;
        };
        unsent.seen = true;
        let Unsent {
            share,
            text,
            reason,
            ..
        } = unsent.clone();
        self.forget_toast_to(&Opens::Unsent(key));
        self.ask_teammate(share, &text);
        self.asking.unsent.open = Some(key);
        self.input_error(reason);
    }

    /// The only one nobody has looked at.
    pub(super) fn one_unsent(&self) -> Option<u64> {
        let mut new = self.asking.unsent.list.iter().filter(|u| !u.seen);
        new.next().map(|u| u.key).filter(|_| new.next().is_none())
    }

    pub(super) fn unsent_items(&self) -> Vec<Item> {
        let state = self.texts.get("tui.unsent.state");
        let item = |u: &Unsent| {
            let text = u.text.split_whitespace().collect::<Vec<_>>().join(" ");
            let name = self.share_name(&u.share);
            let label = format!("✗ {name} · {state} · {text}");
            Item::new(label, Action::OpenUnsent(u.key))
        };
        self.asking.unsent.list.iter().map(item).collect()
    }

    /// What the status bar says of them, once no message does.
    pub(super) fn unsent_text(&self) -> Option<String> {
        let list = &self.asking.unsent.list;
        let new = list.iter().filter(|u| !u.seen);
        let told = |u: &Unsent| self.has_toast_to(&Opens::Unsent(u.key));
        if new.clone().any(told) {
            return None;
        }
        match new.count() {
            0 => None,
            1 => Some(self.texts.get("tui.status.unsent_one")),
            count => {
                let count = [("count", &*count.to_string())];
                Some(self.texts.fmt("tui.status.unsent", &count))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use std::time::{Duration, Instant};

    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::layout::Rect;
    use weavr_types::{Layout, SessionId};

    use super::super::app::Effect;
    use super::super::keys::{MouseButton, MouseEvent, MouseKind};
    use super::super::overlay::{Overlay, Page};
    use super::super::view;
    use super::*;
    use crate::messages::Messages;

    const AREA: Rect = Rect::new(0, 0, 100, 30);

    fn share() -> TeamShare {
        TeamShare {
            owner: "deniz".into(),
            alias: "payments".into(),
            device: "deniz-pc".into(),
            state: "idle".into(),
            session_id: "ses_1".into(),
            asks: true,
        }
    }

    fn app(language: &str) -> App {
        let id = SessionId::parse(&format!("ses_{}", "a".repeat(32))).unwrap();
        let mut app = App::new("C:/shop-api".into(), Layout::new(Some(id.clone())), vec![]);
        app.speak(Messages::for_language(language));
        app.add_session(id, "api".into(), 70, 20);
        app.team_shares = vec![share()];
        app
    }

    fn screen(app: &App, (wide, high): (u16, u16)) -> String {
        let mut terminal = Terminal::new(TestBackend::new(wide, high)).unwrap();
        terminal.draw(|f| view::render(app, f)).unwrap();
        let cells = terminal.backend().buffer().content().iter();
        cells.map(|c| c.symbol()).collect()
    }

    fn click(app: &mut App, text: &str) -> Vec<Effect> {
        let screen: Vec<char> = screen(app, (100, 30)).chars().collect();
        let text: Vec<char> = text.chars().collect();
        let at = screen.windows(text.len()).position(|w| w == text).unwrap();
        let place = |n: usize| u16::try_from(n).unwrap();
        let event = MouseEvent {
            kind: MouseKind::Press(MouseButton::Left),
            col: place(at % 100),
            row: place(at / 100),
            mods: 0,
        };
        app.on_mouse_at(event, AREA, Instant::now() + Duration::from_secs(2))
    }

    fn field(app: &App) -> (String, Option<String>) {
        match &app.overlay {
            Some(Overlay::Input(input)) => (input.value(), input.error.clone()),
            other => panic!("no field: {other:?}"),
        }
    }

    /// The refusal comes back while the person types a command.
    #[test]
    fn what_is_typed_for_the_shell_never_goes_to_a_teammate() {
        for quiet in [false, true] {
            let mut app = app("en");
            app.settings.no_messages = quiet;
            app.on_keys(b"git checkout ma", AREA);
            app.question_sent(share(), "Which port?", Err("not connected".into()));
            assert!(app.overlay.is_none());
            let effects = app.on_keys(b"in && make deploy\r", AREA);
            let to_shell = |e: &Effect| matches!(e, Effect::Input { .. });
            assert!(
                !effects.is_empty() && effects.iter().all(to_shell),
                "{effects:?}"
            );
            // The key for what waits opens it: the text, why, and Enter sends it again.
            app.on_keys(b"\x02q", AREA);
            assert_eq!(
                field(&app),
                ("Which port?".into(), Some("not connected".into()))
            );
            let again = app.on_keys(b"\r", AREA);
            assert!(matches!(&again[..], [Effect::Ask { text, .. }] if text == "Which port?"));
            assert!(app.asking.unsent.is_empty(), "it is on its way");
        }
    }

    #[test]
    fn a_question_that_was_not_sent_is_told_and_a_click_opens_it() {
        for (language, said, bar) in [
            (
                "en",
                "Not sent, click to open: your question to @deniz/payments",
                "1 question was not sent: Ctrl+B q",
            ),
            (
                "tr",
                "Gönderilemedi, açmak için tıkla: @deniz/payments için soru",
                "1 soru gönderilemedi: Ctrl+B q",
            ),
        ] {
            let mut app = app(language);
            app.question_sent(share(), "Which port?", Err("not connected".into()));
            assert!(app.overlay.is_none());
            for size in [(100, 30), (80, 24)] {
                let shown = screen(&app, size);
                let least = said.split_once(':').unwrap().0;
                assert!(shown.contains(least), "{shown}");
                assert!(!shown.contains("Which port?"), "names only");
            }
            assert!(screen(&app, (100, 30)).contains(said));
            click(&mut app, said);
            assert_eq!(field(&app).0, "Which port?");

            // Given up: it stays in the list, and nothing goes on calling for it.
            app.on_keys(b"\x1b", AREA);
            app.on_idle(AREA);
            assert!(app.overlay.is_none());
            assert_eq!(app.unread_text(), None);
            app.open_page(Page::Asked, &mut Vec::new());
            let Some(Overlay::Panel(list)) = &app.overlay else {
                panic!()
            };
            assert!(list.items[0].label.contains("Which port?"));
            assert_eq!(list.lines, [app.texts.get("tui.asked.choose")]);

            // Without the message the bar and the row in the column say it.
            let mut app = self::app(language);
            app.question_sent(share(), "Which port?", Err("not connected".into()));
            app.toasts = Default::default();
            assert_eq!(app.unread_text().as_deref(), Some(bar));
            assert_eq!(app.share_row(&share()), "✗ @deniz/payments");
            app.on_team_share(0, &mut Vec::new());
            assert_eq!(field(&app).0, "Which port?");
        }
    }

    #[test]
    fn several_that_were_not_sent_are_a_list_and_one_without_a_reply_says_so() {
        let mut app = app("en");
        let no_reply = app.texts.get("tui.unsent.no_reply");
        app.question_sent(share(), "Which port?", Err("not connected".into()));
        app.question_sent(share(), "Which user?", Err(no_reply.clone()));
        let shown = screen(&app, (100, 30));
        assert!(shown.contains("Perhaps not sent, click"), "{shown}");
        app.open_waiting(&mut Vec::new());
        let Some(Overlay::Panel(list)) = &app.overlay else {
            panic!()
        };
        let both = [&list.items[0].label, &list.items[1].label];
        assert!(both[0].contains("Which user?") && both[1].contains("Which port?"));
        app.a_while_later(AREA);
        app.on_keys(b"\r", AREA);
        assert_eq!(field(&app), ("Which user?".into(), Some(no_reply)));
        // Another question in the field leaves both where they are.
        app.ask_teammate(share(), "");
        app.on_keys(b"New", AREA);
        app.on_keys(b"\r", AREA);
        assert_eq!(app.unsent_items().len(), 2);
    }

    /// A refusal is a message too when nothing is open, and never throws away what is written.
    #[test]
    fn a_refusal_takes_no_keyboard_and_no_field_away() {
        let mut app = app("en");
        app.tell("The program could not be ended.".into());
        assert!(app.overlay.is_none());
        assert!(matches!(
            app.on_keys(b"ls", AREA)[..],
            [Effect::Input { .. }]
        ));
        click(&mut app, "The program could");
        let Some(Overlay::Panel(all)) = &app.overlay else {
            panic!("{:?}", app.overlay)
        };
        assert_eq!(all.lines, ["The program could not be ended."]);

        app.ask_teammate(share(), "");
        app.on_keys(b"A long question", AREA);
        app.tell("Another one.".into());
        assert_eq!(field(&app).0, "A long question");
        // Where a window without a field is open, the person sees it at once.
        app.open_page(Page::Settings, &mut Vec::new());
        app.tell("A third one.".into());
        assert!(screen(&app, (100, 30)).contains("A third one."));
    }
}
