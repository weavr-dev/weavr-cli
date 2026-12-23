//! Asking a teammate's agent from the interface (`conversation-1`): writing the question, what
//! became of it, and reading the answer. The relay and the owner decide; this only shows it.

use serde_json::Value;

use std::collections::HashSet;

use super::app::{App, Effect, Notice};
use super::hits::{clip, width};
use super::overlay::{Action, Item, Page, Purpose};
use super::unsent::AllUnsent;
use crate::commands::{printable, text_field};
use crate::inbox::{ending, printable_text, source_label, waiting};
use crate::ipc::Request;
use crate::output::{ago, now_ms};
use crate::team::TeamShare;

/// How many questions the page lists; older ones stay with `weavr conversation show`.
const LISTED: usize = 12;
/// A question lives a day. One that still waits after that is no longer pointed to.
const LIVES_MS: i64 = 24 * 3600 * 1000;

/// A question this computer sent, as the service lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asked {
    pub id: String,
    pub owner: String,
    pub alias: String,
    /// The terminal that was asked; empty from a service that does not say it.
    session_id: String,
    pub question: String,
    pub status: String,
    pub answer: String,
    source: String,
    at_ms: i64,
    /// Whether it ended and nobody has read that, in any surface; `None` from a service that
    /// does not say it.
    unread: Option<bool>,
    /// A person asked it, not an agent.
    tell: bool,
}

impl Asked {
    fn read(sent: &Value) -> Asked {
        let field = |key: &str| text_field(sent, key);
        Asked {
            id: field("request_id"),
            owner: printable(&field("owner")),
            alias: printable(&field("alias")),
            session_id: field("session_id"),
            question: printable_text(&field("question")),
            status: field("status"),
            answer: printable_text(&field("answer")),
            source: field("source"),
            at_ms: sent["created_ms"].as_i64().unwrap_or_default(),
            unread: sent["unread"].as_bool(),
            tell: sent["tell"].as_bool().unwrap_or_default(),
        }
    }

    /// A teammate can have two terminals of one name, also on two computers.
    fn of(&self, share: &TeamShare) -> bool {
        if !self.session_id.is_empty() {
            return self.session_id == share.session_id;
        }
        self.owner.eq_ignore_ascii_case(&share.owner) && self.alias == share.alias
    }

    fn answered(&self) -> bool {
        self.status == "answered"
    }

    /// The sign of one that ended and that nobody has looked at.
    fn ended_sign(&self) -> char {
        if self.answered() { '✓' } else { '✗' }
    }

    fn target(&self) -> String {
        format!("@{}/{}", self.owner, self.alias)
    }
}

/// The questions of this computer, and which of them there is something to tell about. The
/// service keeps that; for one that does not, this window remembers its own.
#[derive(Debug, Default)]
pub struct Asking {
    /// The newest first.
    pub list: Vec<Asked>,
    /// Asked by a person and not ended yet: an agent that asked looks for its answer itself.
    here: Vec<String>,
    /// Ended, and not looked at; the newest last.
    unread: Vec<String>,
    /// Read in this window: a list made before the service heard of it says nothing new.
    read: HashSet<String>,
    reading: Option<String>,
    /// Written here, and not sent.
    pub(super) unsent: AllUnsent,
    /// The first list is how things already were.
    started: bool,
}

impl Asking {
    fn get(&self, id: &str) -> Option<&Asked> {
        self.list.iter().find(|a| a.id == id)
    }

    /// How many ended, or could not be sent, and were not looked at.
    pub fn unread(&self) -> usize {
        self.unread.len() + self.unsent.unseen()
    }

    /// How many of them have an answer.
    pub fn unread_answers(&self) -> usize {
        self.unread_ones().filter(|a| a.answered()).count()
    }

    fn unread_ones(&self) -> impl Iterator<Item = &Asked> {
        self.unread.iter().filter_map(|id| self.get(id))
    }

