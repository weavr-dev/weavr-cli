//! The team window and the settings windows (session-4 W-10–W-12): what they say and offer.
//! They are rebuilt from the state each time it changes, so an open one moves on by itself.

use weavr_types::Provider;

use super::app::{App, Effect};
use super::form::{Does, Form};
use super::keys::TuiCommand;
use super::overlay::{Action, Item, Overlay, Page, Panel};
use super::theme::Colours;
use crate::commands::browser_url;
use crate::ipc::{LinkState, ShareWhat};
use crate::skill::{self, State};
use crate::team::Overview;

/// Members listed by name in the team window.
const MEMBERS_SHOWN: usize = 8;
/// Gives an AI tool Weavr's own tools (`adapter-1`).
const MCP_COMMAND: &str = "claude mcp add weavr -- weavr mcp";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Login {
    /// Asking the relay for a code.
    Starting,
    /// The person confirms `code` at `url`.
    Waiting { url: String, code: String },
}

/// The account, its link and its team, as far as the interface knows them.
#[derive(Debug, Default)]
pub struct TeamState {
    /// Login name and server.
    pub account: Option<(String, String)>,
    pub link: Option<LinkState>,
    pub login: Option<Login>,
    /// The relay to connect to.
    pub server: String,
    /// `None` until the relay answered.
    pub overview: Option<Overview>,
    pub busy: bool,
    /// The result of the last change.
    pub note: Option<String>,
    pub error: Option<String>,
    /// The link of the invite made last.
    pub invite: Option<String>,
    /// What was to be shared when it turned out that there is no account yet.
    pub to_share: Option<Vec<(ShareWhat, String)>>,
}

impl TeamState {
    /// The account is known here but the relay will not take it: connecting starts over.
    pub(super) fn lost(&self) -> bool {
        matches!(
            self.link,
            Some(LinkState::Removed | LinkState::CredentialMissing)
        )
    }
}

/// Items after which their window stays open.
fn keeps_page(action: &Action) -> bool {
    matches!(
        action,
        Action::Connect
            | Action::CancelLogin
            | Action::Copy(_)
            | Action::Skill { .. }
            | Action::Browse(_)
            | Action::TakeBack(_)
            | Action::LoadTeam
            | Action::UseTeam(_)
            | Action::OpenInvite
            | Action::SetTheme(_)
            | Action::SetLanguage(_)
            | Action::ToggleSound
            | Action::ToggleMessages
            | Action::ToggleF1
            | Action::Update(_)
            | Action::Do(TuiCommand::Column)
            | Action::Choose(_)
            | Action::ShareNow
            | Action::TurnBrowsersOn
            | Action::TurnBrowsersOff
            | Action::PairBrowser
            | Action::CopyPairCode
    )
}

impl App {
    /// The team line of the left column.
    pub fn team_label(&self) -> String {
        let team = &self.team;
        if team.login.is_some() {
            return format!("… {}", self.texts.get("tui.team.waiting"));
        }
        let Some((login, _)) = team.account.as_ref().filter(|_| !team.lost()) else {
            return format!("○ {}", self.texts.get("tui.team.connect"));
        };
        let mark = match team.link {
            Some(LinkState::Connected { .. }) => '●',
            _ => '○',
        };
        match &team.overview {
            Some(Overview::Team { name, .. }) => format!("{mark} {name}"),
            _ => format!("{mark} @{login}"),
        }
    }

    pub(super) fn page(&self) -> Option<(Page, usize)> {
        match &self.overlay {
            Some(Overlay::Panel(panel)) => Some((panel.page?, panel.selected)),
            Some(Overlay::Form(form)) => Some((form.page, form.selected)),
            _ => None,
        }
    }

    pub(super) fn on_share_page(&self) -> bool {
        let shares = [Page::Share, Page::ShareWho];
        self.page().is_some_and(|(page, _)| shares.contains(&page))
    }

