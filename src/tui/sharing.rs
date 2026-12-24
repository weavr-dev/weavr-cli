//! Sharing from the interface (`policy-2` P-5): the window behind "Share…", and what teammates
//! share. The window starts at the narrowest choice and says what each wider one means before
//! anything is saved; the service and the relay decide (WR-ARC-02).

use weavr_types::{ApprovalMode, Capability, Scope};

use super::app::{App, Effect};
use super::form::{Does, Form, Row, Said};
use super::overlay::{Action, Item, Overlay, Page};
use crate::access::{APPROVALS, approval_means, approves, consequences};
use crate::commands::printable;
use crate::ipc::{Request, ShareWhat};
use crate::team::{Overview, TeamShare};
use weavr_client::Held;

/// Offered lengths in seconds, the first one chosen; the last has no end.
const LENGTHS: &[(Option<i64>, &str)] = &[
    (Some(3600), "tui.share.hour"),
    (Some(4 * 3600), "tui.share.hours"),
    (Some(86_400), "tui.share.day"),
    (Some(7 * 86_400), "tui.share.week"),
    (None, "tui.share.no_end"),
];

/// More people than this, everyone included, are also offered in a list.
const FEW: usize = 6;

/// What the open share window has chosen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShareForm {
    /// What can be shared from where the menu was, narrowest first, with its name.
    places: Vec<(ShareWhat, String)>,
    place: usize,
    /// A teammate's login, or `None` for everyone, and the id of the team that is on. Set
    /// once the window shows somebody, and changed only by the person: nobody takes the
    /// place of one who left.
    who: Option<(String, Option<String>)>,
    length: usize,
    /// They may ask the agent, not only see the session.
    asks: bool,
    /// What the owner approves then: an index of [`APPROVALS`].
    approval: usize,
    /// What was asked for and is not answered yet, as the notice names it.
    busy: Option<String>,
    pub error: Option<String>,
}

/// One choice in the share window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Choice {
    Place(usize),
    Who(Option<String>),
    Length(usize),
    Asks,
    Approval(usize),
}

impl ShareForm {
    pub fn new(places: Vec<(ShareWhat, String)>) -> ShareForm {
        ShareForm {
            places,
            place: 0,
            who: None,
            length: 0,
            asks: true,
            approval: 1,
            busy: None,
            error: None,
        }
    }

    fn choose(&mut self, choice: Choice, team: Option<String>) {
        self.error = None;
        match choice {
            Choice::Place(i) => self.place = i,
            Choice::Who(who) => self.who = team.map(|team| (team, who)),
            Choice::Length(i) => self.length = i,
            Choice::Asks => self.asks = !self.asks,
            Choice::Approval(i) => self.approval = i,
        }
    }

    /// Who may not ask gives nothing to approve.
    fn mode(&self) -> ApprovalMode {
        match self.asks {
            true => APPROVALS[self.approval].1,
            false => ApprovalMode::Manual,
        }
    }
}

impl App {
    /// The team's id and name, and who can be shared with: each teammate, then everyone.
    fn share_with(&self) -> Option<(&str, &str, Vec<Option<String>>)> {
        let Some(Overview::Team {
            id, name, members, ..
        }) = &self.team.overview
        else {
            return None;
        };
        let me = self.team.account.as_ref().map(|(login, _)| login.as_str());
        let others = members.iter().map(|(login, _)| login);
        let others = others.filter(|l| !me.is_some_and(|me| me.eq_ignore_ascii_case(l)));
        let people = others.cloned().map(Some).chain([None]).collect();
        Some((id, name, people))
    }

    fn who_label(&self, who: Option<&str>, team: &str) -> String {
        match who {
            Some(login) => format!("@{login}"),
            None => self.texts.fmt("grant.everyone", &[("team", team)]),
        }
    }

    /// Who the window says it is shared with, or nobody: the one who was chosen is no longer
    /// on the team, or the team is another one.
    fn chosen_who(
        form: &ShareForm,
        team: &str,
        people: &[Option<String>],
    ) -> Option<Option<String>> {
        let (on, who) = form.who.as_ref()?;
        (on == team && people.contains(who)).then(|| who.clone())
    }