    /// Takes the open and the unread ones from a list that says which they are, and returns
    /// those that are unread since now. `None` for a list that does not.
    fn as_told(&mut self, now_ms: i64) -> Option<Vec<String>> {
        if self.list.iter().any(|a| a.unread.is_none()) {
            return None;
        }
        let ids = |which: &dyn Fn(&Asked) -> bool| -> Vec<String> {
            let found = self.list.iter().rev().filter(|a| which(a));
            found.map(|a| a.id.clone()).collect()
        };
        let open = |a: &Asked| waiting(&a.status) && a.tell && now_ms - a.at_ms < LIVES_MS;
        let here = ids(&open);
        let unread = ids(&|a| a.unread == Some(true) && !self.read.contains(&a.id));
        let new = unread.iter().filter(|id| !self.unread.contains(id));
        let new = new.cloned().collect();
        (self.here, self.unread) = (here, unread);
        Some(new)
    }

    /// The questions of this window that have ended since the last list.
    fn as_seen_here(&mut self) -> Vec<String> {
        let here = std::mem::take(&mut self.here);
        // One that is not in the list was sent after the list was made.
        let ended = |id: &String| self.get(id).is_some_and(|a| !waiting(&a.status));
        let (ended, open): (Vec<String>, Vec<String>) = here.into_iter().partition(ended);
        self.here = open;
        // Whoever took it back knows.
        let taken_back = |id: &String| self.get(id).is_some_and(|a| a.status == "cancelled");
        let told = ended.into_iter().filter(|id| !taken_back(id));
        let told: Vec<String> = told.collect();
        self.unread.extend(told.iter().cloned());
        told
    }
}

impl App {
    /// Opens the field for a question to the agent in `share`, with what was typed before.
    pub(super) fn ask_teammate(&mut self, share: TeamShare, typed: &str) {
        self.asking.unsent.leave();
        let target = self.share_name(&share);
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
        let kind = match share.state.as_str() {
            "no_agent" => "ask_owner",
            _ => "ask",
        };
        self.ask_text_titled(kind, title, Purpose::Ask(Box::new(share)), typed);
    }

    pub(super) fn send_question(
        &mut self,
        share: TeamShare,
        text: String,
        effects: &mut Vec<Effect>,
    ) {
        self.asking.unsent.sending();
        effects.push(Effect::Ask { share, text });
    }

    /// What came of sending: the question is on its way, or its text is kept to try again.
    pub fn question_sent(&mut self, share: TeamShare, text: &str, result: Result<Value, String>) {
        match result {
            Ok(sent) => {
                let sent = Asked::read(&sent);
                let name = self.asked_name(&sent);
                let said = self.texts.fmt("tui.asked.sent", &[("target", &name)]);
                let id = sent.id.clone();
                self.asking.here.push(id.clone());
                // However soon it ends now, that is news.
                self.asking.started = true;
                self.asking.list.retain(|a| a.id != sent.id);
                self.asking.list.insert(0, sent);
                self.say_asked(id, said);
            }
            Err(reason) => self.keep_unsent(share, text, reason),
        }
    }

    /// Takes the service's list; `true` when something ended while the interface was open.
    pub fn questions_asked(&mut self, list: &Value) -> bool {
        self.asking.list = list
            .as_array()
            .into_iter()
            .flatten()
            .map(Asked::read)
            .collect();
        let told = self.asking.as_told(now_ms());
        let mut ended = told.unwrap_or_else(|| self.asking.as_seen_here());
        // Whoever is reading it knows.
        let reading = self.asking.reading.clone().filter(|id| self.reads(id));
        ended.retain(|id| reading.as_ref() != Some(id));
        self.asking.unread.retain(|id| reading.as_ref() != Some(id));
        for id in &ended {
            let Some(asked) = self.asking.get(id) else {
                continue;
            };
            let key = match asked.status.as_str() {
                "answered" => "tui.asked.answered",
                "declined" => "tui.asked.declined",
                _ => "tui.asked.not_answered",
            };
            let names = [
                ("target", &*self.asked_name(asked)),
                ("login", &asked.owner),
            ];
            let text = self.texts.fmt(key, &names);
            self.say_asked(id.clone(), text);
        }
        // Read somewhere else: nothing here still calls for it.
        let list = self.asking.list.iter();
        let known = list.filter(|a| a.unread == Some(false) && !waiting(&a.status));
        for id in known.map(|a| a.id.clone()).collect::<Vec<_>>() {
            self.forget_answer_toast(&id);
        }
        if matches!(self.page(), Some((Page::Asked | Page::Answer, _))) {
            self.refresh_page();
        }
        std::mem::replace(&mut self.asking.started, true) && !ended.is_empty()
    }