    pub fn open_page(&mut self, page: Page, effects: &mut Vec<Effect>) {
        match page {
            Page::Team | Page::Share if self.team.account.is_some() && !self.team.busy => {
                effects.push(Effect::LoadTeam);
            }
            Page::Integrations => effects.push(Effect::FindAgents),
            Page::Settings if self.installed.is_none() => effects.push(Effect::FindAgents),
            Page::Browsers | Page::PairBrowser => self.open_browsers(),
            // "Automatic" shows what goes with the background, whatever is chosen now.
            Page::Colours if self.colours == Colours::Full && self.background.is_none() => {
                effects.push(Effect::AskBackground);
            }
            _ => {}
        }
        if page != Page::Team {
            self.team.to_share = None;
        }
        self.share_list = page == Page::ShareWho;
        if let Some(form) = self.form(page) {
            let selected = form.first();
            self.overlay = Some(Overlay::Form(Form { selected, ..form }));
            return;
        }
        let panel = self.panel(page);
        let selected = panel.items.iter().position(|i| i.marked).unwrap_or(0);
        self.overlay = Some(Overlay::Panel(Panel { selected, ..panel }));
    }

    /// Brings the open window up to date, keeping the chosen item where it still exists.
    pub fn refresh_page(&mut self) {
        let Some((page, selected)) = self.page() else {
            return;
        };
        if let Some(form) = self.form(page) {
            let Some(Overlay::Form(old)) = &self.overlay else {
                return;
            };
            let button = |f: &Form| matches!(f.rows[0].does, Does::Button(_));
            // What was only a sentence and buttons has its rows now.
            let selected = match button(old) && !button(&form) {
                true => form.first(),
                false => selected.min(form.rows.len() - 1),
            };
            let scroll = old.scroll;
            self.overlay = Some(Overlay::Form(Form {
                selected,
                scroll,
                ..form
            }));
            return;
        }
        let (chosen, scroll) = match &self.overlay {
            Some(Overlay::Panel(old)) => (
                old.items.get(selected).map(|i| i.action.clone()),
                old.scroll,
            ),
            _ => (None, 0),
        };
        let panel = self.panel(page);
        let selected = panel
            .items
            .iter()
            .position(|i| Some(&i.action) == chosen.as_ref())
            .unwrap_or(0);
        self.overlay = Some(Overlay::Panel(Panel {
            selected,
            scroll,
            ..panel
        }));
    }

    /// Does a menu item; windows whose item only changes what they show stay open.
    pub(super) fn run(
        &mut self,
        action: Action,
        area: ratatui::layout::Rect,
        effects: &mut Vec<Effect>,
    ) {
        let colours = self.page().is_some_and(|(page, _)| page == Page::Colours);
        let open = self.overlay.take();
        // The command list and the one of colours have done their work with one choice.
        let done = colours || matches!(open, Some(Overlay::Palette(_)));
        let stays = keeps_page(&action) && !done;
        self.act(action, area, effects);
        if stays && self.overlay.is_none() {
            self.overlay = open;
            self.refresh_page();
        } else if let (Some(Overlay::Form(form)), Some(Overlay::Panel(from))) =
            (&mut self.overlay, open)
        {
            // Back in the settings, on the row that led away.
            let led = from.page.map(|page| Does::Open(Action::OpenPage(page)));
            let row = form.rows.iter().position(|r| Some(&r.does) == led.as_ref());
            form.selected = row.unwrap_or(form.selected);
        }
    }

    /// The windows whose values are changed in place.
    fn form(&self, page: Page) -> Option<Form> {
        match page {
            Page::Settings => Some(self.settings_form()),
            Page::Share => Some(self.share_form()),
            _ => None,
        }
    }

    fn panel(&self, page: Page) -> Panel {
        let (title, lines, items) = match page {
            Page::Team => ("tui.page.team", self.team_lines(), self.team_items()),
            Page::Settings | Page::Share => return Panel::default(),
            Page::Colours => {
                let about = vec![self.texts.get("tui.colours.about")];
                ("tui.page.theme", about, self.colour_items())
            }
            Page::Question => {
                let (title, lines, items) = self.question_window();
                return Panel {
                    page: Some(page),
                    title,
                    lines,
                    items,
                    ..Panel::default()
                };
            }
            Page::ShareWho => {
                let mut items = self.share_people();
                items.push(self.item("tui.menu.back", Action::OpenPage(Page::Share)));
                ("tui.share.who", Vec::new(), items)
            }
            Page::TeamShares => (
                "tui.shares",
                self.team_shares_lines(),
                self.team_shares_items(),
            ),
            Page::Asked => ("tui.page.asked", self.asked_lines(), self.asked_items()),
            Page::Answer => {
                let (title, lines, items) = self.answer_window(crate::output::now_ms());
                return Panel {
                    page: Some(page),
                    title,
                    lines,
                    items,
                    ..Panel::default()
                };
            }
            Page::Browsers => (
                "tui.page.browsers",
                self.browsers_lines(),
                self.browsers_items(),
            ),
            Page::PairBrowser => ("tui.browsers.pair", self.pair_lines(), self.pair_items()),
            Page::Integrations => {
                let copy = self.item("tui.integrations.copy", Action::Copy(MCP_COMMAND.into()));
                (
                    "tui.page.integrations",
                    self.integration_lines(),
                    self.with_back(self.skill_items().into_iter().chain([copy])),
                )
            }
        };
        Panel {
            page: Some(page),
            title: self.texts.get(title),
            lines,
            items,
            ..Panel::default()
        }
    }

