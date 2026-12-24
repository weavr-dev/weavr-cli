//! What a chosen entry, button or answered question does.

use ratatui::layout::Rect;
use weavr_types::{Alias, Description};

use super::{App, Effect, Notice, Workspace, folder_name};
use crate::messages::Messages;
use crate::team::Change;
use crate::tui::ended::Again;
use crate::tui::keys::TuiCommand;
use crate::tui::launch::Where;
use crate::tui::overlay::{Action, Input, Outcome, Overlay, Page, Panel, Purpose};
use crate::tui::questions::Decision;

impl App {
    fn ask_text(&mut self, kind: &str, purpose: Purpose, value: &str) {
        let title = self.texts.get(&format!("tui.input.{kind}"));
        self.ask_text_titled(kind, title, purpose, value);
    }

    pub(in crate::tui) fn ask_text_titled(
        &mut self,
        kind: &str,
        title: String,
        purpose: Purpose,
        value: &str,
    ) {
        let input = Input::new(
            title,
            self.texts.get(&format!("tui.input.{kind}_hint")),
            purpose,
            value,
        );
        let accept = self.texts.get(&format!("tui.input.{kind}_ok"));
        let cancel = self.texts.get("tui.button.cancel");
        self.overlay = Some(Overlay::Input(input.with_buttons(accept, cancel)));
    }

    pub(super) fn on_outcome(&mut self, outcome: Outcome, area: Rect, effects: &mut Vec<Effect>) {
        match outcome {
            Outcome::Stay => {}
            Outcome::Close => self.overlay = None,
            Outcome::Complete(text) => effects.push(Effect::CompleteFolder { text }),
            Outcome::Run(action) => self.run(action, area, effects),
            Outcome::Submit(purpose, text) => self.submit(purpose, text, effects),
        }
    }

