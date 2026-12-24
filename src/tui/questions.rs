//! Teammates' questions on the owner's own screen (`conversation-2`): a card over the panes
//! that asks "may your agent answer?", shows how the answer is coming along and that it was sent,
//! and offers an answer that needs its owner's approval for reading and sending.
//!
//! The card never takes the keyboard (C-2): what is typed keeps going to the session, so a
//! question that appears while its owner is typing cannot be accepted by accident.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use ratatui::layout::Rect;
use weavr_types::Stage;

use super::app::{App, Notice};
use super::hits::{self, Target, width};
use super::overlay::{Action, Item, Page, wrap};
use super::toasts::Opens;
use crate::commands::printable;
use crate::inbox::{printable_text, wait_text, why_text};
use crate::ipc::{QuestionView, QuestionWay};
use crate::messages::Messages;
use crate::output::now_ms;
use weavr_client::{QuestionWait, question_ends};

/// Widest the card gets, border included.
const CARD_WIDTH: u16 = 60;
/// Under this many rows there is no card: the status bar says that a question waits.
const LOW: u16 = 16;
/// Rows of the question itself; a longer one is read in its window before it is accepted.
const TEXT_ROWS: usize = 4;
/// How long a question that waits for its agent keeps the card, and how long the end of an
/// agent's work is the end of its answer.
const SENT_SHOWN: Duration = Duration::from_secs(20);
/// How long an answer that went out can be opened here: its message waits behind open windows.
const SENT_KEPT: Duration = Duration::from_secs(10 * 60);
/// Clicks on a card that has just appeared under the mouse do nothing for this long.
const SETTLE: Duration = Duration::from_millis(500);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CardButton {
    Yes,
    /// The owner answers instead of an agent.
    Write,
    No,
    Read,
    Later,
}