    fn with_back(&self, items: impl Iterator<Item = Item>) -> Vec<Item> {
        let back = self.item("tui.menu.back", Action::OpenPage(Page::Settings));
        items.chain(std::iter::once(back)).collect()
    }

    /// Installing and removing the skill, as far as Weavr may change what is there.
    fn skill_items(&self) -> Vec<Item> {
        let any = |state| {
            let mut read = self.skill.iter().filter(|p| !p.tools.is_empty());
            read.any(|p| p.state == state)
        };
        let ours = |p: &skill::Place| matches!(p.state, State::Current | State::Outdated);
        let mut items = Vec::new();
        if any(State::Missing) {
            let action = Action::Skill { install: true };
            items.push(self.item("tui.skill.install", action));
        } else if any(State::Outdated) {
            let action = Action::Skill { install: true };
            items.push(self.item("tui.skill.update", action));
        }
        if self.skill.iter().any(ours) {
            let action = Action::Skill { install: false };
            items.push(self.item("tui.skill.remove", action));
        }
        items
    }

    fn integration_lines(&self) -> Vec<String> {
        let mut lines: Vec<String> = Provider::ALL
            .into_iter()
            .map(|provider| {
                let installed = match &self.installed {
                    None => "…".to_owned(),
                    Some(found) if found.contains(&provider) => {
                        self.texts.get("tui.integrations.installed")
                    }
                    Some(_) => self.texts.get("tui.integrations.missing"),
                };
                let answers =
                    self.answering
                        .as_ref()
                        .map(|answering| match answering.contains(&provider) {
                            true => self.texts.get("tui.integrations.answers"),
                            false => self.texts.get("tui.integrations.unverified"),
                        });
                let known: Vec<String> = [Some(installed), answers].into_iter().flatten().collect();
                format!("{}: {}", provider.name(), known.join(", "))
            })
            .collect();
        let (followed, broken) = &self.added_agents;
        for (names, key) in [
            (followed, "tui.integrations.followed"),
            (broken, "tui.integrations.broken"),
        ] {
            let text = self.texts.get(key);
            lines.extend(names.iter().map(|name| format!("{name}: {text}")));
        }
        if !self.skill.is_empty() {
            lines.extend([String::new(), self.texts.get("tui.skill.about")]);
            lines.extend(skill::lines(&self.skill, &self.texts));
            if self.skill.iter().any(|p| p.state == State::Current) {
                lines.extend(skill::reload_hints(&self.skill, &self.texts));
            }
        }
        lines.extend([
            String::new(),
            self.texts.get("tui.integrations.mcp"),
            MCP_COMMAND.to_owned(),
        ]);
        lines
    }