    /// Keeps the first teammate as the choice as soon as the window shows one.
    pub(super) fn keep_who(&mut self) {
        let first = self.share_with().and_then(|(team, _, people)| {
            let first = people.into_iter().next()?;
            Some((team.to_owned(), first))
        });
        if let Some(form) = self.share.as_mut().filter(|f| f.who.is_none()) {
            form.who = first;
        }
    }

    pub(super) fn open_share(
        &mut self,
        places: Vec<(ShareWhat, String)>,
        effects: &mut Vec<Effect>,
    ) {
        // Sharing needs an account; the team window is the way to one.
        if self.team.account.is_none() || self.team.lost() {
            self.open_page(Page::Team, effects);
            // The window then says why it is there, and leads back once there is a team.
            self.team.to_share = Some(places);
            return self.refresh_page();
        }
        self.share = Some(ShareForm::new(places));
        self.open_page(Page::Share, effects);
    }

    pub(super) fn share_choose(&mut self, choice: Choice, effects: &mut Vec<Effect>) {
        let team = self.share_with().map(|(id, ..)| id.to_owned());
        if let Some(form) = &mut self.share {
            form.choose(choice, team);
        }
        // From the list of people: on to the row after them.
        if self.overlay.is_none() && self.share.is_some() && self.share_list {
            self.share_list = false;
            self.open_page(Page::Share, effects);
            if let Some(Overlay::Form(window)) = &mut self.overlay {
                window.selected = 2;
            }
        }
    }

    /// Asks the service for the grant as it stands in the window.
    pub(super) fn share_now(&mut self, effects: &mut Vec<Effect>) {
        let Some((team, name, people)) = self.share_with() else {
            return;
        };
        let team = team.to_owned();
        let Some(form) = self.share.as_ref().filter(|f| f.busy.is_none()) else {
            return;
        };
        let Some(who) = Self::chosen_who(form, &team, &people) else {
            return;
        };
        let (what, place) = form.places[form.place].clone();
        let mut capabilities = vec![Capability::Discover, Capability::Status];
        if form.asks {
            capabilities.push(Capability::Ask);
        }
        let about = format!("{place} ({})", self.who_label(who.as_deref(), name));
        let request = Request::Grant {
            grantee: who,
            what,
            capabilities,
            duration_secs: LENGTHS[form.length].0,
            mode: form.mode(),
            team: Some(team),
        };
        if let Some(form) = &mut self.share {
            form.busy = Some(about.clone());
            form.error = None;
        }
        effects.push(Effect::Share {
            request: Box::new(request),
            about,
        });
    }

    /// What came of it: the window closes, or says why not and keeps the choices. A window
    /// that was opened since then waits for its own reply.
    pub fn shared(&mut self, about: &str, result: Result<(), String>) {
        let asked = |f: &&mut ShareForm| f.busy.as_deref() == Some(about);
        let form = self.share.as_mut().filter(asked);
        let its_own = form.is_some();
        if let Some(form) = form {
            form.busy = None;
            form.error = result.as_ref().err().cloned();
        }
        match result {
            Ok(()) => {
                if its_own {
                    self.share = None;
                    if self.on_share_page() {
                        self.overlay = None;
                    }
                }
                let said = self.texts.fmt("tui.share.done", &[("about", about)]);
                self.notice = Some(super::app::Notice::Text(said));
            }
            Err(reason) => {
                if !its_own || !self.on_share_page() {
                    self.notice = Some(super::app::Notice::Text(reason));
                }
            }
        }
    }

    /// An agent was opened or closed: the window says whether one is there.
    pub fn refresh_share(&mut self) {
        if matches!(self.page(), Some((Page::Share, _))) {
            self.refresh_page();
        }
    }