    /// The question whose end came while its window was open: the service has yet to hear that
    /// it was read.
    pub fn read_as_it_came(&self) -> Option<String> {
        let asked = self.asking.get(self.asking.reading.as_deref()?)?;
        (asked.unread == Some(true) && self.reads(&asked.id)).then(|| asked.id.clone())
    }

    /// The key for what waits: a teammate's question first, then the answers to one's own.
    pub(super) fn open_waiting(&mut self, effects: &mut Vec<Effect>) {
        match self.questions.waiting() {
            0 if self.asking.unread() > 0 => self.open_answers(effects),
            _ => self.read_question(None),
        }
    }

    /// The answer nobody has read, or the list when there are several.
    pub(super) fn open_answers(&mut self, effects: &mut Vec<Effect>) {
        match (self.asking.unread.as_slice(), self.one_unsent()) {
            ([], Some(key)) => self.open_unsent(key),
            ([id], None) if self.asking.unsent.unseen() == 0 => {
                self.read_answer(id.clone(), effects)
            }
            _ => self.open_page(Page::Asked, effects),
        }
    }

    /// What the status bar says of the questions that ended and that nobody has looked at: the
    /// answers, or else how those without one went, once no message says that any more.
    pub(super) fn unread_text(&self) -> Option<String> {
        let texts = &self.texts;
        let counted = |key: &str, n: usize| texts.fmt(key, &[("count", &n.to_string())]);
        let ended: Vec<&Asked> = self.asking.unread_ones().collect();
        if self.asking.unread_answers() == 0
            && let Some(unsent) = self.unsent_text()
        {
            return Some(unsent);
        }
        Some(match (self.asking.unread_answers(), &ended[..]) {
            (0, all) if all.iter().any(|a| self.tells_of(&a.id)) => return None,
            (0, []) => return None,
            (0, [no]) if no.status == "declined" => {
                texts.fmt("tui.status.declined", &[("login", &no.owner)])
            }
            (0, [_]) => texts.get("tui.status.unanswered_one"),
            (0, all) => counted("tui.status.unanswered", all.len()),
            (1, _) => texts.get("tui.status.answer"),
            (n, _) => counted("tui.status.answers", n),
        })
    }

    fn reads(&self, id: &str) -> bool {
        self.page().is_some_and(|(page, _)| page == Page::Answer)
            && self.asking.reading.as_deref() == Some(id)
    }