    /// Does what a menu item says.
    pub(in crate::tui) fn act(&mut self, action: Action, area: Rect, effects: &mut Vec<Effect>) {
        let mut on_pane = |app: &mut App, pane, command| {
            app.focus(pane);
            app.command(command, area, effects);
        };
        match action {
            Action::Dismiss => {}
            Action::SplitSide(pane) => on_pane(self, pane, TuiCommand::SplitSideBySide),
            Action::SplitStacked(pane) => on_pane(self, pane, TuiCommand::SplitStacked),
            Action::ClosePane(pane) => on_pane(self, pane, TuiCommand::ClosePane),
            Action::Paste(session) => effects.push(Effect::Paste { session }),
            Action::PasteLines(session, text) => self.paste_lines(session, &text, effects),
            Action::Restart(pane) => {
                self.restart(pane, Again::FromTheStart, None, effects);
            }
            Action::Continue(pane) => {
                self.restart(pane, Again::GoingOn, None, effects);
            }
            Action::ContinueAll => self.continue_all(effects),
            Action::ChooseToContinue => self.choose_to_go_on(),
            Action::NoneContinues => self.none_goes_on(effects),
            Action::TeachLater => self.teaching = super::super::teaching::Teaching::Later,
            Action::ToggleSkillOffer => self.toggle_skill_offer(effects),
            Action::CloseEndedTabs => self.close_ended_tabs(effects),
            Action::NewTab => self.command(TuiCommand::NewTab, area, effects),
            Action::NewTerminal(pane) => {
                self.focus(pane);
                self.open_launcher(Where::Right, area, effects);
            }
            Action::Start(what, place) => self.start(what, place, effects),
            Action::RenameTab(index) => {
                if let Some(tab) = self.layout.tabs.get(index) {
                    let title = tab.title.clone().unwrap_or_default();
                    self.ask_text("tab", Purpose::TabName(index), &title);
                }
            }
            Action::MoveTab(from, to) => self.move_tab(from, to, effects),
            Action::MoveWorkspace(path, to) => {
                self.move_workspace(&path, to, effects);
            }
            Action::CloseTab(index) => {
                if index < self.layout.tabs.len() {
                    self.layout.close_tab(index);
                    effects.push(Effect::SaveLayout);
                }
            }
            Action::Do(command) => self.command(command, area, effects),
            Action::GoTo(id) => self.go_to(&id, effects),
            Action::LookAt(id, child) => {
                if !self.look_at(&id, &child, effects) {
                    self.go_to(&id, effects);
                }
            }
            Action::GoToTab(index) => {
                if index < self.layout.tabs.len() && index != self.layout.active_tab {
                    self.layout.active_tab = index;
                    effects.push(Effect::SaveLayout);
                }
            }
            Action::ShowSession(id) => {
                if self.hidden_sessions().contains(&id) {
                    self.bring_back(id, effects);
                }
            }
            Action::RenameSession(id) => {
                // Saved as it is, the shown name is the one commands use from then on.
                let name = self.name_of(&id).unwrap_or_default().to_owned();
                self.ask_text("session", Purpose::SessionName(id), &name);
            }
            Action::DescribeSession(id) => {
                let now = self.descriptions.get(&id).cloned().unwrap_or_default();
                self.ask_text("description", Purpose::SessionDescription(id), &now);
            }
            Action::AskTerminate(id) => {
                let alias = self.full_name(&id, self.alias_of(&id).unwrap_or_default());
                self.overlay = Some(Overlay::Panel(Panel {
                    title: self.texts.get("tui.terminate_title"),
                    lines: vec![
                        self.texts
                            .fmt("tui.confirm_terminate", &[("alias", &alias)]),
                    ],
                    items: vec![
                        self.item("tui.menu.keep_running", Action::Dismiss),
                        self.item("tui.menu.terminate_now", Action::Terminate(id)),
                    ],
                    ..Panel::default()
                }));
            }
            Action::AskTerminateTab(index) => {
                let sessions = self.running_in_tab(index);
                let names = sessions.iter().filter_map(|id| self.name_of(id));
                let names = names.collect::<Vec<_>>().join(", ");
                self.overlay = Some(Overlay::Panel(Panel {
                    title: self.texts.get("tui.terminate_tab_title"),
                    lines: vec![
                        self.texts
                            .fmt("tui.confirm_terminate_tab", &[("names", &names)]),
                    ],
                    items: vec![
                        self.item("tui.menu.keep_running", Action::Dismiss),
                        self.item(
                            "tui.menu.terminate_now",
                            Action::TerminateTab(index, sessions),
                        ),
                    ],
                    ..Panel::default()
                }));
            }
            Action::TerminateTab(index, sessions) => {
                // Only what the person was asked about: the tabs may have changed meanwhile.
                if self.running_in_tab(index) == sessions {
                    for session in sessions {
                        self.line_is_given_up(&session);
                        self.endings.wanted(&session);
                        effects.push(Effect::Terminate { session });
                    }
                    self.layout.close_tab(index);
                    effects.push(Effect::SaveLayout);
                }
            }
            Action::Terminate(session) => {
                self.line_is_given_up(&session);
                self.endings.wanted(&session);
                effects.push(Effect::Terminate { session });
            }
            Action::OpenWorkspace(path) => {
                if !self.is_open(&path) {
                    effects.push(Effect::OpenWorkspace { path });
                }
            }
            Action::NewWorkspace => {
                // Projects tend to sit next to each other: start from the folder around this one.
                let parent = self.workspace.parent().unwrap_or(&self.workspace);
                let folder = parent.join("").display().to_string();
                self.ask_text("folder", Purpose::Folder, &folder);
                if let Some(Overlay::Input(input)) = &mut self.overlay {
                    input.offer_folders(self.texts.get("tui.input.folder_looking"));
                }
                effects.push(Effect::FindProjects);
            }
            Action::RenameWorkspace(path) => {
                let named = self.workspaces.iter().find(|w| w.path == path);
                let name = named.map(Workspace::name).unwrap_or_default();
                self.ask_text("workspace", Purpose::WorkspaceName(path), &name);
            }
            Action::ForgetWorkspace(path) => effects.push(Effect::ForgetWorkspace { path }),
            Action::OpenPage(page) => self.open_page(page, effects),
            Action::ShowUpdates => self.open_updates(effects),
            Action::Copy(text) => {
                self.notice = Some(Notice::Copied(text.chars().count()));
                effects.push(Effect::Copy { text });
            }
            Action::Browse(url) => effects.push(Effect::Browse { url }),
            Action::OpenLink(address) => self.open_link(address, effects),
            Action::Connect => effects.push(Effect::Connect {
                server: self.team.server.clone(),
            }),
            Action::CancelLogin => effects.push(Effect::CancelLogin),
            Action::AskServer => {
                let server = self.team.server.clone();
                self.ask_text("server", Purpose::Server, &server);
            }
            Action::LoadTeam => effects.push(Effect::LoadTeam),
            Action::UseTeam(id) => self.ask_change(Change::Use(id), effects),
            Action::AskTeamName => self.ask_text("team", Purpose::TeamName, ""),
            Action::AskJoinCode => self.ask_text("join", Purpose::JoinCode, ""),
            Action::AskInvite(team) => self.ask_text("invite", Purpose::InviteLogin(team), "@"),
            Action::OpenInvite(team) => {
                self.ask_change(Change::Invite { team, login: None }, effects);
            }
            Action::SetTheme(id) => {
                self.shown_theme = None;
                self.settings.theme = Some(id.to_owned());
                self.colour();
                if self.asks_background() {
                    effects.push(Effect::AskBackground);
                }
                effects.push(Effect::SaveSettings);
            }
            Action::Decide(id, decision) => {
                self.questions.decide(&id);
                effects.push(Effect::Decide { id, decision });
            }
            Action::AskTeammate(share) => self.ask_teammate(share, ""),
            Action::OpenUnsent(key) => self.open_unsent(key),
            Action::ReadAnswer(id) => self.read_answer(id, effects),
            Action::TakeBack(id) => effects.push(Effect::TakeBack { id }),
            Action::OwnAnswer(id) => {
                let title = match self.questions.get(&id) {
                    Some(q) => self.texts.fmt("tui.input.answer_to", &[("login", &q.from)]),
                    None => self.texts.get("tui.input.answer"),
                };
                self.ask_text_titled("answer", title, Purpose::OwnAnswer(id), "");
            }
            Action::Later(id) => self.questions.put_aside(&id, self.event_time),
            Action::OpenShare(places) => self.open_share(places, effects),
            Action::Choose(choice) => self.share_choose(choice, effects),
            Action::ShareNow => self.share_now(effects),
            Action::StopSharing { grant, about } => {
                effects.push(Effect::StopSharing { grant, about });
            }
            Action::TurnBrowsersOn
            | Action::TurnBrowsersOff
            | Action::PairBrowser
            | Action::CopyPairCode
            | Action::AskForgetBrowser { .. }
            | Action::ForgetBrowser(_) => self.browser_action(action, effects),
            Action::Skill { install } => effects.push(Effect::Skill { install }),
            Action::Update(ask) => self.ask_updates(ask, effects),
            Action::ToggleSound => {
                self.settings.quiet = !self.settings.quiet;
                effects.push(Effect::SaveSettings);
            }
            Action::ToggleMessages => {
                self.settings.no_messages = !self.settings.no_messages;
                effects.push(Effect::SaveSettings);
            }
            Action::MouseHelp => self.open_mouse_help(),
            Action::FontHelp => self.show_text(self.texts.get("tui.font.how")),
            Action::ToggleF1 => {
                self.settings.f1_to_programs = !self.settings.f1_to_programs;
                effects.push(Effect::SaveSettings);
            }
            Action::SetLanguage(id) => {
                self.speak(Messages::for_language(id));
                self.settings.language = Some(id.to_owned());
                effects.push(Effect::SaveSettings);
            }
        }
    }

