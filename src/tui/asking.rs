//! Asking a teammate's agent from the interface (`conversation-1`): writing the question, what
//! became of it, and reading the answer. The relay and the owner decide; this only shows it.

use serde_json::Value;

use super::app::{App, Effect, Notice};
use super::overlay::{Action, Item, Page, Purpose};
use crate::commands::{printable, text_field};
use crate::inbox::{ending, printable_text, source_label, waiting};
use crate::ipc::Request;
use crate::output::ago;
use crate::team::TeamShare;

/// How many questions the page lists; older ones stay with `weavr conversation show`.
const LISTED: usize = 12;

/// A question this computer sent, as the service lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asked {
    pub id: String,
    pub owner: String,
    pub alias: String,
    pub question: String,
    pub status: String,
    pub answer: String,
    source: String,
    at_ms: i64,
}

impl Asked {
    fn read(sent: &Value) -> Asked {
        let field = |key: &str| text_field(sent, key);
        Asked {
            id: field("request_id"),
            owner: printable(&field("owner")),
            alias: printable(&field("alias")),
            question: printable_text(&field("question")),
            status: field("status"),
            answer: printable_text(&field("answer")),
            source: field("source"),
            at_ms: sent["created_ms"].as_i64().unwrap_or_default(),
        }
    }

    fn of(&self, share: &TeamShare) -> bool {
        self.owner.eq_ignore_ascii_case(&share.owner) && self.alias == share.alias
    }

    fn target(&self) -> String {
        format!("@{}/{}", self.owner, self.alias)
    }
}

/// The questions of this computer, and which of them this window has to tell something about.
#[derive(Debug, Default)]
pub struct Asking {
    /// The newest first.
    pub list: Vec<Asked>,
    /// Asked in this window and not ended yet: an agent that asked waits for its answer itself.
    here: Vec<String>,
    /// Ended, and not looked at.
    unread: Vec<String>,
    reading: Option<String>,
}

impl Asking {
    fn get(&self, id: &str) -> Option<&Asked> {
        self.list.iter().find(|a| a.id == id)
    }
}

impl App {
    /// Opens the field for a question to the agent in `share`, with what was typed before.
    pub(super) fn ask_teammate(&mut self, share: TeamShare, typed: &str) {
        let target = format!("@{}/{}", share.owner, share.alias);
        let no = match share.state.as_str() {
            _ if !share.asks => Some("tui.asked.only_seen"),
            "offline" => Some("tui.asked.offline"),
            _ => None,
        };
        if let Some(key) = no {
            let said = self.texts.fmt(key, &[("target", &target)]);
            self.notice = Some(Notice::Text(said));
            return;
        }
        let title = self.texts.fmt("tui.input.ask", &[("target", &target)]);
        self.ask_text_titled("ask", title, Purpose::Ask(Box::new(share)), typed);
    }

    pub(super) fn send_question(
        &mut self,
        share: TeamShare,
        text: String,
        effects: &mut Vec<Effect>,
    ) {
        effects.push(Effect::Ask { share, text });
    }

    /// What came of sending: the question is on its way, or its text is there to try again.
    pub fn question_sent(&mut self, share: TeamShare, text: &str, result: Result<Value, String>) {
        match result {
            Ok(sent) => {
                let sent = Asked::read(&sent);
                let said = self
                    .texts
                    .fmt("tui.asked.sent", &[("target", &sent.target())]);
                let id = sent.id.clone();
                self.asking.here.push(id.clone());
                self.asking.list.retain(|a| a.id != sent.id);
                self.asking.list.insert(0, sent);
                self.say_asked(id, said);
            }
            Err(reason) if self.overlay.is_none() => {
                self.ask_teammate(share, text);
                self.input_error(reason);
            }
            Err(reason) => self.say_failed(reason),
        }
    }

