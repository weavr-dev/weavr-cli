//! What is typed: for the program in the pane, or a command after the prefix key.

use ratatui::layout::Rect;
use weavr_types::{Direction, SessionId};

use super::{App, ESCAPE_WAIT, Effect, GROW_STEP, Notice, PASTE_WAIT, model_rect};
use crate::tui::closing::Closing;
use crate::tui::keys::{KeyInput, TuiCommand};
use crate::tui::launch::{What, Where};
use crate::tui::overlay::{self, Action, Overlay, Page};

impl App {
    /// Handles keyboard bytes; `area` is the whole terminal.
    pub fn on_keys(&mut self, bytes: &[u8], area: Rect) -> Vec<Effect> {
        self.on_keys_at(bytes, area, std::time::Instant::now())
    }

    /// `on_keys` for bytes read at `now`: mouse reports in them are timed by their arrival, so
    /// a slow effect does not turn a double click into two single clicks (F-16).
    pub fn on_keys_at(&mut self, bytes: &[u8], area: Rect, now: std::time::Instant) -> Vec<Effect> {
        self.input_at(area, now);
        let inputs = self.keys.feed(bytes);
        self.escape_since = if self.keys.has_pending() {
            self.escape_since.or(Some(now))
        } else {
            None
        };
        self.paste_since = self.keys.pasting().then_some(now);
        let mut effects = Vec::new();
        let mut typed = Vec::new();
        for input in inputs {
            match input {
                KeyInput::Mouse(event) => {
                    if !typed.is_empty() {
                        effects.extend(self.on_typed(&std::mem::take(&mut typed), area));
                    }
                    effects.extend(self.on_mouse_at(event, area, now));
                }
                // Nobody typed this: whatever is open stays as it is.
                KeyInput::Background(colour) => {
                    self.background = Some(colour);
                    self.colour();
                }
                other => {
                    self.typed_at = Some(now);
                    typed.push(other);
                }
            }
        }
        let any = !typed.is_empty();
        if any {
            effects.extend(self.on_typed(&typed, area));
            self.input_done(area, None);
        }
        self.note_prefix(now, any);
        self.show_colours();
        effects
    }

    /// When a waiting escape sequence must be sent on as a key (see `on_idle`). Fixed when it
    /// starts waiting, so other activity cannot postpone a lone Esc. Also when a paste whose end
    /// does not come is over.
    pub fn escape_due(&self) -> Option<std::time::Instant> {
        let paste = self.paste_since.map(|since| since + PASTE_WAIT);
        self.escape_since.map(|since| since + ESCAPE_WAIT).or(paste)
    }

    /// Keyboard input (bytes and prefix commands), already split from mouse reports.
    pub(super) fn on_typed(&mut self, inputs: &[KeyInput], area: Rect) -> Vec<Effect> {
        let effects = self.on_meant_keys(inputs, area);
        self.field_again();
        effects
    }