    pub(super) fn read_answer(&mut self, id: String, effects: &mut Vec<Effect>) {
        let ended = self.asking.get(&id).is_some_and(|a| !waiting(&a.status));
        if ended && self.asking.read.insert(id.clone()) {
            effects.push(Effect::AnswerRead { id: id.clone() });
        }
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

    /// A teammate's terminal in the left column: `✓` once an answer is there, `✗` when there
    /// will be none, `?` while one is awaited.
    pub(super) fn share_row(&self, share: &TeamShare) -> String {
        let label = App::team_share_label(share);
        let name = label.split_once(' ').map_or(&*label, |(_, name)| name);
        if self.asking.unsent.unseen_to(share) {
            return format!("✗ {name}");
        }
        match self.asked_of(share) {
            Some((asked, true)) => format!("{} {name}", asked.ended_sign()),
            Some((_, false)) => format!("? {name}"),
            None => label,
        }
    }

    /// Whether a teammate shares two terminals of this name.
    pub(super) fn has_namesake(&self, share: &TeamShare) -> bool {
        let same =
            |s: &&TeamShare| s.owner.eq_ignore_ascii_case(&share.owner) && s.alias == share.alias;
        self.team_shares.iter().filter(same).count() > 1
    }

    /// A teammate's terminal by name, with its computer when there are two of that name.
    pub(super) fn share_name(&self, share: &TeamShare) -> String {
        match self.has_namesake(share) {
            true => format!("@{}/{} · {}", share.owner, share.alias, share.device),
            false => format!("@{}/{}", share.owner, share.alias),
        }
    }

    fn asked_name(&self, asked: &Asked) -> String {
        let share = self.team_shares.iter().find(|s| asked.of(s));
        share.map_or_else(|| asked.target(), |share| self.share_name(share))
    }

    /// The row of a teammate's terminal in `room` columns. Of two with one name the computer
    /// says more than the teammate's name, when there is no room for both.
    pub(super) fn share_row_in(&self, share: &TeamShare, room: u16) -> String {
        let row = self.share_row(share);
        if !self.has_namesake(share) {
            return clip(&row, room);
        }
        let full = format!("{row} · {}", share.device);
        if width(&full) <= room {
            return full;
        }
        let sign = row.split(' ').next().unwrap_or_default();
        clip(&format!("{sign} {} · {}", share.alias, share.device), room)
    }

    /// A click on a teammate's terminal: the question that was not sent, the answer that came,
    /// the question that waits, or a new one.
    pub(super) fn on_team_share(&mut self, index: usize, effects: &mut Vec<Effect>) {
        let Some(share) = self.team_shares.get(index).cloned() else {
            return;
        };
        let unsent = self.asking.unsent.to(&share).map(|u| u.key);
        let asked = self.asked_of(&share).map(|(a, _)| a.id.clone());
        match (unsent, asked) {
            (Some(key), _) if self.asking.unsent.unseen_to(&share) => self.open_unsent(key),
            (_, Some(id)) => self.read_answer(id, effects),
            (Some(key), None) => self.open_unsent(key),
            (None, None) => self.ask_teammate(share, ""),
        }
    }

    pub(super) fn asked_lines(&self) -> Vec<String> {
        let none = self.asking.list.is_empty() && self.asking.unsent.is_empty();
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
                _ if self.asking.unread.contains(&a.id) => a.ended_sign(),
                status if waiting(status) => '?',
                _ => ' ',
            };
            let state = self.texts.get(&format!("request_state.{}", a.status));
            let question = a.question.split_whitespace().collect::<Vec<_>>().join(" ");
            let label = format!("{sign} {} · {state} · {question}", self.asked_name(a));
            Item::new(label, Action::ReadAnswer(a.id.clone()))
        };
        let list = self.asking.list.iter().take(LISTED).map(item);
        let shares = self.item("tui.asked.new", Action::OpenPage(Page::TeamShares));
        let close = self.item("tui.menu.close", Action::Dismiss);
        let unsent = self.unsent_items().into_iter();
        unsent.chain(list).chain([shares.apart(), close]).collect()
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
        (self.asked_name(asked), lines, items)
    }
}