/// What the owner decided about a question.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    /// Let the agent answer.
    Accept,
    Decline,
    /// Send the draft, or the owner's own words instead.
    Release(Option<String>),
    Discard,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    /// Waits for the owner to accept or decline.
    Asked,
    /// The agent works on it; what it is doing, when it says so.
    Answering(Option<Stage>),
    /// The answer waits to be read and sent.
    Draft(String),
    /// The open agent's answer went out by itself; what it said.
    Sent(String),
    /// It ended without an answer being sent: the status and why.
    Ended(String, Option<String>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Question {
    pub id: String,
    pub from: String,
    pub device: String,
    /// The terminal it is for, by its id and its alias.
    pub session: String,
    pub alias: String,
    pub text: String,
    pub state: State,
    /// How its session's agent can be asked.
    way: Option<QuestionWay>,
    /// Its owner reads the answer before it goes.
    approve_answer: bool,
    /// When it ends unanswered; 0 in a record that does not say. It ends with the grant it came
    /// by, too.
    expires_ms: i64,
    grant_id: String,
    /// Its answer was read from the agent's screen and wants a careful look.
    from_screen: bool,
    /// Why an agent that tried gave no answer; it waits for its owner again.
    back: Option<String>,
    /// Accepted, but the agent is busy or its owner is typing.
    queued: bool,
    /// What for, when the service says so.
    waits_for: Option<QuestionWait>,
    /// Why the owner's last decision could not be carried out.
    pub error: Option<String>,
}

impl Question {
    fn needs_owner(&self) -> bool {
        matches!(self.state, State::Asked | State::Draft(_))
    }

    /// Whether all is known that its owner must see before saying yes (WR-UI-03); `ends_ms` is
    /// when it can no longer be answered.
    fn complete(&self, ends_ms: i64, now_ms: i64) -> bool {
        let named = [&self.from, &self.device, &self.alias];
        ends_ms > now_ms && named.iter().all(|name| !name.is_empty())
    }

    /// The agent works on it: the service saw it do so.
    fn taken(&self) -> bool {
        matches!(self.state, State::Answering(Some(_))) && !self.queued
    }

    /// Whether the card is for it. What goes on or went well needs nobody, and the card stands
    /// on a terminal.
    fn for_the_card(&self) -> bool {
        !self.taken() && !matches!(self.state, State::Sent(_))
    }

    /// Whether an agent can take it; also where the service does not say how.
    fn for_an_agent(&self) -> bool {
        !matches!(self.way, Some(QuestionWay::Yourself | QuestionWay::None))
    }

    /// Changes when there is something new to see about the question.
    fn news_key(&self) -> (String, std::mem::Discriminant<State>) {
        (self.id.clone(), std::mem::discriminant(&self.state))
    }
}

#[derive(Debug, Default)]
pub struct Questions {
    list: Vec<Question>,
    /// The answers that went out and are not said yet: which question, and to whom.
    sent_to: Vec<(String, String)>,
    /// Put aside by the owner until something new happens.
    later: HashSet<(String, std::mem::Discriminant<State>)>,
    /// Decisions on their way to the service.
    deciding: HashSet<String>,
    /// When the service last changed a decided question; an older look at it says nothing new.
    changed: HashMap<String, i64>,
    /// The question whose window is open.
    pub reading: Option<String>,
    /// What the card shows, and since when.
    on_card: Option<((String, std::mem::Discriminant<State>), Instant)>,
    /// A window is open; the card waits until it is closed.
    covered: bool,
    /// Since when an answer is shown as sent.
    sent: HashMap<String, Instant>,
    /// The first list is how things already were.
    started: bool,
}

/// The card's parts; the view draws them and the mouse handler reads them.
pub struct Card {
    pub outer: Rect,
    pub title: String,
    pub rows: Vec<(Rect, String)>,
    pub buttons: Vec<(Rect, String, Target)>,
    /// The question does not fit and has to be read in its window.
    pub cut: bool,
}

/// What the interface shows of it; `None` for one that is over and done with.
fn shown(view: &QuestionView) -> Option<Question> {
    let draft = || view.draft.clone().unwrap_or_default();
    let state = match view.status.as_str() {
        "delivered" => State::Asked,
        "running" => State::Answering(view.stage),
        "draft" => State::Draft(draft()),
        "sending" | "ready" | "answered" if view.live => State::Sent(draft()),
        ended @ ("failed" | "cancelled" | "revoked" | "expired") => {
            State::Ended(ended.to_owned(), view.detail.clone())
        }
        _ => return None,
    };
    Some(Question {
        id: view.request_id.clone(),
        from: printable(&view.from),
        device: printable(&view.from_device),
        session: view.session_id.clone(),
        alias: printable(&view.alias),
        text: view.question.clone(),
        state,
        way: view.way,
        approve_answer: view.approve_answer,
        expires_ms: view.expires_ms,
        grant_id: view.grant_id.clone(),
        from_screen: view.detail.as_deref() == Some("from_screen"),
        back: view.detail.clone().filter(|_| view.status == "delivered"),
        queued: view.queued,
        waits_for: view.waits_for,
        error: None,
    })
}

/// Text from someone else as rows of at most `limit` columns, without control characters.
fn rows_of(text: &str, limit: u16) -> Vec<String> {
    let text = printable_text(text).replace('\t', "    ");
    text.lines().flat_map(|line| wrap(line, limit)).collect()
}

/// Who asks from where, what for, and how long it can still be answered: a word and its
/// value for each.
fn facts(q: &Question, ends_ms: i64, now_ms: i64, texts: &Messages) -> Vec<(String, String)> {
    let mut facts = vec![
        (
            texts.get("tui.question.from"),
            texts.fmt(
                "tui.question.from_whom",
                &[("login", &q.from), ("device", &q.device)],
            ),
        ),
        (
            texts.get("tui.question.for"),
            texts.fmt("tui.question.for_what", &[("alias", &q.alias)]),
        ),
    ];
    if q.needs_owner() {
        let left = ends_ms - now_ms;
        let (key, count) = match left / 60_000 {
            _ if ends_ms == 0 => ("tui.question.ends_unknown", 0),
            ..1 => ("tui.question.ends_now", 0),
            minutes @ ..60 => ("tui.question.ends_minutes", minutes),
            minutes => ("tui.question.ends_hours", minutes / 60),
        };
        let ends = texts.fmt(key, &[("count", &count.to_string())]);
        facts.push((texts.get("tui.question.ends"), ends));
    }
    facts
}

/// What is happening to the question, in a sentence.
fn state_text(q: &Question, deciding: bool, texts: &Messages) -> String {
    if deciding {
        return texts.get("tui.question.deciding");
    }
    if let Some(error) = &q.error {
        return error.clone();
    }
    let login = [("login", q.from.as_str())];
    match &q.state {
        State::Asked => {
            let key = match q.way {
                Some(QuestionWay::Yourself) => "tui.question.ask_yourself",
                Some(QuestionWay::None) => "tui.question.ask_none",
                _ if q.approve_answer => "tui.question.ask_read",
                _ => "tui.question.ask",
            };
            let ask = texts.fmt(key, &[login[0], ("alias", &q.alias)]);
            match &q.back {
                Some(why) => {
                    let why = why_text(texts, why);
                    format!("{} {ask}", texts.fmt("inbox.card_back", &[("why", &why)]))
                }
                None => ask,
            }
        }
        State::Draft(_) if q.from_screen => texts.get("inbox.card_from_screen"),
        State::Draft(_) => texts.get("tui.question.ready"),
        State::Sent(_) => texts.fmt("tui.question.answer_sent", &login),
        State::Answering(_) if q.queued => wait_text(texts, q.waits_for),
        State::Answering(None | Some(Stage::Waiting | Stage::Idle)) => {
            texts.get("tui.question.answering")
        }
        State::Answering(Some(Stage::Thinking)) => texts.get("tui.question.stage.thinking"),
        State::Answering(Some(Stage::Tool)) => texts.get("tui.question.stage.tool"),
        State::Answering(Some(Stage::Working)) => texts.get("tui.question.stage.working"),
        State::Ended(status, detail) => {
            let status = texts.get(&format!("inbox_state.{status}"));
            match detail {
                Some(detail) => format!("{status} ({})", why_text(texts, detail)),
                None => status,
            }
        }
    }
}

impl Questions {
    /// Takes the service's current list; `true` when its owner should hear about it.
    pub fn update(&mut self, views: &[QuestionView], now: Instant) -> bool {
        let (mut news, mut tell) = (false, Vec::new());
        let mut list: Vec<Question> = Vec::new();
        for item in views {
            let Some(mut new) = shown(item) else { continue };
            let old = self.get(&new.id);
            if self
                .changed
                .get(&new.id)
                .is_some_and(|at| item.updated_ms < *at)
            {
                list.extend(old.cloned());
                continue;
            }
            match (&new.state, old.map(|q| &q.state)) {
                // Ended before this interface knew it, or already told.
                (State::Ended(..) | State::Sent(_), None) => continue,
                (State::Ended(..), Some(State::Ended(..))) => {}
                (_, Some(before))
                    if std::mem::discriminant(before) == std::mem::discriminant(&new.state) => {}
                (State::Answering(_), _) => {}
                _ => news = self.started,
            }
            let sent = |q: &Question| matches!(q.state, State::Sent(_));
            // What its owner sent by hand is said as that is done.
            if sent(&new) && !old.is_some_and(sent) && !self.deciding.contains(&new.id) {
                tell.push((new.id.clone(), new.from.clone()));
            }
            new.error = old.and_then(|q| q.error.clone());
            list.push(new);
        }
        self.sent_to.extend(tell);
        // An ending stays until its owner closes it.
        let ended = |q: &&Question| matches!(q.state, State::Ended(..) | State::Sent(_));
        let told = self.list.iter().filter(ended);
        let told: Vec<Question> = told
            .filter(|q| !list.iter().any(|new| new.id == q.id))
            .cloned()
            .collect();
        list.extend(told);
        for q in list.iter().filter(|q| matches!(q.state, State::Sent(_))) {
            self.sent.entry(q.id.clone()).or_insert(now);
        }
        let over = |at: &Instant| now.saturating_duration_since(*at) >= SENT_KEPT;
        let reading = self.reading.as_deref();
        list.retain(|q| {
            !matches!(q.state, State::Sent(_))
                || reading == Some(q.id.as_str())
                || !(self.sent.get(&q.id).is_some_and(over) || self.later.contains(&q.news_key()))
        });
        list.retain(|q| {
            !matches!(q.state, State::Ended(..)) || !self.later.contains(&q.news_key())
        });
        self.list = list;
        self.started = true;
        self.place(now);
        // An agent can be busy for long. The card comes back when its owner is needed.
        if let Some((key, since)) = &self.on_card
            && now.saturating_duration_since(*since) >= SENT_SHOWN
            && self
                .on_card()
                .is_some_and(|q| matches!(q.state, State::Answering(_)))
        {
            self.later.insert(key.clone());
            self.place(now);
        }
        news
    }

    /// Whether the terminal's agent works on a question or answered one just now: that is said,
    /// and "finished" beside it would be about the same thing.
    pub fn about(&self, session: &str) -> bool {
        let card = self.on_card().filter(|q| q.state != State::Asked);
        let just = |q: &Question| {
            self.sent
                .get(&q.id)
                .is_some_and(|s| s.elapsed() < SENT_SHOWN)
        };
        let told = |q: &&Question| q.taken() || just(q);
        let mut told = self.list.iter().filter(told).chain(card);
        told.any(|q| q.session == session)
    }

    /// Notes since when the card shows what it shows.
    fn place(&mut self, now: Instant) {
        let key = self.on_card().map(Question::news_key);
        if self.on_card.as_ref().map(|(k, _)| k) != key.as_ref() {
            self.on_card = key.map(|k| (k, now));
        }
    }

    pub fn get(&self, id: &str) -> Option<&Question> {
        self.list.iter().find(|q| q.id == id)
    }

    /// How many wait for their owner.
    pub fn waiting(&self) -> usize {
        self.list.iter().filter(|q| q.needs_owner()).count()
    }

    /// The question the card is about: those that need their owner first, then the oldest.
    pub fn on_card(&self) -> Option<&Question> {
        let shown = || {
            let list = self.list.iter();
            list.filter(|q| q.for_the_card() && !self.later.contains(&q.news_key()))
        };
        shown()
            .find(|q| q.needs_owner())
            .or_else(|| shown().find(|q| matches!(q.state, State::Ended(..))))
            .or_else(|| shown().next())
    }

    /// The question a key press opens, also one put aside.
    pub fn next(&self) -> Option<&Question> {
        let waiting = |q: &&Question| q.needs_owner();
        // The card names the key.
        let card = self.on_card().filter(waiting);
        card.or_else(|| self.list.iter().find(waiting))
            .or_else(|| self.list.first())
    }

    /// The question an agent works on or is to work on, when the card does not say so.
    pub fn answering(&self) -> Option<&Question> {
        let card = self.on_card().map(|q| &q.id);
        let accepted = |q: &&Question| matches!(q.state, State::Answering(_));
        let mut list = self.list.iter().filter(accepted);
        list.find(|q| Some(&q.id) != card)
    }

    pub fn deciding(&self, id: &str) -> bool {
        self.deciding.contains(id)
    }

    /// Whether a window is open. The card counts as new when it comes back after one.
    pub fn cover(&mut self, open: bool, now: Instant) {
        if self.covered
            && !open
            && let Some((_, since)) = &mut self.on_card
        {
            *since = now;
        }
        self.covered = open;
    }

    /// Whether the card has been there long enough for a click on it to be meant.
    pub fn settled(&self, now: Instant) -> bool {
        let shown = self.on_card.as_ref().filter(|_| !self.covered);
        shown.is_some_and(|(_, since)| now.saturating_duration_since(*since) >= SETTLE)
    }

    /// A decision is on its way.
    pub fn decide(&mut self, id: &str) {
        self.deciding.insert(id.to_owned());
        if let Some(q) = self.list.iter_mut().find(|q| q.id == id) {
            q.error = None;
        }
    }

    /// The service took the decision and says how the question is now, or why not.
    pub fn decided(
        &mut self,
        id: &str,
        result: Result<Option<QuestionView>, String>,
        now: Instant,
    ) {
        self.deciding.remove(id);
        let place = self.list.iter().position(|q| q.id == id);
        match (result, place) {
            (Ok(Some(item)), _) => {
                self.changed.insert(id.to_owned(), item.updated_ms);
                if let Some(i) = place {
                    self.list.splice(i..=i, shown(&item));
                }
            }
            // An answer that cannot be read: the next list says how it is.
            (Ok(None), _) => {}
            (Err(reason), Some(i)) => self.list[i].error = Some(reason),
            (Err(_), None) => {}
        }
        self.place(now);
    }

    /// Hides the card until something new happens; an ended question is gone.
    pub fn put_aside(&mut self, id: &str, now: Instant) {
        if let Some(key) = self.get(id).map(Question::news_key) {
            self.later.insert(key);
        }
        self.list
            .retain(|q| q.id != id || !matches!(q.state, State::Ended(..) | State::Sent(_)));
        self.place(now);
    }
}

impl App {
    /// Says which answers went out since the last time; a click opens them.
    pub(super) fn tell_of_answers(&mut self) {
        for (id, from) in std::mem::take(&mut self.questions.sent_to) {
            // Whoever has it open sees it.
            let open = matches!(self.page(), Some((Page::Question, _)));
            if open && self.questions.reading.as_ref() == Some(&id) {
                continue;
            }
            let text = self.texts.fmt("tui.toast.answer_sent", &[("login", &from)]);
            self.say_to_open(Opens::Question(id), text);
        }
    }

    /// What the status bar says of an accepted question without a card: that the agent works on
    /// it, or that it waits, perhaps for its owner to clear the input row.
    pub(super) fn answering_text(&self) -> Option<String> {
        let q = self.questions.answering()?;
        let key = match q.queued {
            true => "tui.status.queued",
            false => "tui.status.answering",
        };
        Some(self.texts.fmt(key, &[("login", &q.from)]))
    }

    /// When the question can no longer be answered.
    fn question_ends(&self, q: &Question) -> i64 {
        question_ends(q.expires_ms, &q.grant_id, self.shares.all())
    }

    /// Where the card goes: over the top right of the panes, below their titles. An open window
    /// has the screen for itself.
    pub fn card(&self, area: Rect) -> Option<Card> {
        let q = self.questions.on_card()?;
        if area.height < LOW || self.overlay.is_some() || self.help {
            return None;
        }
        let texts = &self.texts;
        let panes = self.panes(area);
        let outer_width = CARD_WIDTH.min(panes.width.saturating_sub(2));
        let inner_width = outer_width.saturating_sub(4);
        if inner_width < 20 {
            return None;
        }
        let mut question = rows_of(&q.text, inner_width);
        let cut = question.len() > TEXT_ROWS;
        if cut {
            question.truncate(TEXT_ROWS);
            if let Some(last) = question.last_mut() {
                *last = hits::clip(&format!("{last} …"), inner_width);
            }
        }
        let deciding = self.questions.deciding(&q.id);
        let (ends_ms, now_ms) = (self.question_ends(q), now_ms());
        let facts = facts(q, ends_ms, now_ms, texts);
        let words = facts.iter().map(|(word, _)| width(word)).max();
        let pad = usize::from(words.unwrap_or_default());
        let fact = |(word, value): (String, String)| {
            let gap = " ".repeat(pad - usize::from(width(&word)));
            hits::clip(&format!("{word}{gap}  {value}"), inner_width)
        };
        let state = wrap(&state_text(q, deciding, texts), inner_width);
        let facts: Vec<String> = facts.into_iter().map(fact).collect();
        // Rows of air, the first ones to go where there is little room.
        let used = facts.len() + question.len() + state.len();
        let air = usize::from(panes.height).saturating_sub(used + 4).min(3);
        let gap = |wanted: usize| (air >= wanted).then(String::new);
        let mut text = facts;
        text.extend(gap(2));
        text.extend(question);
        text.extend(gap(1));
        text.extend(state);
        text.extend(gap(3));
        let choices: &[(&str, CardButton)] = match &q.state {
            _ if deciding => &[],
            State::Asked if !q.complete(ends_ms, now_ms) => &[
                ("read", CardButton::Read),
                ("no", CardButton::No),
                ("later", CardButton::Later),
            ],
            State::Asked if cut => &[
                ("read", CardButton::Read),
                ("write", CardButton::Write),
                ("no", CardButton::No),
                ("later", CardButton::Later),
            ],
            State::Asked if !q.for_an_agent() => &[
                ("write", CardButton::Write),
                ("no", CardButton::No),
                ("later", CardButton::Later),
            ],
            State::Asked => &[
                ("yes", CardButton::Yes),
                ("write", CardButton::Write),
                ("no", CardButton::No),
                ("later", CardButton::Later),
            ],
            State::Draft(_) => &[
                ("read_send", CardButton::Read),
                ("later", CardButton::Later),
            ],
            State::Answering(_) if q.waits_for.is_some() => &[
                ("write", CardButton::Write),
                ("no", CardButton::No),
                ("close", CardButton::Later),
            ],
            State::Answering(_) | State::Sent(_) | State::Ended(..) => {
                &[("close", CardButton::Later)]
            }
        };
        let height = u16::try_from(text.len() + 3).unwrap_or(u16::MAX);
        if height + 1 > panes.height {
            return None;
        }
        let outer = Rect {
            x: panes.x + panes.width - outer_width - 1,
            y: panes.y + 1,
            width: outer_width,
            height,
        };
        let row = |i: usize| Rect {
            x: outer.x + 2,
            y: outer.y + 1 + u16::try_from(i).unwrap_or(u16::MAX),
            width: inner_width,
            height: 1,
        };
        let buttons_row = row(text.len());
        let mut x = buttons_row.x;
        let mut buttons = Vec::new();
        for (name, button) in choices {
            let label = texts.get(&format!("tui.question.{name}"));
            let w = width(&label);
            if x + w <= buttons_row.x + buttons_row.width {
                let place = Rect {
                    x,
                    width: w,
                    ..buttons_row
                };
                buttons.push((place, label, Target::Question(*button)));
            }
            x += w + 1;
        }
        let mut rows: Vec<(Rect, String)> = Vec::new();
        let mut title = texts.fmt("tui.question.title", &[("login", &q.from)]);
        let list = self.questions.list.iter();
        let mut order: Vec<&Question> = list.filter(|q| q.for_the_card()).collect();
        if order.len() > 1 {
            // Those that wait for the owner are counted first.
            order.sort_by_key(|o| !o.needs_owner());
            let at = order.iter().take_while(|o| o.id != q.id).count();
            let numbers = [
                ("at", &*(at + 1).to_string()),
                ("all", &*order.len().to_string()),
            ];
            title = format!("{title} · {}", texts.fmt("tui.question.count", &numbers));
        }
        let all = text.into_iter().enumerate().map(|(i, t)| (row(i), t));
        rows.splice(0..0, all);
        Some(Card {
            outer,
            title: hits::clip(&title, outer_width.saturating_sub(4)),
            rows,
            buttons,
            cut,
        })
    }

    /// Opens the window of the question that waits longest, or of the one named.
    pub fn read_question(&mut self, id: Option<&str>) {
        let found = match id {
            Some(id) => self.questions.get(id),
            None => self.questions.next(),
        };
        let Some(id) = found.map(|q| q.id.clone()) else {
            self.notice = Some(Notice::Text(self.texts.get("tui.question.none")));
            return;
        };
        self.questions.reading = Some(id);
        self.open_page(Page::Question, &mut Vec::new());
    }

    /// The window about the question being read: its title, text and choices.
    pub(super) fn question_window(&self) -> (String, Vec<String>, Vec<Item>) {
        let texts = &self.texts;
        let reading = self.questions.reading.as_deref();
        let Some(q) = reading.and_then(|id| self.questions.get(id)) else {
            let close = self.item("tui.menu.close", Action::Dismiss);
            let gone = texts.get("tui.question.gone");
            return (String::new(), vec![gone], vec![close]);
        };
        let title = texts.fmt("tui.question.title", &[("login", &q.from)]);
        let facts = facts(q, self.question_ends(q), now_ms(), texts).into_iter();
        let facts: Vec<String> = facts
            .map(|(word, value)| format!("{word} {value}"))
            .collect();
        let mut lines = vec![facts.join(" · "), String::new()];
        let shown = |text: &str| -> Vec<String> {
            let text = printable_text(text).replace('\t', "    ");
            text.lines().map(str::to_owned).collect()
        };
        lines.extend(shown(&q.text));
        lines.push(String::new());
        let deciding = self.questions.deciding(&q.id);
        if let State::Draft(answer) = &q.state {
            if q.from_screen {
                lines.push(texts.get("inbox.card_from_screen"));
            }
            lines.push(texts.get("inbox.card_draft"));
            lines.push(String::new());
            lines.extend(shown(answer));
        }
        if let State::Sent(answer) = &q.state {
            lines.push(texts.get("inbox.card_sent"));
            lines.push(String::new());
            lines.extend(shown(answer));
            lines.push(String::new());
        }
        if !matches!(q.state, State::Draft(_)) || deciding || q.error.is_some() {
            lines.push(state_text(q, deciding, texts));
        }
        let decide = |key: &str, decision| self.item(key, Action::Decide(q.id.clone(), decision));
        // First, so that Enter alone decides nothing.
        let leave = match q.needs_owner() {
            true => "tui.question.menu.later",
            false => "tui.menu.close",
        };
        let mut items = vec![self.item(leave, Action::Later(q.id.clone()))];
        match &q.state {
            _ if deciding => {}
            State::Asked => {
                if q.for_an_agent() {
                    items.push(decide("tui.question.menu.accept", Decision::Accept));
                }
                items.push(self.item("tui.question.menu.own", Action::OwnAnswer(q.id.clone())));
                items.push(decide("tui.question.menu.decline", Decision::Decline));
            }
            State::Draft(_) => items.extend([
                decide("tui.question.menu.send", Decision::Release(None)),
                self.item("tui.question.menu.own", Action::OwnAnswer(q.id.clone())),
                decide("tui.question.menu.discard", Decision::Discard),
            ]),
            // The agent does not have it yet: whoever will not wait can still answer.
            State::Answering(_) if q.waits_for.is_some() => {
                items.push(self.item("tui.question.menu.own", Action::OwnAnswer(q.id.clone())));
                items.push(decide("tui.question.menu.decline", Decision::Decline));
            }
            State::Answering(_) | State::Sent(_) | State::Ended(..) => {}
        }
        (title, lines, items)
    }

    /// A click on one of the card's buttons.
    pub(super) fn on_card_button(&mut self, button: CardButton) -> Option<Action> {
        let id = self.questions.on_card()?.id.clone();
        Some(match button {
            CardButton::Yes => Action::Decide(id, Decision::Accept),
            CardButton::Write => Action::OwnAnswer(id),
            CardButton::No => Action::Decide(id, Decision::Decline),
            CardButton::Later => Action::Later(id),
            CardButton::Read => {
                self.read_question(Some(&id));
                return None;
            }
        })
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use crate::tui::testing;
    use serde_json::{Value, json};
    use weavr_types::{Layout, SessionId};

    use super::super::app::Effect;
    use super::super::keys::{MouseButton, MouseEvent, MouseKind};
    use super::super::overlay::Overlay;
    use super::super::watching::question_in;
    use super::*;

    const AREA: Rect = Rect {
        x: 0,
        y: 0,
        width: 100,
        height: 24,
    };

    fn app() -> App {
        let id = SessionId::parse(&format!("ses_{}", "a".repeat(32))).unwrap();
        let mut app = App::new("C:/proje".into(), Layout::new(Some(id.clone())), Vec::new());
        app.add_session(id, "api".into(), 70, 20);
        app
    }

    /// `adapter-4` E-4: while the agent does not have the question, its owner is not stuck.
    #[test]
    fn a_question_that_waits_for_the_agent_can_be_answered_or_declined() {
        let start = Instant::now();
        let labels = |app: &App| -> Vec<String> {
            let card = app.card(AREA).expect("no card");
            card.buttons.into_iter().map(|(_, l, _)| l).collect()
        };
        let mut queued = question("r1", "running");
        queued["live"] = true.into();
        queued["queued"] = true.into();
        let mut old = app();
        give(&mut old, &[queued.clone()], start);
        assert_eq!(labels(&old).len(), 1, "a service that cannot do it yet");

        queued["waits_for"] = "typing".into();
        let mut app = app();
        give(&mut app, &[queued], start);
        assert_eq!(labels(&app).len(), 3);
        let card = app.card(AREA).expect("no card");
        let said: Vec<String> = card.rows.into_iter().map(|(_, t)| t).collect();
        assert!(said.join(" ").contains("was not sent"), "{said:?}");
        app.on_keys(b"\x02q", AREA);
        let actions: Vec<Action> = window(&app)
            .items
            .iter()
            .map(|i| i.action.clone())
            .collect();
        assert!(actions.contains(&Action::OwnAnswer("r1".into())));
        assert!(actions.contains(&Action::Decide("r1".into(), Decision::Decline)));
        app.act(Action::OwnAnswer("r1".into()), AREA, &mut Vec::new());
        let decision = Decision::Release(Some("Port 8080".into()));
        let sent = app.on_keys(b"Port 8080\r", AREA);
        assert!(sent.contains(&Effect::Decide {
            id: "r1".into(),
            decision
        }));
    }

    fn question(id: &str, status: &str) -> Value {
        json!({
            "request_id": id, "from": "elif", "from_device": "elif-pc", "alias": "api",
            "question": "Bu ekran ne yapıyor?", "status": status, "stage": null,
            "draft": "Üç alan zorunlu.\nSon satır.", "detail": null,
            "expires_ms": now_ms() + 23 * 3_600_000 + 1_800_000,
        })
    }

    fn views(list: &[Value]) -> Vec<QuestionView> {
        list.iter().filter_map(question_in).collect()
    }

    fn give(app: &mut App, list: &[Value], at: Instant) -> bool {
        app.questions.update(&views(list), at)
    }

    /// Clicks a card button well after the card appeared.
    fn click(app: &mut App, button: CardButton, at: Instant) -> Vec<Effect> {
        let card = app.card(AREA).expect("no card");
        let (rect, ..) = card
            .buttons
            .iter()
            .find(|(_, _, t)| *t == Target::Question(button))
            .unwrap_or_else(|| panic!("no {button:?}"));
        app.on_mouse_at(
            MouseEvent {
                kind: MouseKind::Press(MouseButton::Left),
                col: rect.x + 1,
                row: rect.y,
                mods: 0,
            },
            AREA,
            at,
        )
    }

    /// A window has the screen for itself, and the click that closes it never meets [Yes].
    #[test]
    fn the_card_steps_aside_for_a_window_and_takes_no_press_right_after() {
        let (mut app, start) = (app(), Instant::now());
        let after = |ms| start + Duration::from_millis(ms);
        give(&mut app, &[question("r1", "delivered")], start);
        app.on_keys(b"\x02m", AREA);
        app.tick(after(5000));
        assert!(app.card(AREA).is_none(), "the menu is open");
        app.on_keys(b"\x1b", AREA);
        app.overlay = None;
        assert!(click(&mut app, CardButton::Yes, after(5001)).is_empty());
        app.tick(after(5002));
        assert!(click(&mut app, CardButton::Yes, after(5400)).is_empty());
        let effects = click(&mut app, CardButton::Yes, after(5600));
        assert_eq!(effects, decision("r1", Decision::Accept));
    }

    /// The card changes with the decision, not with the next list; and a list that was read
    /// before the decision does not bring "Read and send" back for an answer already sent.
    #[test]
    fn a_sent_answer_leaves_the_card_at_once_and_for_good() {
        let (mut app, now) = (app(), Instant::now());
        let at = |status: &str, ms: i64| {
            let mut q = question("r1", status);
            q["updated_ms"] = json!(ms);
            q
        };
        give(&mut app, &[at("draft", 10)], now);
        app.questions.decide("r1");
        app.questions
            .decided("r1", Ok(question_in(&at("sending", 20))), now);
        assert!(app.card(AREA).is_none());
        assert!(!give(&mut app, &[at("draft", 10)], now));
        assert!(app.card(AREA).is_none());
        // What happens to it later is told as ever.
        give(&mut app, &[at("draft", 30)], now);
        assert!(app.card(AREA).is_some());
    }

    #[test]
    fn an_accepted_question_is_shown_as_being_answered_at_once() {
        let (mut app, now) = (app(), Instant::now());
        give(&mut app, &[question("r1", "delivered")], now);
        app.questions.decide("r1");
        app.questions
            .decided("r1", Ok(question_in(&question("r1", "running"))), now);
        let state = app.questions.get("r1").map(|q| q.state.clone());
        assert_eq!(state, Some(State::Answering(None)));
    }

    fn rows(app: &App, area: Rect) -> String {
        testing::rows(app, (area.width, area.height)).join("\n")
    }

    fn taken(id: &str) -> Value {
        let mut q = question(id, "running");
        (q["live"], q["stage"]) = (true.into(), "thinking".into());
        q
    }

    /// Once the agent has the question nobody has to do anything: the card gives the terminal
    /// back, and the bar says it once.
    #[test]
    fn the_card_leaves_once_the_agent_has_the_question() {
        for language in ["en", "tr"] {
            let (mut app, start) = (app(), Instant::now());
            app.speak(Messages::for_language(language));
            give(&mut app, &[question("r1", "delivered")], start);
            click(&mut app, CardButton::Yes, start + SETTLE * 2);
            let mut accepted = question("r1", "running");
            app.questions
                .decided("r1", Ok(question_in(&accepted)), start);
            app.tick(start);
            assert!(app.card(AREA).is_some(), "nobody knows yet whether it has");
            accepted["queued"] = true.into();
            give(&mut app, &[accepted], start);
            app.tick(start);
            assert!(app.card(AREA).is_some() && app.notice.is_none(), "it waits");
            let bar = |app: &App| rows(app, AREA).lines().last().unwrap().to_owned();
            assert!(!bar(&app).contains("@elif"));
            let bell = give(&mut app, &[taken("r1")], start);
            app.tick(start);
            assert!(app.card(AREA).is_none() && !bell);
            assert!(bar(&app).contains("@elif"), "{}", bar(&app));
            // Its window is still there for whoever wants to look.
            app.on_keys(b"\x02q", AREA);
            assert!(window(&app).lines.iter().any(|l| l.contains("Bu ekran")));
            app.overlay = None;
            // What went wrong is on the card.
            let mut failed = question("r1", "failed");
            failed["detail"] = "timed_out".into();
            assert!(give(&mut app, &[failed], start));
            app.tick(start);
            assert!(app.card(AREA).is_some());
            assert!(!bar(&app).contains("@elif"), "it does not any more");
        }
    }

    /// An agent can be busy for long, and its terminal is what the card stands on.
    #[test]
    fn a_question_that_waits_for_the_agent_does_not_keep_the_card() {
        let (mut app, start) = (app(), Instant::now());
        let mut queued = question("r1", "running");
        queued["queued"] = true.into();
        give(&mut app, std::slice::from_ref(&queued), start);
        assert!(app.card(AREA).is_some());
        assert_eq!(app.answering_text(), None, "the card says it");
        give(&mut app, &[queued], start + Duration::from_secs(21));
        assert!(app.card(AREA).is_none());
        let said = app.answering_text();
        assert_eq!(said.as_deref(), Some("Waits for your agent: @elif"));
        // A click on it opens its window, which says what it waits for.
        let screen = rows(&app, AREA);
        let bar = screen.lines().last().unwrap();
        let at = bar.find("Waits for").unwrap_or_else(|| panic!("{bar}"));
        let press = MouseEvent {
            kind: MouseKind::Press(MouseButton::Left),
            col: u16::try_from(bar[..at].chars().count()).unwrap() + 2,
            row: AREA.height - 1,
            mods: 0,
        };
        app.on_mouse_at(press, AREA, start + Duration::from_secs(30));
        let lines = window(&app).lines.join(" ");
        assert!(
            lines.contains("Waiting for your agent to be free"),
            "{lines}"
        );
        app.overlay = None;
        give(&mut app, &[question("r1", "draft")], start);
        assert!(app.card(AREA).is_some(), "its answer waits for the owner");

        // Not every tool lets see how far it is.
        let mut app = self::app();
        give(&mut app, &[question("r1", "running")], start);
        assert!(app.card(AREA).is_some() && app.answering_text().is_none());
        let later = start + Duration::from_secs(21);
        give(&mut app, &[question("r1", "running")], later);
        assert!(app.card(AREA).is_none());
        let said = app.answering_text();
        assert_eq!(said.as_deref(), Some("Your agent is answering @elif"));
    }

    /// The question ends with the share it came by, which can be long before its own day is over.
    #[test]
    fn the_card_says_the_earlier_end() {
        let held = |id: &str, minutes: i64, unlimited: bool| -> weavr_client::Held {
            let end = weavr_types::iso8601_utc(now_ms() + minutes * 60_000 + 30_000);
            let end = (!unlimited).then_some(end);
            serde_json::from_value(json!({"id": id, "session_id": "ses_1", "expires_at": end,
                "unlimited": unlimited, "capabilities": ["ask"]}))
            .unwrap()
        };
        let mut q = question("r1", "delivered");
        q["grant_id"] = "grt_1".into();
        for (held, en, tr) in [
            (vec![held("grt_1", 58, false)], "58 min", "58 dakika"),
            (vec![held("grt_1", 58 * 60, false)], "23 h", "23 saat"),
            (vec![held("grt_1", 0, true)], "23 h", "23 saat"),
            (vec![held("grt_2", 58, false)], "23 h", "23 saat"),
        ] {
            for (language, wanted) in [("en", en), ("tr", tr)] {
                let mut app = app();
                app.speak(Messages::for_language(language));
                app.shares = super::super::shares::Shares::new(&held, &[], "2026-12-23T00:00:00Z");
                give(&mut app, std::slice::from_ref(&q), Instant::now());
                let card = app.card(AREA).unwrap();
                let end = &card.rows[2].1;
                assert!(end.contains(wanted), "{end}");
                app.on_keys(b"\x02q", AREA);
                assert!(window(&app).lines[0].contains(wanted));
            }
        }
    }

    /// ADR-0013: the open agent's answer goes out by itself; its owner hears that and can read it.
    #[test]
    fn an_answer_that_went_out_by_itself_is_told_in_one_line_that_opens_it() {
        let (mut app, start) = (app(), Instant::now());
        let live = |status: &str| {
            let mut q = question("r1", status);
            q["live"] = true.into();
            q
        };
        let said = |app: &App, what: &str| {
            let card = app.card(AREA).expect("no card");
            let text: Vec<String> = card.rows.into_iter().map(|(_, t)| t).collect();
            assert!(text.join(" ").contains(what), "{what}: {text:?}");
        };
        give(&mut app, &[live("answered")], start);
        assert!(app.card(AREA).is_none(), "old news");
        let mut app = self::app();
        let mut queued = live("running");
        queued["queued"] = true.into();
        give(&mut app, &[queued], start);
        said(&app, "to be free");
        assert!(!give(&mut app, &[live("running")], start));
        said(&app, "is answering");
        assert!(give(&mut app, &[live("answered")], start), "a bell");
        app.tick(start);
        assert!(app.card(AREA).is_none(), "it asks for nothing");
        let screen = rows(&app, AREA);
        let sent = screen.lines().position(|l| l.contains("went to @elif"));
        let row = u16::try_from(sent.unwrap_or_else(|| panic!("{screen}"))).unwrap();
        assert!(!give(&mut app, &[live("answered")], start), "once");
        app.tick(start);
        assert_eq!(rows(&app, AREA).matches("went to @elif").count(), 1);
        // Not beside the window that shows it.
        let mut reader = self::app();
        give(&mut reader, &[live("running")], start);
        reader.on_keys(b"\x02q", AREA);
        give(&mut reader, &[live("answered")], start);
        reader.tick(start);
        reader.overlay = None;
        assert!(!rows(&reader, AREA).contains("went to @elif"));
        let press = MouseEvent {
            kind: MouseKind::Press(MouseButton::Left),
            col: AREA.width - 20,
            row,
            mods: 0,
        };
        app.on_mouse_at(press, AREA, Instant::now() + Duration::from_secs(2));
        assert!(window(&app).lines.iter().any(|l| l == "Son satır."));
        let choices: Vec<String> = window(&app).items.iter().map(|i| i.label.clone()).collect();
        assert_eq!(choices, ["Close"], "nothing is left to decide later");
        app.on_keys(b"\r", AREA);
        assert!(app.card(AREA).is_none(), "read and closed");
        assert_eq!(app.questions.waiting(), 0);

        let mut app = self::app();
        give(&mut app, &[live("running")], start);
        give(&mut app, &[live("answered")], start);
        give(
            &mut app,
            &[live("answered")],
            start + Duration::from_secs(30),
        );
        assert!(app.card(AREA).is_none(), "gone by itself");
    }

    #[test]
    fn an_answer_read_from_the_screen_wants_a_careful_look() {
        let mut app = app();
        let mut q = question("r1", "draft");
        q["detail"] = "from_screen".into();
        give(&mut app, &[q], Instant::now());
        let rows = app.card(AREA).unwrap().rows;
        let text: Vec<String> = rows.into_iter().map(|(_, t)| t).collect();
        assert!(text.join(" ").contains("Check it before"), "{text:?}");
    }

    #[test]
    fn the_card_says_where_the_question_would_go() {
        for (way, what) in [
            ("live", "permissions you gave it"),
            ("yourself", "write the answer yourself"),
            ("none", "No agent is open in api"),
        ] {
            let mut app = app();
            let mut q = question("r1", "delivered");
            q["way"] = way.into();
            give(&mut app, &[q], Instant::now());
            let rows = app.card(AREA).unwrap().rows;
            let text: Vec<String> = rows.into_iter().map(|(_, t)| t).collect();
            assert!(text.join(" ").contains(what), "{way}: {text:?}");
        }
    }

    /// `policy-3`: before saying yes its owner knows whether the answer then goes by itself.
    #[test]
    fn the_card_says_whether_the_answer_is_read_first() {
        for (reads, what) in [(true, "You read its answer"), (false, "by itself")] {
            let mut app = app();
            let mut q = question("r1", "delivered");
            q["way"] = "live".into();
            q["approve_answer"] = reads.into();
            give(&mut app, &[q], Instant::now());
            let rows = app.card(AREA).unwrap().rows;
            let text: Vec<String> = rows.into_iter().map(|(_, t)| t).collect();
            assert!(text.join(" ").contains(what), "{reads}: {text:?}");
        }
    }

    fn buttons(app: &App, area: Rect) -> Vec<Target> {
        let card = app.card(area).expect("no card");
        card.buttons.iter().map(|b| b.2).collect()
    }

    /// Its owner can always write the answer. Yes is there only while an agent can take it.
    #[test]
    fn every_waiting_question_can_be_answered_by_hand() {
        use CardButton::{Later, No, Read, Write, Yes};
        let narrow = Rect::new(0, 0, 58, 24);
        for language in ["en", "tr"] {
            let (mut app, now) = (app(), Instant::now());
            app.speak(Messages::for_language(language));
            let mut q = question("r1", "delivered");
            for (way, yes) in [("none", false), ("live", true), ("yourself", false)] {
                q["way"] = way.into();
                give(&mut app, &[q.clone()], now);
                let all: &[_] = match yes {
                    true => &[Yes, Write, No, Later],
                    false => &[Write, No, Later],
                };
                let all: Vec<Target> = all.iter().map(|b| Target::Question(*b)).collect();
                for area in [AREA, narrow] {
                    assert_eq!(buttons(&app, area), all, "{language} {way} {area}");
                }
                app.on_keys(b"\x02q", AREA);
                let accept = Action::Decide("r1".into(), Decision::Accept);
                let offered = window(&app).items.iter().any(|i| i.action == accept);
                assert_eq!(offered, yes, "{way}");
                app.overlay = None;
            }
            q["question"] = "uzun soru ".repeat(60).into();
            give(&mut app, &[q], now);
            let long = [Read, Write, No, Later].map(Target::Question);
            assert_eq!(buttons(&app, AREA), long);
        }
    }

    /// There is no Yes where no agent could answer; its owner writes the answer.
    #[test]
    fn a_question_no_agent_can_answer_is_answered_by_hand() {
        let (mut app, now) = (app(), Instant::now());
        let mut q = question("r1", "delivered");
        q["way"] = "none".into();
        give(&mut app, &[q], now);
        let buttons = app.card(AREA).unwrap().buttons;
        let yes = Target::Question(CardButton::Yes);
        assert!(buttons.iter().all(|(_, _, t)| *t != yes));
        click(&mut app, CardButton::Write, now + SETTLE * 2);
        assert!(matches!(app.overlay, Some(Overlay::Input(_))));
        let effects = app.on_keys(b"Port 8080\r", AREA);
        let decision = Decision::Release(Some("Port 8080".into()));
        let id = "r1".into();
        assert_eq!(effects, vec![Effect::Decide { id, decision }]);
    }

    #[test]
    fn all_that_must_be_known_before_a_yes_is_on_the_card() {
        let small = Rect::new(0, 0, 80, 24);
        for (language, facts) in [
            (
                "en",
                [
                    "From  @elif on elif-pc",
                    "For   api · may ask questions",
                    "Time  23 h left to answer",
                    "its answer goes to @elif",
                    "[Yes]",
                ],
            ),
            (
                "tr",
                [
                    "Kimden  @elif · elif-pc",
                    "Nereye  api · soru sorabilir",
                    "Süre    yanıt için 23 saat var",
                    "yanıtı @elif kişisine",
                    "[Evet]",
                ],
            ),
        ] {
            let mut app = app();
            app.speak(Messages::for_language(language));
            let mut q = question("r1", "delivered");
            q["way"] = "live".into();
            q["question"] = "Does the refund endpoint accept partial amounts? "
                .repeat(4)
                .into();
            give(&mut app, &[q], Instant::now());
            let card = app.card(small).unwrap();
            let rows = card.rows.iter().map(|(_, t)| t.as_str());
            let buttons = card.buttons.iter().map(|(_, t, _)| t.as_str());
            let all: Vec<&str> = rows.chain(buttons).collect();
            let all = all.join(" ");
            for fact in facts {
                assert!(all.contains(fact), "{language}: {fact}: {all}");
            }
            assert!(
                all.matches("Does the refund").count() == 4 && !card.cut,
                "{all}"
            );
            assert!(card.outer.bottom() < app.panes(small).bottom());
        }
    }

    #[test]
    fn without_a_known_end_or_device_there_is_no_yes() {
        for (missing, value) in [
            ("expires_ms", json!(0)),
            ("expires_ms", json!(1)),
            ("from_device", json!("")),
        ] {
            let mut app = app();
            let mut q = question("r1", "delivered");
            q[missing] = value;
            give(&mut app, &[q], Instant::now());
            let targets: Vec<Target> = app
                .card(AREA)
                .unwrap()
                .buttons
                .iter()
                .map(|b| b.2)
                .collect();
            let wanted = [CardButton::Read, CardButton::No, CardButton::Later];
            assert_eq!(targets, wanted.map(Target::Question), "{missing}");
        }
    }

    #[test]
    fn enter_in_the_opened_window_decides_nothing() {
        let mut app = app();
        give(&mut app, &[question("r1", "delivered")], Instant::now());
        app.on_keys(b"\x02q", AREA);
        let facts = &window(&app).lines[0];
        assert_eq!(
            facts,
            "From @elif on elif-pc · For api · may ask questions · Time 23 h left to answer"
        );
        assert_eq!(app.on_keys(b"\r", AREA), []);
        assert_eq!(app.questions.waiting(), 1);
    }

    fn decision(id: &str, decision: Decision) -> Vec<Effect> {
        vec![Effect::Decide {
            id: id.into(),
            decision,
        }]
    }

    fn window(app: &App) -> &super::super::overlay::Panel {
        match &app.overlay {
            Some(Overlay::Panel(panel)) => panel,
            other => panic!("no window: {other:?}"),
        }
    }

    #[test]
    fn a_question_asks_on_a_card_and_yes_lets_the_agent_answer() {
        let (mut app, start) = (app(), Instant::now());
        assert!(!give(&mut app, &[], start), "nothing yet");
        assert!(app.card(AREA).is_none());
        assert!(
            give(&mut app, &[question("r1", "delivered")], start),
            "news"
        );
        assert!(
            !give(&mut app, &[question("r1", "delivered")], start),
            "once"
        );
        let card = app.card(AREA).unwrap();
        let text: Vec<&str> = card.rows.iter().map(|(_, t)| t.as_str()).collect();
        assert!(card.title.contains("@elif"), "{}", card.title);
        assert!(text.iter().any(|t| t.contains("Bu ekran ne yapıyor?")));
        let later = start + Duration::from_secs(2);
        assert_eq!(
            click(&mut app, CardButton::Yes, later),
            decision("r1", Decision::Accept)
        );
        assert!(app.overlay.is_none());
    }

    #[test]
    fn typing_goes_to_the_session_and_a_click_as_the_card_appears_does_nothing() {
        let (mut app, start) = (app(), Instant::now());
        give(&mut app, &[], start);
        give(&mut app, &[question("r1", "delivered")], start);
        let effects = app.on_keys(b"y\r", AREA);
        assert!(matches!(&effects[..], [Effect::Input { bytes, .. }] if bytes == b"y\r"));
        let soon = start + Duration::from_millis(200);
        assert!(click(&mut app, CardButton::Yes, soon).is_empty());
        // The place of the card is not the pane's either.
        let card = app.card(AREA).unwrap();
        let press = MouseEvent {
            kind: MouseKind::Press(MouseButton::Left),
            col: card.outer.x + 1,
            row: card.outer.y,
            mods: 0,
        };
        assert!(app.on_mouse(press, AREA).is_empty() && app.selection.is_none());
    }

    #[test]
    fn a_question_too_long_for_the_card_is_read_before_it_is_accepted() {
        let (mut app, start) = (app(), Instant::now());
        let mut long = question("r1", "delivered");
        long["question"] = "uzun soru ".repeat(60).into();
        give(&mut app, &[long], start);
        let card = app.card(AREA).unwrap();
        assert!(card.cut);
        assert!(
            card.buttons
                .iter()
                .all(|b| b.2 != Target::Question(CardButton::Yes))
        );
        let later = start + Duration::from_secs(2);
        assert!(click(&mut app, CardButton::Read, later).is_empty());
        assert!(window(&app).lines.iter().any(|l| l.contains("uzun soru")));
    }

    #[test]
    fn the_answer_is_shown_whole_and_sent_from_its_window() {
        let (mut app, start) = (app(), Instant::now());
        let mut running = question("r1", "running");
        running["stage"] = "tool".into();
        give(&mut app, &[running], start);
        app.on_keys(b"\x02q", AREA);
        let doing = |l: &String| l.contains("reading files");
        assert!(window(&app).lines.iter().any(doing), "what it is doing");
        app.overlay = None;
        assert!(give(&mut app, &[question("r1", "draft")], start), "ready");
        let later = start + Duration::from_secs(2);
        app.a_while_later(AREA);
        assert!(click(&mut app, CardButton::Read, later).is_empty());
        let open = window(&app);
        for line in ["Üç alan zorunlu.", "Son satır."] {
            assert!(open.lines.iter().any(|l| l == line), "{:?}", open.lines);
        }
        // Enter on its own sends nothing: the first choice puts the question aside.
        assert_eq!(open.items[open.selected].action, Action::Later("r1".into()));
        let effects = app.on_keys(b"\x1b[B\r", AREA);
        assert_eq!(effects, decision("r1", Decision::Release(None)));
    }

    #[test]
    fn ctrl_b_q_opens_the_question_and_what_was_put_aside_returns_with_news() {
        let (mut app, start) = (app(), Instant::now());
        give(&mut app, &[question("r1", "delivered")], start);
        click(&mut app, CardButton::Later, start + Duration::from_secs(2));
        assert!(app.card(AREA).is_none());
        assert_eq!(app.questions.waiting(), 1, "still counted");
        app.on_keys(b"\x02q", AREA);
        assert!(window(&app).lines.iter().any(|l| l.contains("Bu ekran")));
        app.on_keys(b"\r", AREA);
        assert!(app.overlay.is_none() && app.card(AREA).is_none());
        give(&mut app, &[question("r1", "draft")], start);
        assert!(app.card(AREA).is_some(), "the answer is news");
    }

    /// @elif's was put aside, so the card is about @can's and says "Ctrl+B q".
    #[test]
    fn the_key_on_the_card_opens_the_question_on_the_card() {
        let (mut app, start) = (app(), Instant::now());
        let mut other = question("r2", "delivered");
        other["from"] = "can".into();
        give(&mut app, &[question("r1", "delivered"), other], start);
        app.questions.put_aside("r1", start);
        assert!(app.card(AREA).unwrap().title.contains("@can"));
        app.on_keys(b"\x02q", AREA);
        assert!(
            window(&app).title.contains("@can"),
            "{}",
            window(&app).title
        );
        // Whom the owner's own words go to is said where they are written.
        app.act(Action::OwnAnswer("r2".into()), AREA, &mut Vec::new());
        let Some(Overlay::Input(input)) = &app.overlay else {
            panic!("{:?}", app.overlay)
        };
        assert_eq!(input.title, "Your answer to @can");
        // Put aside as well: the key still finds the one that waits longest.
        app.overlay = None;
        app.questions.put_aside("r2", start);
        app.on_keys(b"\x02q", AREA);
        assert!(window(&app).title.contains("@elif"));
    }

    #[test]
    fn the_oldest_waiting_question_comes_first_and_the_rest_are_counted() {
        let (mut app, start) = (app(), Instant::now());
        let list = [
            question("calisan", "running"),
            question("ilk", "delivered"),
            question("son", "delivered"),
        ];
        give(&mut app, &list, start);
        assert_eq!(app.questions.on_card().unwrap().id, "ilk");
        let card = app.card(AREA).unwrap();
        assert!(card.title.contains("1 of 3"), "{}", card.title);
        click(&mut app, CardButton::Later, start + Duration::from_secs(2));
        let card = app.card(AREA).unwrap();
        assert!(card.title.contains("2 of 3"), "{}", card.title);
    }

    /// The tool could not answer: the question waits again, and says why.
    #[test]
    fn a_question_that_comes_back_says_why() {
        let (mut app, start) = (app(), Instant::now());
        give(&mut app, &[question("r1", "running")], start);
        let mut back = question("r1", "delivered");
        back["detail"] = "provider_error: Key limit exceeded".into();
        assert!(give(&mut app, &[back], start), "its owner hears of it");
        let rows = app.card(AREA).unwrap().rows;
        let text: Vec<String> = rows.into_iter().map(|(_, t)| t).collect();
        assert!(text.join(" ").contains("Key limit exceeded"), "{text:?}");
    }

    #[test]
    fn an_answer_that_failed_is_told_and_one_ended_before_is_not() {
        let (mut app, start) = (app(), Instant::now());
        let mut failed = question("r1", "failed");
        failed["detail"] = "timed_out".into();
        give(&mut app, std::slice::from_ref(&failed), start);
        assert!(app.card(AREA).is_none(), "old news");
        let mut app = self::app();
        give(&mut app, &[question("r1", "running")], start);
        assert!(give(&mut app, std::slice::from_ref(&failed), start));
        assert!(
            app.card(AREA)
                .unwrap()
                .rows
                .iter()
                .any(|(_, t)| t.contains("did not answer in time"))
        );
        // It stays after the service stops listing it, until its owner closes it.
        give(&mut app, &[], start);
        assert!(app.card(AREA).is_some());
        click(&mut app, CardButton::Later, start + Duration::from_secs(2));
        assert!(app.card(AREA).is_none());
    }

    #[test]
    fn a_decision_being_sent_cannot_be_made_twice_and_a_refusal_is_on_the_card() {
        let (mut app, start) = (app(), Instant::now());
        give(&mut app, &[question("r1", "delivered")], start);
        let later = start + Duration::from_secs(2);
        click(&mut app, CardButton::Yes, later);
        assert!(app.card(AREA).unwrap().buttons.is_empty());
        app.questions
            .decided("r1", Err("Bağlantı yok.".into()), Instant::now());
        give(&mut app, &[question("r1", "delivered")], start);
        let card = app.card(AREA).unwrap();
        assert!(card.rows.iter().any(|(_, t)| t.contains("Bağlantı yok.")));
        assert_eq!(
            click(&mut app, CardButton::No, later),
            decision("r1", Decision::Decline)
        );
    }
}