    /// Takes the service's list; `true` when something ended that was asked here.
    pub fn questions_asked(&mut self, list: &Value) -> bool {
        self.asking.list = list
            .as_array()
            .into_iter()
            .flatten()
            .map(Asked::read)
            .collect();
        let here = std::mem::take(&mut self.asking.here);
        let mut news = false;
        for id in here {
            let Some(asked) = self.asking.get(&id).cloned() else {
                // Sent after the list was made.
                self.asking.here.push(id);
                continue;
            };
            if waiting(&asked.status) {
                self.asking.here.push(id);
                continue;
            }
            // Whoever took it back, or is reading it, knows.
            if asked.status == "cancelled" || self.reads(&id) {
                continue;
            }
            news = true;
            let key = match asked.status.as_str() {
                "answered" => "tui.asked.answered",
                _ => "tui.asked.not_answered",
            };
            let text = self.texts.fmt(key, &[("target", &asked.target())]);
            self.asking.unread.push(id.clone());
            self.say_asked(id, text);
        }
        if matches!(self.page(), Some((Page::Asked | Page::Answer, _))) {
            self.refresh_page();
        }
        news
    }

    fn reads(&self, id: &str) -> bool {
        self.page().is_some_and(|(page, _)| page == Page::Answer)
            && self.asking.reading.as_deref() == Some(id)
    }

    pub(super) fn read_answer(&mut self, id: String, effects: &mut Vec<Effect>) {
        self.asking.unread.retain(|u| *u != id);
        self.forget_answer_toast(&id);
        self.asking.reading = Some(id);
        self.open_page(Page::Answer, effects);
    }

    /// What a teammate's row stands for now: an ended question nobody looked at, or an open one.
    fn asked_of(&self, share: &TeamShare) -> Option<(&Asked, bool)> {
        let mut unread = self.asking.unread.iter().rev();
        let unread = unread.find_map(|id| self.asking.get(id).filter(|a| a.of(share)));
        let open = || {
            let mut here = self.asking.here.iter().rev();
            here.find_map(|id| self.asking.get(id).filter(|a| a.of(share)))
        };
        unread
            .map(|a| (a, true))
            .or_else(|| open().map(|a| (a, false)))
    }

    /// A teammate's terminal in the left column: `✓` once an answer is there, `?` while one is
    /// awaited.
    pub(super) fn share_row(&self, share: &TeamShare) -> String {
        let label = App::team_share_label(share);
        let name = label.split_once(' ').map_or(&*label, |(_, name)| name);
        match self.asked_of(share) {
            Some((_, true)) => format!("✓ {name}"),
            Some((_, false)) => format!("? {name}"),
            None => label,
        }
    }

    /// A click on a teammate's terminal: the answer that came, the question that waits, or a
    /// new one.
    pub(super) fn on_team_share(&mut self, index: usize, effects: &mut Vec<Effect>) {
        let Some(share) = self.team_shares.get(index).cloned() else {
            return;
        };
        match self.asked_of(&share).map(|(a, _)| a.id.clone()) {
            Some(id) => self.read_answer(id, effects),
            None => self.ask_teammate(share, ""),
        }
    }

    pub(super) fn asked_lines(&self) -> Vec<String> {
        let none = self.asking.list.is_empty();
        let key = if none {
            "tui.asked.none"
        } else {
            "tui.asked.choose"
        };
        vec![self.texts.get(key)]
    }

    pub(super) fn asked_items(&self) -> Vec<Item> {
        let item = |a: &Asked| {
            let sign = match a.status.as_str() {
                _ if self.asking.unread.contains(&a.id) => '✓',
                status if waiting(status) => '?',
                _ => ' ',
            };
            let state = self.texts.get(&format!("request_state.{}", a.status));
            let question = a.question.split_whitespace().collect::<Vec<_>>().join(" ");
            let label = format!("{sign} {} · {state} · {question}", a.target());
            Item::new(label, Action::ReadAnswer(a.id.clone()))
        };
        let list = self.asking.list.iter().take(LISTED).map(item);
        let shares = self.item("tui.asked.new", Action::OpenPage(Page::TeamShares));
        let close = self.item("tui.menu.close", Action::Dismiss);
        list.chain([shares.apart(), close]).collect()
    }