/// The request behind [`Effect::Ask`].
pub(super) fn request(share: &TeamShare, text: &str) -> Request {
    Request::AskRemote {
        owner: share.owner.clone(),
        alias: share.alias.clone(),
        session_id: share.session_id.clone(),
        text: text.to_owned(),
        tell: true,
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
            session_id: if alias == "api" { "ses_9" } else { "ses_1" }.into(),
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

    fn rows(app: &App) -> String {
        let backend = ratatui::backend::TestBackend::new(AREA.width, AREA.height);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        let draw = |f: &mut ratatui::Frame<'_>| super::super::view::render(app, f);
        terminal.draw(draw).unwrap();
        let cells = terminal.backend().buffer().content().iter();
        cells.map(|c| c.symbol()).collect()
    }

    /// A refusal is no answer: it is said as what it is, and nothing looks like one to read.
    #[test]
    fn a_question_that_was_declined_does_not_look_answered() {
        for (language, bar) in [
            ("en", "@deniz said no: Ctrl+B q"),
            ("tr", "@deniz hayır dedi: Ctrl+B q"),
        ] {
            let mut app = app();
            app.speak(crate::messages::Messages::for_language(language));
            app.questions_asked(&json!([told("r1", "pending_approval", false, true)]));
            let declined = told("r1", "declined", true, true);
            assert!(app.questions_asked(&json!([declined.clone()])));
            assert_eq!(app.share_row(&app.team_shares[0]), "✗ @deniz/payments");
            let words = bar.replace(": Ctrl+B q", "");
            let all = rows(&app);
            assert!(!all.contains('✓') && all.contains('✗'), "{all}");
            assert_eq!(all.matches(&words).count(), 1, "in one place: {all}");
            // Its message is gone, and nobody looked: the bar goes on saying it.
            app.forget_answer_toast("r1");
            let all = rows(&app);
            assert_eq!(all.matches(bar).count(), 1, "{all}");

            // Beside answers, only those are counted as such.
            let answered = told("r2", "answered", true, true);
            app.questions_asked(&json!([answered, declined]));
            let one = app.texts.get("tui.status.answer");
            assert_eq!(app.unread_text(), Some(one));
            app.open_page(Page::Asked, &mut Vec::new());
            let shown = window(&app);
            assert!(
                shown.contains("✓ @deniz") && shown.contains("✗ @deniz"),
                "{shown}"
            );

            // Looked at once, it calls for nothing any more.
            let mut effects = Vec::new();
            app.read_answer("r1".into(), &mut effects);
            assert!(effects.contains(&Effect::AnswerRead { id: "r1".into() }));
            app.read_answer("r2".into(), &mut effects);
            assert_eq!(app.unread_text(), None);
            assert_eq!(app.share_row(&app.team_shares[0]), "● @deniz/payments");
        }
        let mut app = app();
        let gone = |id| told(id, "expired", true, true);
        app.questions_asked(&json!([gone("r1"), gone("r2")]));
        for id in ["r1", "r2"] {
            app.forget_answer_toast(id);
        }
        let text = app.unread_text().unwrap();
        assert_eq!(text, "2 questions got no answer: Ctrl+B q");
    }

    /// As a service lists it that keeps what is unread.
    fn told(id: &str, status: &str, unread: bool, tell: bool) -> Value {
        let mut item = sent(id, status, (status == "answered").then_some("Port 8080"));
        let now = now_ms();
        for (key, value) in [
            ("unread", json!(unread)),
            ("tell", json!(tell)),
            ("created_ms", json!(now)),
        ] {
            item[key] = value;
        }
        item
    }

    /// Asked, left, opened again: the service knows what is open and what nobody has read.
    #[test]
    fn an_answer_waits_for_a_window_that_was_not_there_when_it_was_asked() {
        let mut app = app();
        let open = told("r1", "pending_approval", false, true);
        assert!(!app.questions_asked(&json!([open])));
        assert_eq!(app.share_row(&app.team_shares[0]), "? @deniz/payments");
        assert_eq!(app.unread_text(), None);

        let answered = json!([told("r1", "answered", true, true)]);
        assert!(app.questions_asked(&answered), "it came just now");
        assert!(!app.questions_asked(&answered), "and is told once");
        assert_eq!(app.share_row(&app.team_shares[0]), "✓ @deniz/payments");
        assert_eq!(
            app.unread_text().as_deref(),
            Some("1 answer to read: Ctrl+B q")
        );

        // Another window that opens now says so too, without a bell for old news.
        let mut later = self::app();
        assert!(!later.questions_asked(&answered));
        assert_eq!(later.share_row(&later.team_shares[0]), "✓ @deniz/payments");

        // Read here: the service hears of it, and a list from before that changes nothing.
        let mut effects = Vec::new();
        app.on_team_share(0, &mut effects);
        assert!(effects.contains(&Effect::AnswerRead { id: "r1".into() }));
        assert!(window(&app).contains("Port 8080"));
        app.overlay = None;
        assert!(!app.questions_asked(&answered));
        assert_eq!(app.unread_text(), None);

        // The other window hears it from the service.
        assert!(!later.questions_asked(&json!([told("r1", "answered", false, true)])));
        assert_eq!(later.share_row(&later.team_shares[0]), "● @deniz/payments");
    }

    #[test]
    fn an_answer_that_comes_while_its_question_is_open_is_read() {
        let mut app = app();
        app.questions_asked(&json!([told("r1", "pending_approval", false, true)]));
        app.on_team_share(0, &mut Vec::new());
        assert_eq!(app.read_as_it_came(), None);
        assert!(!app.questions_asked(&json!([told("r1", "answered", true, true)])));
        assert_eq!(app.read_as_it_came().as_deref(), Some("r1"));
        assert_eq!(app.unread_text(), None);
    }

    #[test]
    fn the_key_for_what_waits_leads_to_unread_answers() {
        let mut app = app();
        let one = told("r1", "answered", true, true);
        app.questions_asked(&json!([one.clone()]));
        app.open_waiting(&mut Vec::new());
        assert!(window(&app).contains("Port 8080"));

        let mut app = self::app();
        app.questions_asked(&json!([told("r2", "declined", true, true), one]));
        assert_eq!(
            app.unread_text().as_deref(),
            Some("1 answer to read: Ctrl+B q")
        );
        app.open_waiting(&mut Vec::new());
        assert_eq!(window(&app).matches('✓').count(), 1, "{}", window(&app));
    }

    /// One that nobody ever ended, and one that an agent asked, point to nothing.
    #[test]
    fn a_question_of_yesterday_or_of_an_agent_leaves_the_row_alone() {
        let mut app = app();
        let mut old = told("r1", "pending_approval", false, true);
        old["created_ms"] = json!(now_ms() - LIVES_MS);
        let agents = told("r2", "pending_approval", false, false);
        app.questions_asked(&json!([agents, old]));
        assert_eq!(app.share_row(&app.team_shares[0]), "● @deniz/payments");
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

    /// Two terminals of one name: the row, the answer and "Ask again" are about the one asked.
    #[test]
    fn of_two_terminals_with_one_name_the_one_that_was_asked_is_meant() {
        let mut app = app();
        let laptop = TeamShare {
            device: "deniz-laptop".into(),
            session_id: "ses_2".into(),
            ..share("payments")
        };
        app.team_shares = vec![share("payments"), laptop.clone()];
        let mut asked = told("r1", "answered", true, true);
        asked["session_id"] = json!("ses_2");
        app.questions_asked(&json!([asked]));
        let row = |app: &App, i: usize, room| app.share_row_in(&app.team_shares[i], room);
        assert_eq!(row(&app, 0, 40), "● @deniz/payments · deniz-pc");
        assert_eq!(row(&app, 1, 40), "✓ @deniz/payments · deniz-laptop");
        assert_eq!(row(&app, 1, 25), "✓ payments · deniz-laptop");
        app.on_team_share(1, &mut Vec::new());
        assert!(window(&app).starts_with("@deniz/payments · deniz-laptop"));
        let Some(Overlay::Panel(open)) = &app.overlay else {
            panic!()
        };
        let again = open.items.iter().find_map(|i| match &i.action {
            Action::AskTeammate(share) => Some(share.clone()),
            _ => None,
        });
        assert_eq!(again.as_ref(), Some(&laptop));
        app.on_team_share(0, &mut Vec::new());
        let Some(Overlay::Input(input)) = &app.overlay else {
            panic!("the other one was not asked: {:?}", app.overlay)
        };
        assert!(input.title.ends_with("deniz-pc"), "{}", input.title);
        // One name, one computer: nothing more is said.
        app.team_shares.truncate(1);
        assert_eq!(row(&app, 0, 40), "● @deniz/payments");
    }

    /// It can be asked all the same: its owner answers, or opens an agent there.
    #[test]
    fn whoever_asks_sees_first_that_no_agent_is_open_there() {
        let mut app = app();
        app.team_shares[0].state = "no_agent".into();
        assert_eq!(app.share_row(&app.team_shares[0]), "– @deniz/payments");
        let hint = |app: &App| match &app.overlay {
            Some(Overlay::Input(input)) => input.hint.clone(),
            other => panic!("{other:?}"),
        };
        app.on_team_share(0, &mut Vec::new());
        assert!(
            hint(&app).contains("No agent is open there"),
            "{}",
            hint(&app)
        );
        assert!(matches!(&typed(&mut app, "Hi")[..], [Effect::Ask { .. }]));
        app.on_team_share(1, &mut Vec::new());
        assert!(hint(&app).contains("goes to the agent there"));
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