    fn on_meant_keys(&mut self, inputs: &[KeyInput], area: Rect) -> Vec<Effect> {
        self.selection = None;
        self.notice = None;
        // Whatever is open: this one always works (WR-UI-10).
        let cut = KeyInput::Command(TuiCommand::CutBrowsers);
        if inputs.contains(&cut) {
            let mut effects = Vec::new();
            self.cut_browsers(&mut effects);
            return effects;
        }
        let windows = self.window_area(area);
        let mut effects = Vec::new();
        if self.help {
            self.help_input(inputs, area, &mut effects);
            return effects;
        }
        for input in inputs.iter().cloned() {
            if input == KeyInput::LongPaste {
                self.notice = Some(Notice::Text(self.texts.get("tui.paste.too_long")));
                continue;
            }
            if let Some(open) = &self.overlay {
                // Only where something is typed: in a list its line breaks would choose.
                if matches!(input, KeyInput::Paste(_)) && !matches!(open, Overlay::Input(_)) {
                    continue;
                }
                // The key that opened the command list closes it.
                if matches!(
                    (&input, &self.overlay),
                    (KeyInput::F1(_), Some(Overlay::Palette(_)))
                ) {
                    self.overlay = None;
                    continue;
                }
                if let KeyInput::Forward(bytes) | KeyInput::Paste(bytes) = input {
                    let mut keys = overlay::decode(&bytes).into_iter().peekable();
                    while let Some(mut key) = keys.next() {
                        // Keys typed after the window closed are dropped, not sent on.
                        let Some(open) = &mut self.overlay else { break };
                        // An Enter with text right behind it was pasted, not pressed.
                        if key == overlay::Key::Enter
                            && matches!(open, Overlay::Input(i) if i.purpose.is_message())
                            && matches!(keys.peek(), Some(overlay::Key::Char(_)))
                        {
                            key = overlay::Key::Char(' ');
                        }
                        // Enter read together with Tab would open the path not yet completed.
                        let completing = |e: &Effect| matches!(e, Effect::CompleteFolder { .. });
                        if key == overlay::Key::Enter && effects.iter().any(completing) {
                            continue;
                        }
                        if !self.key_is_meant(key, area) {
                            continue;
                        }
                        let Some(open) = &mut self.overlay else { break };
                        let outcome = open.key(key, windows);
                        self.on_outcome(outcome, area, &mut effects);
                    }
                }
                continue;
            }
            let Some(input) = self.typed_in_find(input) else {
                continue;
            };
            let input = match input {
                KeyInput::F1(_) if self.f1_is_ours() => KeyInput::Command(TuiCommand::Commands),
                KeyInput::F1(bytes) => KeyInput::Forward(bytes),
                other => other,
            };
            match input {
                // Pressed for a window that closed by itself in that moment.
                KeyInput::Forward(bytes) if bytes == b"\r" && self.enter_is_late() => {}
                KeyInput::Forward(_) if self.begun.gone.is_some() => {}
                KeyInput::Forward(bytes) => {
                    match bytes.iter().all(|b| *b == b'\r') {
                        true if !self.enter_is_meant() => continue,
                        true => {}
                        false => self.another_key(),
                    }
                    let Some(pane) = self.focused_pane() else {
                        self.typed_on_empty(&bytes, &mut effects);
                        continue;
                    };
                    match self.session_in(pane) {
                        None if self.made.contains(&pane) => self.type_early(pane, &bytes),
                        None => self.typed_on_empty(&bytes, &mut effects),
                        Some(_) => {
                            let ended = self.ended_in(pane).is_some();
                            if ended && self.ends_a_rest(&bytes) {
                                continue;
                            }
                            if bytes == b"\r" && self.enter_on_ended(pane, &mut effects) {
                                continue;
                            }
                            if let Some(session) = self.running_session_in_focus() {
                                self.typed_behind_welcome(&bytes, &mut effects);
                                // Typing returns a scrolled pane to its live screen (F-8).
                                if let Some(s) = self.sessions.get_mut(&session) {
                                    s.parser.screen_mut().set_scrollback(0);
                                }
                                self.agents.looked_at(session.as_str());
                                self.line_goes_on(&session, &bytes);
                                effects.push(Effect::Input { session, bytes });
                            }
                        }
                    }
                }
                KeyInput::Command(command) => self.command(command, area, &mut effects),
                KeyInput::Unknown(name) => {
                    let said = match name {
                        Some(key) => self.texts.fmt("tui.status.unknown_key", &[("key", &key)]),
                        None => self.texts.get("tui.status.unknown_other"),
                    };
                    self.notice = Some(Notice::Text(said));
                }
                KeyInput::Paste(bytes) => self.on_paste(&bytes, &mut effects),
                KeyInput::Mouse(_)
                | KeyInput::Background(_)
                | KeyInput::F1(_)
                | KeyInput::LongPaste => {}
            }
        }
        effects
    }