    /// The window that shares: its values, and what the other side then can and cannot do.
    pub(super) fn share_form(&self) -> Form {
        let texts = &self.texts;
        let button =
            |key: &str, action| Row::new(texts.get(key), String::new(), Does::Button(action));
        let place = self.share.as_ref().map(|f| f.places[f.place].1.clone());
        let place = place.unwrap_or_default();
        let window = |rows: Vec<Row>, said: Vec<Said>| Form {
            page: Page::Share,
            title: texts.fmt("tui.share.title", &[("name", &place)]),
            rows,
            selected: 0,
            said,
            careful: true,
            error: self.share.as_ref().and_then(|f| f.error.clone()),
            scroll: 0,
        };
        let plain = |text: String| Said { text, wide: false };
        let (Some(form), Some((id, team, people))) = (&self.share, self.share_with()) else {
            let key = match &self.team.overview {
                Some(Overview::Choose { .. }) => "tui.team.choose",
                Some(_) => "tui.team.none",
                None => "tui.team.loading",
            };
            let why = self.team.error.clone().unwrap_or_else(|| texts.get(key));
            let rows = vec![
                button("tui.share.to_team", Action::OpenPage(Page::Team)),
                button("tui.button.cancel", Action::Dismiss),
            ];
            return window(rows, vec![plain(why)]);
        };

        // Nothing goes around: the widest choice is not one step before the narrowest.
        let turn = |at: usize, count: usize, choice: &dyn Fn(usize) -> Choice| {
            let to = |i: usize| (i < count).then(|| Action::Choose(choice(i)));
            Does::Turn(at.checked_sub(1).and_then(to), to(at + 1))
        };
        let either = |second: bool, choice: Choice| {
            let to = |there: bool| there.then(|| Action::Choose(choice.clone()));
            Does::Turn(to(second), to(!second))
        };
        let chosen = Self::chosen_who(form, id, &people);
        let login = match &chosen {
            Some(who) => self.who_label(who.as_deref(), team),
            None => texts.get("tui.share.nobody"),
        };
        let row = |key: &str, value: String, does| Row::new(texts.get(key), value, does);
        let what = turn(form.place, form.places.len(), &Choice::Place);
        let to = |i: usize| Choice::Who(people[i].clone());
        let at = people.iter().position(|p| Some(p) == chosen.as_ref());
        let others = match at {
            Some(at) => turn(at, people.len(), &to),
            None => Does::Turn(None, Some(Action::Choose(to(0)))),
        };
        let mut with = row("tui.share.who", login.clone(), others);
        if people.len() > FEW {
            with.list = Some(Action::OpenPage(Page::ShareWho));
        }
        let length = texts.get(LENGTHS[form.length].1);
        let lengths = turn(form.length, LENGTHS.len(), &Choice::Length);
        let may = texts.get(match form.asks {
            true => "tui.share.may_ask",
            false => "tui.share.may_see",
        });
        let mut rows = vec![
            row("tui.share.what", place.clone(), what),
            with,
            row("tui.share.length", length.clone(), lengths),
            row("tui.share.may", may, either(form.asks, Choice::Asks)),
        ];
        let mode = form.mode();
        if form.asks {
            let does = turn(form.approval, APPROVALS.len(), &Choice::Approval);
            rows.push(row("tui.share.approve", approves(texts, mode), does));
        }
        rows.push(button("tui.button.cancel", Action::Dismiss));
        let Some(who) = chosen else {
            let text = texts.get("tui.share.gone");
            return window(rows, vec![Said { text, wide: true }]);
        };
        rows.push(button(
            match form.busy.is_some() {
                true => "tui.share.busy",
                false => "tui.share.now",
            },
            Action::ShareNow,
        ));

        let named = [
            ("who", login.as_str()),
            ("name", &place),
            ("length", &length),
        ];
        let what = &form.places[form.place].0;
        let say = |key: &str| {
            let text = texts.fmt(key, &named);
            // "everyone on Atlas" begins a sentence here.
            let mut rest = text.chars();
            let first = rest.next().into_iter().flat_map(char::to_uppercase);
            plain(first.chain(rest.clone()).collect())
        };
        let part = |key: &str| plain(format!("  {}", texts.fmt(key, &named)));
        let mut said = vec![
            say("tui.share.can"),
            part(match what {
                ShareWhat::Session(_) => "tui.share.can_see",
                _ => "tui.share.can_see_all",
            }),
        ];
        if form.asks {
            said.push(part("tui.share.can_ask"));
            // Nobody looks at a question first: that is said like every wide choice.
            let wide = matches!(mode, ApprovalMode::AutoIntake | ApprovalMode::Auto);
            let text = approval_means(texts, mode);
            said.push(Said { text, wide });
        }
        said.extend([say("tui.share.cannot"), part("tui.share.cannot_watch")]);
        if !form.asks {
            said.push(part("tui.share.cannot_ask"));
        }
        let endless = LENGTHS[form.length].0.is_none();
        if !endless {
            said.push(say("tui.share.ends"));
        }
        let wide = consequences(texts, who.is_none(), what, endless);
        said.extend(wide.into_iter().map(|text| Said { text, wide: true }));
        if let (true, ShareWhat::Session(id)) = (form.asks, what)
            && self.agents.none_in(id)
        {
            let text = texts.fmt("tui.share.no_agent", &named);
            said.push(Said { text, wide: true });
        }
        window(rows, said)
    }