    /// Asks for a change to the team and goes back to its window, which shows the result.
    fn change_team(&mut self, change: Change, effects: &mut Vec<Effect>) {
        if self.team.changing {
            self.input_error(self.texts.get("tui.team.changing"));
            return;
        }
        self.team.busy = true;
        self.open_page(Page::Team, effects);
        self.ask_change(change, effects);
    }

    /// One at a time: of two links, only the last would be shown.
    fn ask_change(&mut self, change: Change, effects: &mut Vec<Effect>) {
        if !std::mem::replace(&mut self.team.changing, true) {
            effects.push(Effect::ChangeTeam(change));
        }
    }

    /// Takes the value of a text field; a value that cannot be used keeps the field open.
    fn submit(&mut self, purpose: Purpose, text: String, effects: &mut Vec<Effect>) {
        let text = text.trim().to_owned();
        match purpose {
            Purpose::Folder => {
                effects.push(Effect::OpenFolder { text });
                return;
            }
            Purpose::SessionName(session) => {
                if Alias::new(&text).is_err() {
                    let error = self.texts.fmt("error.invalid_alias", &[("alias", &text)]);
                    self.input_error(error);
                    return;
                }
                effects.push(Effect::RenameSession {
                    session,
                    alias: text,
                });
            }
            Purpose::SessionDescription(session) => {
                if !text.is_empty() && Description::new(&text).is_err() {
                    self.input_error(self.texts.get("error.invalid_description"));
                    return;
                }
                effects.push(Effect::DescribeSession {
                    session,
                    description: text,
                });
            }
            Purpose::TabName(index) => {
                let names = self.names_after_tab(index, &text);
                if let Some(tab) = self.layout.tabs.get_mut(index) {
                    tab.title = (!text.is_empty()).then_some(text);
                    effects.push(Effect::SaveLayout);
                    effects.extend(names);
                }
            }
            Purpose::WorkspaceName(path) => {
                let title = if text == folder_name(&path) {
                    String::new()
                } else {
                    text
                };
                effects.push(Effect::RenameWorkspace { path, title });
            }
            Purpose::Server
            | Purpose::TeamName
            | Purpose::JoinCode
            | Purpose::InviteLogin(_)
            | Purpose::OwnAnswer(_)
            | Purpose::Ask(_)
                if text.trim_start_matches('@').is_empty() =>
            {
                self.input_error(self.texts.get("tui.input.empty"));
                return;
            }
            Purpose::Server => {
                self.team.server = if text.contains("://") {
                    text
                } else {
                    format!("https://{text}")
                };
                self.open_page(Page::Team, effects);
                return;
            }
            Purpose::OwnAnswer(id) => {
                self.questions.decide(&id);
                let decision = Decision::Release(Some(text));
                effects.push(Effect::Decide { id, decision });
            }
            Purpose::Ask(share) => self.send_question(*share, text, effects),
            Purpose::TeamName => return self.change_team(Change::Create(text), effects),
            Purpose::JoinCode => return self.change_team(Change::Join(text), effects),
            Purpose::InviteLogin(team) => {
                let login = Some(text);
                return self.change_team(Change::Invite { team, login }, effects);
            }
        }
        self.overlay = None;
    }
}