    fn team_lines(&self) -> Vec<String> {
        let team = &self.team;
        let place = team.to_share.as_ref().and_then(|places| places.first());
        let place = place.filter(|_| !matches!(team.overview, Some(Overview::Team { .. })));
        let why = place.map(|(_, n)| self.texts.fmt("tui.share.needs_team", &[("name", n)]));
        let said = team.note.iter().chain(&team.error).cloned();
        let mut lines: Vec<String> = why.into_iter().chain(said).collect();
        if !lines.is_empty() {
            lines.push(String::new());
        }
        match (&team.login, &team.account) {
            (Some(Login::Starting), _) => lines.push(
                self.texts
                    .fmt("status.connecting", &[("server", &team.server)]),
            ),
            (Some(Login::Waiting { url, code }), _) => lines.extend([
                self.texts.get("tui.team.confirm"),
                String::new(),
                url.clone(),
                code.clone(),
                String::new(),
                self.texts.get("tui.team.waiting_long"),
            ]),
            (None, Some((login, server))) if !team.lost() => {
                lines.push(format!("@{login} · {server}"));
                if let Some(LinkState::Disconnected {
                    retry_in_secs,
                    detail,
                }) = &team.link
                {
                    lines.push(self.texts.fmt(
                        "status.disconnected",
                        &[
                            ("server", server),
                            ("detail", detail),
                            ("seconds", &retry_in_secs.to_string()),
                        ],
                    ));
                }
                lines.extend(self.overview_lines());
            }
            _ => {
                if team.lost() {
                    lines.push(self.texts.get("tui.team.lost"));
                }
                lines.extend([
                    self.texts.get("tui.team.about"),
                    String::new(),
                    self.texts
                        .fmt("tui.team.server", &[("server", &team.server)]),
                ]);
            }
        }
        lines
    }

    fn overview_lines(&self) -> Vec<String> {
        let mut lines = vec![String::new()];
        match &self.team.overview {
            None if self.team.busy => lines.push(self.texts.get("tui.team.loading")),
            None => {}
            Some(Overview::None) => lines.push(self.texts.get("tui.team.none")),
            Some(Overview::Choose { .. }) => lines.push(self.texts.get("tui.team.choose")),
            Some(Overview::Team { name, members, .. }) => {
                let count = members.len().to_string();
                lines.push(
                    self.texts
                        .fmt("tui.team.members", &[("team", name), ("count", &count)]),
                );
                lines.extend(members.iter().take(MEMBERS_SHOWN).map(|(login, role)| {
                    let role = self.texts.get(&format!("team.role.{role}"));
                    format!("  @{login} · {role}")
                }));
                if members.len() > MEMBERS_SHOWN {
                    lines.push(format!("  +{}", members.len() - MEMBERS_SHOWN));
                }
            }
        }
        if let Some(link) = &self.team.invite {
            lines.extend([
                String::new(),
                self.texts.get("tui.team.invited"),
                link.clone(),
            ]);
        }
        lines
    }