    /// Everybody it can be shared with, when they are many; choosing goes back to the window.
    pub(super) fn share_people(&self) -> Vec<Item> {
        let (Some(form), Some((id, team, people))) = (&self.share, self.share_with()) else {
            return Vec::new();
        };
        let chosen = Self::chosen_who(form, id, &people);
        let item = |who: &Option<String>| {
            let label = self.who_label(who.as_deref(), team);
            Item::new(label, Action::Choose(Choice::Who(who.clone())))
                .marked(Some(who) == chosen.as_ref())
        };
        people.iter().map(item).collect()
    }

    /// With whom a grant is, and what it is for.
    pub(super) fn grant_words(&self, g: &Held) -> (String, String) {
        let login = g.grantee.as_deref().map(printable);
        let who = self.who_label(login.as_deref(), &printable(&g.team));
        let name = printable(&g.session_alias);
        let place = match g.scope() {
            Some(Scope::Workspace(_)) => self.texts.fmt("grant.workspace", &[("name", &name)]),
            Some(Scope::Device) => self.texts.get("grant.device"),
            _ => name,
        };
        (who, place)
    }

    /// A teammate's shared session in the left column and in the full list.
    pub fn team_share_label(share: &TeamShare) -> String {
        let sign = match share.state.as_str() {
            "busy" => "… ",
            "blocked" => "! ",
            "offline" => "○ ",
            "no_agent" => "– ",
            _ => "● ",
        };
        format!("{sign}@{}/{}", share.owner, share.alias)
    }

    /// Everything shared in the team: what others share with this person, then the own shares.
    pub(super) fn team_shares_lines(&self) -> Vec<String> {
        let mut lines = Vec::new();
        let mine = self.shares.all();
        if !mine.is_empty() {
            lines.push(self.texts.get("tui.shares.mine"));
        }
        for g in mine {
            let (who, place) = self.grant_words(g);
            lines.push(format!("  {place} → {who}"));
        }
        if !lines.is_empty() {
            lines.push(String::new());
        }
        lines.push(self.texts.get(if self.team_shares.is_empty() {
            "team.sessions_none"
        } else {
            "tui.shares.ask"
        }));
        lines
    }