    pub(in crate::tui) fn command(
        &mut self,
        command: TuiCommand,
        area: Rect,
        effects: &mut Vec<Effect>,
    ) {
        self.welcomed(effects);
        self.line_is_left();
        self.another_key();
        let focus = self.focused_pane();
        match command {
            TuiCommand::Detach => effects.push(Effect::Quit),
            TuiCommand::SplitSideBySide | TuiCommand::SplitStacked => {
                let place = match command {
                    TuiCommand::SplitSideBySide => Where::Right,
                    _ => Where::Below,
                };
                if focus.is_some() {
                    self.start(What::Shell, place, effects);
                }
            }
            TuiCommand::Workspaces => self.overlay = Some(self.workspace_list()),
            TuiCommand::Alone => self.toggle_alone(),
            TuiCommand::Column => self.toggle_column(area, effects),
            TuiCommand::Tab(number) => {
                let index = usize::from(number) - 1;
                if index < self.layout.tabs.len() {
                    self.act(Action::GoToTab(index), area, effects);
                } else {
                    let number = [("number", &*number.to_string())];
                    let none = self.texts.fmt("tui.status.no_tab", &number);
                    self.notice = Some(Notice::Text(none));
                }
            }
            TuiCommand::Attention => self.go_to_wanting(effects),
            TuiCommand::Agents => self.overlay = Some(self.agent_list()),
            TuiCommand::Find => self.open_find(area),
            TuiCommand::Menu => {
                let shown = self.shown_panes(area);
                if let Some(shown) = shown.into_iter().find(|s| Some(s.pane) == focus) {
                    let at = (shown.inner.x, shown.inner.y);
                    self.overlay = Some(self.pane_menu(shown.pane, at));
                    self.offer_links(area, at);
                }
            }
            TuiCommand::RenameTab => {
                self.act(Action::RenameTab(self.layout.active_tab), area, effects);
            }
            TuiCommand::CloseTab => {
                self.act(Action::CloseTab(self.layout.active_tab), area, effects);
            }
            TuiCommand::Focus(dir) => {
                let panes = self.panes(area);
                self.layout.move_focus(dir, model_rect(panes));
            }
            TuiCommand::Grow(dir) => {
                if self.alone().is_some() {
                    self.toggle_alone();
                }
                if let Some(pane) = focus {
                    let delta = match dir {
                        Direction::Right | Direction::Down => GROW_STEP,
                        Direction::Left | Direction::Up => -GROW_STEP,
                    };
                    self.layout.resize(pane, delta);
                    effects.push(Effect::SaveLayout);
                }
            }
            TuiCommand::NewTab => self.start(What::Shell, Where::Tab, effects),
            TuiCommand::NewTerminal => self.open_launcher(Where::Tab, area, effects),
            TuiCommand::MoveTabLeft => {
                let tab = self.layout.active_tab;
                if let Some(to) = tab.checked_sub(1) {
                    self.move_tab(tab, to, effects);
                }
            }
            TuiCommand::MoveTabRight => {
                let tab = self.layout.active_tab;
                self.move_tab(tab, tab + 1, effects);
            }
            TuiCommand::MoveWorkspaceUp | TuiCommand::MoveWorkspaceDown => {
                let from = self.open_workspace();
                let to = match command == TuiCommand::MoveWorkspaceUp {
                    true => from.checked_sub(1),
                    false => Some(from + 1),
                };
                if let Some(to) = to {
                    let path = self.workspace.clone();
                    self.move_workspace(&path, to, effects);
                }
            }
            TuiCommand::NextTab | TuiCommand::PreviousTab => {
                let count = self.layout.tabs.len();
                if count > 0 {
                    let step = if command == TuiCommand::NextTab {
                        1
                    } else {
                        count - 1
                    };
                    self.layout.active_tab = (self.layout.active_tab + step) % count;
                    effects.push(Effect::SaveLayout);
                }
            }
            TuiCommand::ClosePane => {
                if let Some(pane) = focus {
                    self.close(Closing::Pane(pane), effects);
                }
            }
            TuiCommand::Background => {
                if let Some(pane) = focus {
                    self.leave_running(Closing::Pane(pane), effects);
                }
            }
            TuiCommand::TakeBack => self.take_back(effects),
            TuiCommand::TerminatePane => {
                if let Some(id) = self.running_session_in_focus() {
                    self.act(Action::AskTerminate(id), area, effects);
                }
            }
            TuiCommand::Help => self.open_help(),
            TuiCommand::Team => {
                self.team.to_share = None;
                self.open_page(Page::Team, effects);
            }
            TuiCommand::Settings => self.open_page(Page::Settings, effects),
            TuiCommand::Question => self.open_waiting(effects),
            TuiCommand::CutBrowsers => self.cut_browsers(effects),
            TuiCommand::Commands => self.open_commands(area),
            TuiCommand::NewWorkspace => self.act(Action::NewWorkspace, area, effects),
            TuiCommand::RenameTerminal | TuiCommand::ShareTerminal => {
                if let Some(id) = self.running_session_in_focus() {
                    let action = if command == TuiCommand::RenameTerminal {
                        Action::RenameSession(id)
                    } else {
                        self.share_item(Some(&id), &self.workspace).action
                    };
                    self.act(action, area, effects);
                }
            }
        }
    }

    /// Clipboard `text` as `session` should receive it: line breaks as Enter, and wrapped as
    /// a bracketed paste when the program asked for that, so it is not run line by line (F-14).
    pub fn paste_bytes(&self, session: &SessionId, text: &str) -> Vec<u8> {
        let text = text.replace("\r\n", "\r").replace('\n', "\r");
        let bracketed = self
            .sessions
            .get(session)
            .is_some_and(|s| s.parser.screen().bracketed_paste());
        if !bracketed {
            return text.into_bytes();
        }
        // A pasted end marker must not end the paste early.
        let text = text.replace("\x1b[201~", "[201~");
        [b"\x1b[200~".as_slice(), text.as_bytes(), b"\x1b[201~"].concat()
    }

    /// Whether typed bytes wait to be told apart from a mouse report (see `on_idle`).
    pub fn pending_input(&self) -> bool {
        self.keys.has_pending()
    }

    /// Called when no input followed a waiting escape sequence: it was a key, send it on. Or when
    /// no more of a paste came.
    pub fn on_idle(&mut self, area: Rect) -> Vec<Effect> {
        (self.escape_since, self.paste_since) = (None, None);
        let inputs = self.keys.flush_pending();
        self.note_prefix(std::time::Instant::now(), true);
        if inputs.is_empty() {
            return Vec::new();
        }
        self.input_at(area, std::time::Instant::now());
        let effects = self.on_typed(&inputs, area);
        self.input_done(area, None);
        self.show_colours();
        effects
    }

    /// Whether `Ctrl+B` was pressed and the next key is read as a command.
    pub fn prefix_armed(&self) -> bool {
        self.keys.armed()
    }
}