    /// The window of one question: what was asked, how it stands, and the answer.
    pub(super) fn answer_window(&self, now_ms: i64) -> (String, Vec<String>, Vec<Item>) {
        let texts = &self.texts;
        let back = self.item("tui.asked.all", Action::OpenPage(Page::Asked));
        let close = self.item("tui.menu.close", Action::Dismiss);
        let reading = self.asking.reading.as_deref();
        let Some(asked) = reading.and_then(|id| self.asking.get(id)) else {
            return (
                String::new(),
                vec![texts.get("tui.asked.gone")],
                vec![back, close],
            );
        };
        let shown = |text: &str| -> Vec<String> {
            let text = text.replace('\t', "    ");
            text.lines().map(str::to_owned).collect()
        };
        let state = texts.get(&format!("request_state.{}", asked.status));
        let mut lines = vec![format!("{state} · {}", ago(texts, asked.at_ms, now_ms))];
        lines.push(String::new());
        lines.extend(shown(&asked.question).into_iter().map(|l| format!("> {l}")));
        lines.push(String::new());
        let mut items = Vec::new();
        if waiting(&asked.status) {
            lines.push(texts.get("tui.asked.waits"));
            items.push(close.clone());
            let take_back = Action::TakeBack(asked.id.clone());
            items.push(self.item("tui.asked.take_back", take_back));
        } else if asked.status == "answered" {
            lines.extend(shown(&asked.answer));
            lines.push(String::new());
            lines.push(source_label(texts, &asked.source));
            items.push(close.clone());
            let copy = Action::Copy(asked.answer.clone());
            items.push(self.item("tui.asked.copy", copy));
        } else {
            // Why it ended without an answer, in the words of `weavr ask`.
            let why = ending(texts, &asked.status);
            lines.push(why.map_or(state, |f| f.message));
            items.push(close.clone());
        }
        let share = self.team_shares.iter().find(|s| asked.of(s) && s.asks);
        if let Some(share) = share.filter(|_| !waiting(&asked.status)) {
            items.push(self.item("tui.asked.again", Action::AskTeammate(share.clone())));
        }
        items.push(back);
        (asked.target(), lines, items)
    }
}