    fn team_items(&self) -> Vec<Item> {
        let team = &self.team;
        let mut items = Vec::new();
        match (&team.login, &team.account) {
            (Some(login), _) => {
                if let Login::Waiting { url, code } = login {
                    if browser_url(url).is_some() {
                        items.push(self.item("tui.team.browse", Action::Browse(url.clone())));
                    }
                    items.push(self.item("tui.team.copy_code", Action::Copy(code.clone())));
                }
                items.push(self.item("tui.team.cancel", Action::CancelLogin));
            }
            (None, Some(_)) if !team.lost() => {
                if let (Some(places), Some(Overview::Team { .. })) =
                    (&team.to_share, &team.overview)
                    && let Some((_, name)) = places.first()
                {
                    let label = self.texts.fmt("tui.share.go_on", &[("name", name)]);
                    items.push(Item::new(label, Action::OpenShare(places.clone())));
                }
                if let Some(link) = &team.invite {
                    items.push(self.item("tui.team.copy_link", Action::Copy(link.clone())));
                }
                if let Some(Overview::Team { invites: true, .. }) = &team.overview {
                    items.push(self.item("tui.team.invite", Action::AskInvite));
                    items.push(self.item("tui.team.invite_open", Action::OpenInvite));
                }
                if let Some(Overview::Team { others, .. } | Overview::Choose { teams: others }) =
                    &team.overview
                {
                    items.extend(others.iter().map(|(id, name)| {
                        let label = self.texts.fmt("tui.team.use", &[("team", name)]);
                        Item::new(label, Action::UseTeam(id.clone()))
                    }));
                }
                if team.overview.is_some() {
                    items.push(self.item("tui.team.create", Action::AskTeamName));
                    items.push(self.item("tui.team.join", Action::AskJoinCode));
                }
                items.push(self.item("tui.team.reload", Action::LoadTeam));
            }
            _ => {
                items.push(self.item("tui.team.github", Action::Connect));
                // The server is weavr.dev's (ADR-0014); another one is for development only.
                if self.team.server.is_empty() {
                    items.push(self.item("tui.team.other_server", Action::AskServer));
                }
            }
        }
        items.push(self.item("tui.menu.close", Action::Dismiss));
        items
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use ratatui::layout::Rect;
    use weavr_types::Layout;

    use super::*;
    use crate::messages::LANGUAGES;

    const AREA: Rect = Rect {
        x: 0,
        y: 0,
        width: 100,
        height: 30,
    };

    fn app() -> App {
        let mut app = App::new("C:/proje".into(), Layout::new(None), Vec::new());
        app.team.server = "https://ornek.test".into();
        app
    }

    fn offers(app: &App) -> Vec<Action> {
        app.team_items().into_iter().map(|i| i.action).collect()
    }

    #[test]
    fn without_an_account_the_team_window_offers_to_connect() {
        let mut app = app();
        assert!(app.on_keys(b"\x02t", AREA).is_empty(), "no network yet");
        assert_eq!(
            app.on_keys(b"\r", AREA),
            vec![Effect::Connect {
                server: "https://ornek.test".into()
            }]
        );
        assert!(app.overlay.is_some(), "the window waits with the person");
    }

    #[test]
    fn another_server_can_be_named_without_its_scheme() {
        let mut app = app();
        app.team.server.clear();
        app.on_keys(b"\x02t\x1b[B\r", AREA);
        app.on_keys(b"weavr.ornek.test\r", AREA);
        assert_eq!(app.team.server, "https://weavr.ornek.test");
        assert_eq!(
            app.on_keys(b"\r", AREA),
            vec![Effect::Connect {
                server: "https://weavr.ornek.test".into()
            }]
        );
    }

    #[test]
    fn the_open_window_moves_on_when_the_state_changes() {
        let mut app = app();
        app.open_page(Page::Team, &mut Vec::new());
        app.team.login = Some(Login::Waiting {
            url: "file:///c:/kotu.exe".into(),
            code: "AB-12".into(),
        });
        app.refresh_page();
        let Some(Overlay::Panel(panel)) = &app.overlay else {
            panic!()
        };
        assert!(panel.lines.contains(&"AB-12".to_owned()));
        assert!(
            !panel
                .items
                .iter()
                .any(|i| matches!(i.action, Action::Browse(_))),
            "only a safe address can be opened"
        );
        app.overlay = None;
        app.refresh_page();
        assert!(app.overlay.is_none(), "a closed window stays closed");
    }

    #[test]
    fn only_those_who_may_invite_are_offered_it() {
        let mut app = app();
        app.team.account = Some(("elif".into(), "https://ornek.test".into()));
        let team = |invites| Overview::Team {
            id: "t1".into(),
            name: "Ödeme".into(),
            invites,
            members: vec![("elif".into(), "member".into())],
            others: vec![("t2".into(), "Öteki".into())],
        };
        app.team.overview = Some(team(false));
        assert!(!offers(&app).contains(&Action::AskInvite));
        assert!(offers(&app).contains(&Action::UseTeam("t2".into())));
        assert_eq!(app.team_label(), "○ Ödeme");
        app.team.link = Some(LinkState::Connected { since_ms: 0 });
        app.team.overview = Some(team(true));
        assert!(offers(&app).contains(&Action::AskInvite));
        assert_eq!(app.team_label(), "● Ödeme");
        app.team.link = Some(LinkState::Removed);
        assert_eq!(offers(&app)[0], Action::Connect, "removed: connect again");
    }

    fn form(app: &App) -> &Form {
        match &app.overlay {
            Some(Overlay::Form(form)) => form,
            other => panic!("no window: {other:?}"),
        }
    }

    fn chosen(app: &App) -> (String, String) {
        let row = &form(app).rows[form(app).selected];
        (row.label.clone(), row.value.clone())
    }

    #[test]
    fn every_setting_is_changed_in_its_row_and_saved() {
        let mut app = app();
        app.installed = Some(Vec::new());
        app.on_keys(b"\x02s", AREA);
        let own = |label: &str, value: &str| (label.to_owned(), value.to_owned());
        assert_eq!(chosen(&app), own("Colours", "Automatic"));
        for (label, before, after) in [
            ("Language", "English", "Türkçe"),
            ("Left column", "shown", "hidden"),
            ("F1 opens the command list", "on", "off"),
            ("Sound", "on", "off"),
            ("Messages on screen", "on", "off"),
        ] {
            app.on_keys(b"\x1b[B", AREA);
            assert_eq!(chosen(&app), own(label, before));
            assert_eq!(
                app.on_keys(b"\x1b[C", AREA),
                [Effect::SaveSettings],
                "{label}"
            );
            if label == "Language" {
                assert_eq!(chosen(&app), own("Dil", after));
                app.on_keys(b"\x1b[C", AREA);
            } else {
                assert_eq!(chosen(&app), own(label, after));
                app.on_keys(b"\x1b[D", AREA);
            }
            assert_eq!(chosen(&app), own(label, before), "and back");
        }
        let set = &app.settings;
        assert!(!set.no_column && !set.quiet && !set.no_messages && !set.f1_to_programs);
    }

    #[test]
    fn colours_are_chosen_from_a_list_that_shows_each_one() {
        let mut app = app();
        app.on_keys(b"\x02s\r", AREA);
        let names = |app: &App| match &app.overlay {
            Some(Overlay::Panel(p)) => p.items.iter().map(|i| i.label.clone()).collect(),
            _ => Vec::new(),
        };
        let all = [
            "Automatic",
            "Terminal colours",
            "Weavr",
            "Night",
            "Light background",
            "High contrast",
        ];
        assert_eq!(names(&app)[..6], all);
        let before = app.theme.id;
        // Moving shows, and saves nothing.
        assert_eq!(app.on_keys(b"\x1b[B\x1b[B\x1b[B", AREA), []);
        assert_eq!((app.theme.id, &app.settings.theme), ("night", &None));
        app.on_keys(b"\x1b", AREA);
        app.on_idle(AREA);
        assert!(app.overlay.is_none());
        assert_eq!((app.theme.id, &app.settings.theme), (before, &None));
        // Enter takes it.
        let effects = app.on_keys(b"\x02s\r\x1b[B\x1b[B\x1b[B\r", AREA);
        assert!(effects.contains(&Effect::SaveSettings));
        assert_eq!(app.settings.theme.as_deref(), Some("night"));
        assert_eq!((app.theme.id, app.overlay.is_none()), ("night", true));
        // It begins with the one in use; one step is shown even for the last.
        app.on_keys(b"\x02s\r\x1b[A", AREA);
        assert_eq!(app.theme.id, "weavr");
        // The arrows in the settings still go one by one.
        app.overlay = None;
        app.on_keys(b"\x02s\x1b[C", AREA);
        assert_eq!(app.settings.theme.as_deref(), Some("light"));
    }

    #[test]
    fn back_from_a_window_is_on_the_row_that_led_there() {
        let mut app = app();
        app.on_keys(b"\x02s", AREA);
        let tools = "AI tools and the Weavr skill…";
        while chosen(&app).0 != tools {
            app.on_keys(b"\x1b[B", AREA);
        }
        app.on_keys(b"\r", AREA);
        assert_eq!(app.page().map(|p| p.0), Some(Page::Integrations));
        app.run(Action::OpenPage(Page::Settings), AREA, &mut Vec::new());
        assert_eq!(chosen(&app).0, tools);
    }

    #[test]
    fn tools_added_by_a_file_are_listed_and_a_broken_file_is_named() {
        let mut app = app();
        app.added_agents = (vec!["Yeni CLI".into()], vec!["bozuk.json".into()]);
        let lines = app.integration_lines();
        assert!(lines.contains(&"Yeni CLI: followed on screen".to_owned()));
        assert!(lines.contains(&"bozuk.json: cannot be read".to_owned()));
    }

    /// The window says where the skill is, offers what fits, and stays open (`adapter-3` K-5).
    #[test]
    fn the_skill_is_installed_and_removed_from_the_integrations() {
        use crate::skill::Place;
        let place = |state| Place {
            file: "SKILL.md".into(),
            tools: vec![Provider::Antigravity],
            state,
        };
        let mut app = app();
        app.open_page(Page::Integrations, &mut Vec::new());
        assert!(
            !labels(&app).iter().any(|l| l.contains("skill")),
            "not looked yet"
        );
        for (state, wanted) in [
            (State::Missing, vec!["Teach my agents to use Weavr"]),
            (State::Current, vec!["Remove the Weavr skill"]),
            (
                State::Outdated,
                vec!["Bring the Weavr skill up to date", "Remove the Weavr skill"],
            ),
            // Only the command replaces what a person wrote, with --force.
            (State::Changed, vec![]),
        ] {
            app.skill = vec![place(state)];
            app.refresh_page();
            let offered: Vec<String> = labels(&app)
                .into_iter()
                .filter(|l| l.contains("skill") || l.contains("Teach"))
                .collect();
            assert_eq!(offered, wanted, "{state:?}");
        }
        app.skill = vec![place(State::Missing)];
        app.open_page(Page::Integrations, &mut Vec::new());
        assert_eq!(
            app.on_keys(b"\r", AREA),
            vec![Effect::Skill { install: true }]
        );
        assert!(matches!(app.page(), Some((Page::Integrations, _))));
        app.skill = vec![place(State::Current)];
        app.refresh_page();
        let lines = app.panel(Page::Integrations).lines;
        assert!(
            lines.contains(&"Antigravity: installed".to_owned()),
            "{lines:?}"
        );
        assert!(
            lines.iter().any(|l| l.contains("/skills reload")),
            "{lines:?}"
        );
    }

    fn labels(app: &App) -> Vec<String> {
        let items = app.panel(Page::Integrations).items;
        items.into_iter().map(|i| i.label).collect()
    }

    #[test]
    fn a_theme_applies_at_once_and_its_window_stays() {
        let mut app = app();
        app.installed = Some(Vec::new());
        app.open_page(Page::Settings, &mut Vec::new());
        let effects = app.on_keys(b"\x1b[C\x1b[C\x1b[C", AREA);
        assert_eq!(effects, vec![Effect::SaveSettings; 3]);
        assert_eq!(app.theme.id, "night");
        assert_eq!(app.settings.theme.as_deref(), Some("night"));
        assert_eq!(chosen(&app), ("Colours".into(), "Night".into()));
    }

    #[test]
    fn automatic_colours_follow_the_terminal_and_a_chosen_theme_is_kept() {
        let mut app = app();
        assert!(app.asks_background());
        app.colour();
        assert_eq!(app.theme.id, "terminal", "until it answers");
        assert!(
            app.on_keys(b"\x1b]11;rgb:ffff/ffff/ffff\x07", AREA)
                .is_empty()
        );
        assert_eq!(app.theme.id, "light");
        app.on_keys(b"\x1b]11;rgb:0000/0000/0000\x1b\\", AREA);
        assert_eq!(app.theme.id, "weavr");
        assert_eq!(app.settings.theme, None, "nothing was chosen");
        for id in ["night", "terminal"] {
            app.settings.theme = Some(id.into());
            app.background = None;
            assert!(!app.asks_background());
            app.on_keys(b"\x1b]11;rgb:ffff/ffff/ffff\x07", AREA);
            assert_eq!(app.theme.id, id);
        }
        // Choosing it later asks then.
        app.background = None;
        app.open_page(Page::Settings, &mut Vec::new());
        let auto = Action::SetTheme("auto");
        let mut effects = Vec::new();
        app.act(auto, AREA, &mut effects);
        assert!(effects.contains(&Effect::AskBackground));
        // The answer comes while that window, or the help, is still open; it closes neither.
        app.on_keys(b"\x1b]11;rgb:ffff/ffff/ffff\x07", AREA);
        assert_eq!(app.theme.id, "light");
        assert!(app.page().is_some());
        app.overlay = None;
        app.help = true;
        app.on_keys(b"\x1b]11;rgb:0000/0000/0000\x07", AREA);
        assert_eq!((app.theme.id, app.help), ("weavr", true));
        app.background = None;
        app.colours = crate::tui::theme::Colours::Few;
        assert!(!app.asks_background(), "it could not be used");
    }

    #[test]
    fn every_window_has_its_texts_in_both_languages() {
        for (language, _) in LANGUAGES {
            let mut app = app();
            app.speak(crate::messages::Messages::for_language(language));
            for page in [Page::Team, Page::Integrations] {
                let panel = app.panel(page);
                for text in panel
                    .items
                    .iter()
                    .map(|i| &i.label)
                    .chain(&panel.lines)
                    .chain([&panel.title])
                {
                    assert!(
                        !text.contains("tui.") && !text.contains("team.role"),
                        "{language}: {text}"
                    );
                }
            }
            for row in app.settings_form().rows {
                for text in [row.label, row.value, row.about] {
                    assert!(!text.contains("tui."), "{language}: {text}");
                }
            }
        }
    }
}