    pub(super) fn team_shares_items(&self) -> Vec<Item> {
        let shares = self.team_shares.iter().map(|s| {
            let state = self.texts.get(&format!("session_state.{}", s.state));
            let label = format!("{} · {state} · {}", Self::team_share_label(s), s.device);
            Item::new(label, Action::AskTeammate(s.clone()))
        });
        let asked = self.item("tui.page.asked", Action::OpenPage(Page::Asked));
        let close = self.item("tui.menu.close", Action::Dismiss);
        shares.chain([asked.apart(), close]).collect()
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::panic)]
    use ratatui::layout::Rect;
    use weavr_types::Layout;

    use super::*;

    const AREA: Rect = Rect {
        x: 0,
        y: 0,
        width: 100,
        height: 30,
    };

    fn app() -> App {
        let mut app = App::new("C:/proje".into(), Layout::new(None), Vec::new());
        app.team.account = Some(("deniz".into(), "https://ornek.test".into()));
        let member = |login: &str| (login.to_owned(), "member".to_owned());
        app.team.overview = Some(Overview::Team {
            id: "team_1".into(),
            name: "Ödeme".into(),
            invites: true,
            members: vec![member("Deniz"), member("elif"), member("can")],
            others: Vec::new(),
        });
        app
    }

    fn places() -> Vec<(ShareWhat, String)> {
        vec![
            (ShareWhat::Session("ses_1".into()), "api".into()),
            (
                ShareWhat::Workspace("C:/proje".into()),
                "workspace proje".into(),
            ),
            (ShareWhat::Device, "everything on this computer".into()),
        ]
    }

    /// What is said under the rows, and the rows as `label: value`.
    fn window(app: &App) -> (Vec<String>, Vec<String>) {
        let Some(Overlay::Form(form)) = &app.overlay else {
            panic!("no window")
        };
        let rows = form
            .rows
            .iter()
            .map(|r| format!("{}: {}", r.label, r.value));
        (
            form.said.iter().map(|s| s.text.clone()).collect(),
            rows.collect(),
        )
    }

    fn many(app: &mut App) {
        if let Some(Overview::Team { members, .. }) = &mut app.team.overview {
            members.extend((0..6).map(|i| (format!("kisi{i}"), "member".to_owned())));
        }
    }

    fn grantee(effects: &[Effect]) -> Option<String> {
        let [Effect::Share { request, .. }] = effects else {
            panic!("{effects:?}")
        };
        let Request::Grant { grantee, .. } = &**request else {
            panic!("not a grant")
        };
        grantee.clone()
    }

    fn act(app: &mut App, action: Action) -> Vec<Effect> {
        let mut effects = Vec::new();
        app.run(action, AREA, &mut effects);
        effects
    }

    #[test]
    fn sharing_starts_narrow_and_says_what_each_wider_choice_means() {
        let mut app = app();
        act(&mut app, Action::OpenShare(places()));
        let (lines, items) = window(&app);
        for row in [
            "What: api",
            "With: @elif",
            "For: 1 hour",
            "May: see it and ask its agent",
            "You approve: each question",
        ] {
            assert!(items.contains(&row.to_owned()), "{row}: {items:?}");
        }
        let all = lines.join("\n");
        assert!(!all.contains("later") && !all.contains("No end"), "{all}");

        for said in [
            "@elif will be able to",
            "  see that api exists, and whether its agent is busy",
            "@elif will not be able to",
            "  watch a terminal or type into it",
            "It ends by itself in 1 hour.",
        ] {
            assert!(lines.contains(&said.to_owned()), "{said}: {all}");
        }
        act(&mut app, Action::Choose(Choice::Who(None)));
        act(&mut app, Action::Choose(Choice::Place(1)));
        act(&mut app, Action::Choose(Choice::Length(4)));
        act(&mut app, Action::Choose(Choice::Approval(3)));
        let (lines, items) = window(&app);
        let all = lines.join("\n");
        for said in [
            "ones you open later",
            "joins the team later",
            "No end",
            "without asking you",
        ] {
            assert!(all.contains(said), "{said}: {all}");
        }
        assert!(items.contains(&"With: everyone on Ödeme".to_owned()));

        let effects = act(&mut app, Action::ShareNow);
        let [Effect::Share { request, about }] = &effects[..] else {
            panic!("{effects:?}")
        };
        assert_eq!(
            **request,
            Request::Grant {
                grantee: None,
                what: ShareWhat::Workspace("C:/proje".into()),
                capabilities: vec![Capability::Discover, Capability::Status, Capability::Ask],
                duration_secs: None,
                mode: ApprovalMode::Auto,
                team: Some("team_1".into()),
            }
        );
        assert!(
            act(&mut app, Action::ShareNow).is_empty(),
            "a second click does not share twice"
        );
        app.shared(about, Err("The server is away.".into()));
        app.refresh_page();
        let Some(Overlay::Form(form)) = &app.overlay else {
            panic!("no window")
        };
        assert_eq!(form.error.as_deref(), Some("The server is away."));
        assert!(
            window(&app)
                .1
                .contains(&"With: everyone on Ödeme".to_owned())
        );
        assert_eq!(
            act(&mut app, Action::ShareNow).len(),
            1,
            "it can be tried again"
        );
        app.shared(about, Ok(()));
        assert!(app.overlay.is_none());
    }

    /// Allowed all the same: an agent may be opened there later.
    #[test]
    fn sharing_a_plain_shell_to_ask_its_agent_says_that_there_is_none() {
        let mut app = app();
        act(&mut app, Action::OpenShare(places()));
        let warns = |app: &App| {
            let Some(Overlay::Form(form)) = &app.overlay else {
                panic!("no window")
            };
            let said = form.said.iter();
            said.filter(|s| s.wide && s.text.contains("No agent is open in api"))
                .count()
        };
        assert_eq!(warns(&app), 0, "nothing was heard of the agents yet");
        app.agents_seen(Vec::new(), std::time::Instant::now());
        app.refresh_share();
        assert_eq!(warns(&app), 1);
        // Not about those who may only see it, nor about a wider choice.
        act(&mut app, Action::Choose(Choice::Asks));
        assert_eq!(warns(&app), 0);
        act(&mut app, Action::Choose(Choice::Asks));
        act(&mut app, Action::Choose(Choice::Place(1)));
        assert_eq!(warns(&app), 0);
        act(&mut app, Action::Choose(Choice::Place(0)));

        let sample = super::super::watch::Sample {
            session: "ses_1".into(),
            workspace: "c:/proje".into(),
            folder: "C:/proje".into(),
            alias: "api".into(),
            agent: "Claude Code".into(),
            stage: None,
            background: None,
        };
        // Its screen does not tell yet what it does; it is open all the same.
        app.agents_seen(vec![sample], std::time::Instant::now());
        app.refresh_share();
        assert_eq!(warns(&app), 0);
        assert!(!act(&mut app, Action::ShareNow).is_empty());
    }

    #[test]
    fn it_is_changed_and_saved_in_one_window_with_the_keyboard() {
        let mut app = app();
        act(&mut app, Action::OpenShare(places()));
        app.a_while_later(AREA);
        // Enter goes through the rows and never shares by itself.
        let mut effects = Vec::new();
        for _ in 0..10 {
            effects.extend(app.on_keys(b"\r", AREA));
        }
        let shares = |e: &Effect| matches!(e, Effect::Share { .. });
        assert!(!effects.iter().any(shares), "{effects:?}");
        assert!(app.overlay.is_none(), "it ends on [Cancel]");

        act(&mut app, Action::OpenShare(places()));
        app.a_while_later(AREA);
        app.on_keys(b"\x1b[B\x1b[C\x1b[B\x1b[C\x1b[C", AREA);
        let (lines, rows) = window(&app);
        assert!(rows.contains(&"With: @can".to_owned()), "{rows:?}");
        assert!(rows.contains(&"For: 1 day".to_owned()), "{rows:?}");
        assert!(lines.contains(&"@can will be able to".to_owned()));
        assert!(lines.contains(&"It ends by itself in 1 day.".to_owned()));
        // Only seeing: the row about questions is gone, and so is what it said.
        app.on_keys(b"\x1b[B\x1b[D", AREA);
        let (lines, rows) = window(&app);
        assert!(
            !rows.iter().any(|r| r.starts_with("You approve")),
            "{rows:?}"
        );
        assert!(lines.contains(&"  ask an agent".to_owned()), "{lines:?}");
        let effects = app.on_keys(b"\x1b[B\x1b[C\r", AREA);
        assert!(matches!(effects[..], [Effect::Share { .. }]), "{effects:?}");
    }

    #[test]
    fn the_widest_choice_is_not_beside_the_narrowest() {
        let mut app = app();
        act(&mut app, Action::OpenShare(places()));
        app.a_while_later(AREA);
        app.on_keys(b"\x1b[D\x1b[B\x1b[D\x1b[B\x1b[D", AREA);
        let rows = window(&app).1;
        for row in ["What: api", "With: @elif", "For: 1 hour"] {
            assert!(rows.contains(&row.to_owned()), "{row}: {rows:?}");
        }
    }

    #[test]
    fn many_people_are_offered_in_a_list() {
        let mut app = app();
        many(&mut app);
        act(&mut app, Action::OpenShare(places()));
        app.a_while_later(AREA);
        app.on_keys(b"\r\r", AREA);
        let Some(Overlay::Panel(list)) = &app.overlay else {
            panic!("no list")
        };
        assert_eq!(list.page, Some(Page::ShareWho));
        assert_eq!(list.items[0].label, "@elif");
        assert!(list.items.iter().any(|i| i.label == "everyone on Ödeme"));
        app.on_keys(b"\x1b[B\r", AREA);
        assert!(window(&app).1.contains(&"With: @can".to_owned()));
        let Some(Overlay::Form(form)) = &app.overlay else {
            panic!("no window")
        };
        assert_eq!(form.rows[form.selected].label, "For");
    }

    #[test]
    fn the_owner_chooses_at_which_step_they_are_asked() {
        let mut app = app();
        act(&mut app, Action::OpenShare(places()));
        for (at, value, said, wide) in [
            (0, "each question and each answer", "asked twice", false),
            (1, "each question", "goes back by itself", false),
            (2, "each answer", "can lead it to use a tool", true),
            (3, "nothing", "before you have seen them", true),
        ] {
            act(&mut app, Action::Choose(Choice::Approval(at)));
            assert!(
                window(&app).1.contains(&format!("You approve: {value}")),
                "{value}"
            );
            let Some(Overlay::Form(form)) = &app.overlay else {
                panic!("no window")
            };
            let mut lines = form.said.iter();
            assert!(
                lines.any(|s| s.text.contains(said) && s.wide == wide),
                "{value}: {:?}",
                form.said
            );
        }
    }

    #[test]
    fn seeing_only_never_carries_an_open_step_along() {
        let mut app = app();
        act(&mut app, Action::OpenShare(places()));
        act(&mut app, Action::Choose(Choice::Approval(3)));
        act(&mut app, Action::Choose(Choice::Asks));
        let (lines, items) = window(&app);
        assert!(!items.iter().any(|i| i.starts_with("You approve")));
        assert!(!lines.join(" ").contains("without asking you"));
        let effects = act(&mut app, Action::ShareNow);
        let [Effect::Share { request, .. }] = &effects[..] else {
            panic!("{effects:?}")
        };
        let Request::Grant {
            mode, capabilities, ..
        } = &**request
        else {
            panic!("not a grant")
        };
        assert_eq!(*mode, ApprovalMode::Manual);
        assert!(!capabilities.contains(&Capability::Ask));
    }

    #[test]
    fn a_late_reply_does_not_reach_the_window_opened_since() {
        for late in [Ok(()), Err("Refused.".to_owned())] {
            let mut app = app();
            act(&mut app, Action::OpenShare(places()));
            let first = act(&mut app, Action::ShareNow);
            let [Effect::Share { about, .. }] = &first[..] else {
                panic!("{first:?}")
            };
            app.overlay = None;
            act(&mut app, Action::OpenShare(places()));
            act(&mut app, Action::Choose(Choice::Who(Some("can".into()))));
            assert_eq!(act(&mut app, Action::ShareNow).len(), 1);

            app.shared(about, late);
            // Its own reply is still to come.
            let form = app.share.as_ref().unwrap();
            assert_eq!(form.error, None);
            assert!(matches!(&app.overlay, Some(Overlay::Form(_))));
            assert!(app.notice.is_some(), "what came of the first is said");
            assert!(act(&mut app, Action::ShareNow).is_empty(), "once is enough");
        }
    }

    #[test]
    fn nobody_takes_the_place_of_a_teammate_who_left() {
        let mut app = app();
        act(&mut app, Action::OpenShare(places()));
        act(&mut app, Action::Choose(Choice::Who(Some("can".into()))));
        if let Some(Overview::Team { members, .. }) = &mut app.team.overview {
            members.retain(|(l, _)| l != "can");
        }
        // Also when the window was not drawn again yet.
        assert!(act(&mut app, Action::ShareNow).is_empty());
        app.refresh_page();
        let (lines, rows) = window(&app);
        assert!(rows.contains(&"With: nobody".to_owned()), "{rows:?}");
        assert!(!rows.iter().any(|r| r.contains("Share")), "{rows:?}");
        assert!(lines[0].contains("Choose who to share with"), "{lines:?}");
        assert!(!lines.join(" ").contains("@elif"), "{lines:?}");

        // The next choice counts again.
        app.a_while_later(AREA);
        app.on_keys(b"\x1b[B\x1b[C", AREA);
        assert!(window(&app).1.contains(&"With: @elif".to_owned()));
        assert_eq!(
            grantee(&act(&mut app, Action::ShareNow)),
            Some("elif".into())
        );
    }

    #[test]
    fn who_the_window_shows_first_stays_when_somebody_joins() {
        let mut app = app();
        act(&mut app, Action::OpenShare(places()));
        assert!(window(&app).1.contains(&"With: @elif".to_owned()));
        if let Some(Overview::Team { members, .. }) = &mut app.team.overview {
            members.insert(0, ("arda".into(), "member".into()));
        }
        app.refresh_page();
        assert!(window(&app).1.contains(&"With: @elif".to_owned()));
        assert_eq!(
            grantee(&act(&mut app, Action::ShareNow)),
            Some("elif".into())
        );
    }

    /// The members may arrive after the window is open.
    #[test]
    fn who_is_shown_once_the_team_is_known_stays_too() {
        let mut app = app();
        let team = app.team.overview.take();
        act(&mut app, Action::OpenShare(places()));
        app.team.overview = team;
        app.refresh_page();
        assert!(window(&app).1.contains(&"With: @elif".to_owned()));
        if let Some(Overview::Team { members, .. }) = &mut app.team.overview {
            members.insert(0, ("arda".into(), "member".into()));
        }
        assert_eq!(
            grantee(&act(&mut app, Action::ShareNow)),
            Some("elif".into())
        );
    }

    #[test]
    fn everyone_is_everyone_on_the_team_that_was_chosen() {
        let mut app = app();
        act(&mut app, Action::OpenShare(places()));
        act(&mut app, Action::Choose(Choice::Who(None)));
        if let Some(Overview::Team { id, name, .. }) = &mut app.team.overview {
            *id = "team_2".into();
            *name = "Kargo".into();
        }
        assert!(act(&mut app, Action::ShareNow).is_empty());
        app.refresh_page();
        assert!(window(&app).1.contains(&"With: nobody".to_owned()));
    }

    #[test]
    fn without_an_account_sharing_leads_to_the_team_window_and_back() {
        let mut app = app();
        app.team.account = None;
        let team = app.team.overview.take();
        act(&mut app, Action::OpenShare(places()));
        let first = |app: &App| {
            let Some(Overlay::Panel(p)) = &app.overlay else {
                panic!("no window")
            };
            assert_eq!(p.page, Some(Page::Team));
            (p.lines[0].clone(), p.items[0].clone())
        };
        assert_eq!(
            first(&app).0,
            "To share api you need an account and a team. Connecting shares nothing yet."
        );
        assert!(app.share.is_none());
        // With an account and a team the same window leads on to sharing.
        app.team.account = Some(("deniz".into(), "https://ornek.test".into()));
        app.team.overview = team;
        app.refresh_page();
        let (_, item) = first(&app);
        assert_eq!(item.label, "Share api…");
        act(&mut app, item.action);
        assert!(window(&app).1.contains(&"What: api".to_owned()));
        // Opened for itself, it says nothing of sharing.
        app.overlay = None;
        app.team.account = None;
        app.on_keys(b"\x02t", AREA);
        assert!(!first(&app).0.contains("share api"));
    }
}