/// The request behind [`Effect::Ask`].
pub(super) fn request(share: &TeamShare, text: &str) -> Request {
    Request::AskRemote {
        owner: share.owner.clone(),
        alias: share.alias.clone(),
        session_id: share.session_id.clone(),
        text: text.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::panic)]
    use ratatui::layout::Rect;
    use serde_json::json;
    use weavr_types::Layout;

    use super::super::overlay::Overlay;
    use super::*;

    const AREA: Rect = Rect {
        x: 0,
        y: 0,
        width: 100,
        height: 30,
    };

    fn share(alias: &str) -> TeamShare {
        TeamShare {
            owner: "deniz".into(),
            alias: alias.into(),
            device: "deniz-pc".into(),
            state: "idle".into(),
            session_id: "ses_1".into(),
            asks: true,
        }
    }

    fn app() -> App {
        let mut app = App::new("C:/proje".into(), Layout::new(None), Vec::new());
        app.team_shares = vec![share("payments"), share("api")];
        app
    }

    fn sent(id: &str, status: &str, answer: Option<&str>) -> Value {
        json!({"request_id": id, "owner": "deniz", "alias": "payments", "session_id": "ses_1",
            "question": "Which fields does POST /refunds take?", "status": status,
            "answer": answer, "source": answer.map(|_| "live_session"), "created_ms": 0})
    }

    fn typed(app: &mut App, text: &str) -> Vec<Effect> {
        assert!(app.on_keys(text.as_bytes(), AREA).is_empty());
        app.on_keys(b"\r", AREA)
    }

    fn window(app: &App) -> String {
        let Some(Overlay::Panel(panel)) = &app.overlay else {
            panic!("no window: {:?}", app.overlay);
        };
        let items = panel.items.iter().map(|i| i.label.clone());
        let lines = panel.lines.iter().cloned();
        [panel.title.clone()]
            .into_iter()
            .chain(lines)
            .chain(items)
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn a_click_on_a_teammates_terminal_asks_and_a_click_on_the_answer_reads_it() {
        let mut app = app();
        app.on_team_share(0, &mut Vec::new());
        let effects = typed(&mut app, "Which fields?");
        let [Effect::Ask { share, text }] = &effects[..] else {
            panic!("{effects:?}");
        };
        assert_eq!(
            (share.alias.as_str(), text.as_str()),
            ("payments", "Which fields?")
        );
        assert!(app.overlay.is_none());

        app.question_sent(share.clone(), text, Ok(sent("r1", "sending", None)));
        assert_eq!(app.share_row(&app.team_shares[0]), "? @deniz/payments");
        assert!(!app.questions_asked(&json!([sent("r1", "pending_approval", None)])));
        assert!(app.questions_asked(&json!([sent(
            "r1",
            "answered",
            Some("order_id\nand amount")
        )])));
        assert_eq!(app.share_row(&app.team_shares[0]), "✓ @deniz/payments");
        assert_eq!(app.share_row(&app.team_shares[1]), "● @deniz/api");

        app.on_team_share(0, &mut Vec::new());
        let shown = window(&app);
        assert!(
            shown.contains("order_id\nand amount") && shown.contains("> Which fields"),
            "{shown}"
        );
        // It was read; the next click asks again, and nothing is told twice.
        assert_eq!(app.share_row(&app.team_shares[0]), "● @deniz/payments");
        assert!(!app.questions_asked(&json!([sent("r1", "answered", Some("order_id"))])));
    }

    #[test]
    fn a_question_that_ends_without_an_answer_says_why() {
        let mut app = app();
        app.question_sent(share("payments"), "?", Ok(sent("r1", "sending", None)));
        assert!(app.questions_asked(&json!([sent("r1", "declined", None)])));
        app.on_team_share(0, &mut Vec::new());
        let shown = window(&app);
        assert!(shown.contains(&app.texts.get("ask.declined")), "{shown}");
        assert!(shown.contains(&app.texts.get("tui.asked.again")), "{shown}");
    }

    /// An agent that asks waits for its answer itself: no bell and no sign for that.
    #[test]
    fn what_an_agent_asked_is_listed_but_not_told() {
        let mut app = app();
        assert!(!app.questions_asked(&json!([sent("r9", "pending_approval", None)])));
        assert!(!app.questions_asked(&json!([sent("r9", "answered", Some("x"))])));
        assert_eq!(app.share_row(&app.team_shares[0]), "● @deniz/payments");
        app.open_page(Page::Asked, &mut Vec::new());
        assert!(window(&app).contains("@deniz/payments"));
    }

    #[test]
    fn a_question_that_could_not_be_sent_is_there_to_try_again() {
        let mut app = app();
        app.question_sent(
            share("payments"),
            "Which fields?",
            Err("not connected".into()),
        );
        let effects = typed(&mut app, "");
        assert!(matches!(&effects[..], [Effect::Ask { text, .. }] if text == "Which fields?"));
    }

    #[test]
    fn nobody_types_a_question_that_cannot_be_asked() {
        let mut app = app();
        app.team_shares[0].asks = false;
        app.team_shares[1].state = "offline".into();
        for index in [0, 1] {
            app.notice = None;
            app.on_team_share(index, &mut Vec::new());
            assert!(app.overlay.is_none() && app.notice.is_some());
        }
    }

    /// Text pasted with line breaks arrives with Enter in it.
    #[test]
    fn a_pasted_question_with_line_breaks_is_sent_whole() {
        let mut app = app();
        app.ask_teammate(share("payments"), "");
        let effects = app.on_keys(b"first line\rsecond line", AREA);
        assert!(effects.is_empty() && app.overlay.is_some());
        let effects = typed(&mut app, "");
        assert!(
            matches!(&effects[..], [Effect::Ask { text, .. }] if text == "first line second line")
        );
    }
}
