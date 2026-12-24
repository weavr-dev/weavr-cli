//! What the mouse does in the interface: panes, borders, selections, the wheel, and programs
//! that want it themselves.

use super::{
    App, Drag, Effect, MULTI_CLICK, Notice, Selection, WHEEL_LINES, WORD_DELIMITERS, model_rect,
};
use ratatui::layout::Rect;
use vt100::{MouseProtocolEncoding, MouseProtocolMode};
use weavr_types::{SessionId, SplitDir, split_border_at};

use crate::tui::hits::{self, Target};
use crate::tui::keys::{MouseButton, MouseEvent, MouseKind, TuiCommand};
use crate::tui::overlay::{Action, Page};
use crate::tui::shown::{LEAST_ROWS, Shown};

/// (`col`, `row`) moved into `area`, relative to it, as (col, row).
fn clamp_into(area: Rect, col: u16, row: u16) -> (u16, u16) {
    let col = col.clamp(area.x, (area.x + area.width).saturating_sub(1).max(area.x));
    let row = row.clamp(area.y, (area.y + area.height).saturating_sub(1).max(area.y));
    (col - area.x, row - area.y)
}

/// Whether the cell at (`row`, `col`) ends a word for a double click.
fn is_word_break(screen: &vt100::Screen, row: u16, col: u16) -> bool {
    match screen.cell(row, col) {
        None => true,
        Some(cell) if cell.is_wide_continuation() => false,
        Some(cell) => {
            let text = cell.contents();
            text.is_empty()
                || text.chars().all(char::is_whitespace)
                || text.chars().all(|c| WORD_DELIMITERS.contains(c))
        }
    }
}

/// The word around `at` (row, col) on a screen `width` columns wide (F-16).
fn word_bounds(screen: &vt100::Screen, at: (u16, u16), width: u16) -> ((u16, u16), (u16, u16)) {
    let (row, col) = at;
    if is_word_break(screen, row, col) {
        return (at, at);
    }
    let mut start = col;
    while start > 0 && !is_word_break(screen, row, start - 1) {
        start -= 1;
    }
    let mut end = col;
    while end + 1 < width && !is_word_break(screen, row, end + 1) {
        end += 1;
    }
    ((row, start), (row, end))
}

/// The whole of `row`, up to its last character (F-16).
fn line_bounds(screen: &vt100::Screen, row: u16, width: u16) -> ((u16, u16), (u16, u16)) {
    let last = (0..width)
        .rev()
        .find(|&col| {
            screen
                .cell(row, col)
                .is_some_and(|c| !c.contents().trim().is_empty())
        })
        .unwrap_or(0);
    ((row, 0), (row, last))
}

/// Encodes a mouse report for a program, or `None` when its mode does not want this event.
pub(super) fn encode_mouse(
    event: MouseEvent,
    col: u16,
    row: u16,
    mode: MouseProtocolMode,
    encoding: MouseProtocolEncoding,
) -> Option<Vec<u8>> {
    let wanted = match event.kind {
        MouseKind::Press(_) => true,
        // X10 mode (`?9`) knows only button presses.
        MouseKind::WheelUp | MouseKind::WheelDown => mode != MouseProtocolMode::Press,
        MouseKind::Release(_) => mode != MouseProtocolMode::Press,
        MouseKind::Drag(_) => matches!(
            mode,
            MouseProtocolMode::ButtonMotion | MouseProtocolMode::AnyMotion
        ),
    };
    if !wanted || mode == MouseProtocolMode::None {
        return None;
    }
    let base = |b: MouseButton| match b {
        MouseButton::Left => 0u16,
        MouseButton::Middle => 1,
        MouseButton::Right => 2,
        MouseButton::None => 3,
    };
    let mods = u16::from(event.mods);
    let (code, release) = match event.kind {
        MouseKind::Press(b) => (base(b), false),
        MouseKind::Release(b) => (base(b), true),
        MouseKind::Drag(b) => (base(b) + 32, false),
        MouseKind::WheelUp => (64, false),
        MouseKind::WheelDown => (65, false),
    };
    let (x, y) = (col + 1, row + 1);
    if encoding == MouseProtocolEncoding::Sgr {
        let end = if release { 'm' } else { 'M' };
        return Some(format!("\x1b[<{};{x};{y}{end}", code + mods).into_bytes());
    }
    // The original encoding: release as button 3, no modifiers in X10 mode, each value + 32
    // as one byte (up to 223) or, in the UTF-8 encoding (`?1005`), as one UTF-8 character.
    let mods = if mode == MouseProtocolMode::Press {
        0
    } else {
        mods
    };
    let code = if release { 3 } else { code } + mods;
    let mut out = b"\x1b[M".to_vec();
    for value in [code, x, y] {
        let value = u32::from(value) + 32;
        if encoding == MouseProtocolEncoding::Utf8 {
            let c = char::from_u32(value).filter(|_| value < 2048)?;
            let mut buf = [0u8; 4];
            out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
        } else {
            out.push(u8::try_from(value).ok()?);
        }
    }
    Some(out)
}

impl App {
    fn wants_mouse(&self, id: &SessionId) -> bool {
        self.running(id)
            .is_some_and(|s| s.parser.screen().mouse_protocol_mode() != MouseProtocolMode::None)
    }

    /// Handles one mouse report; `area` is the whole terminal (session-3 F-3–F-9).
    pub fn on_mouse(&mut self, event: MouseEvent, area: Rect) -> Vec<Effect> {
        self.on_mouse_at(event, area, std::time::Instant::now())
    }

    /// `on_mouse` for a report that arrived at `now` (double clicks are told by time).
    pub fn on_mouse_at(
        &mut self,
        event: MouseEvent,
        area: Rect,
        now: std::time::Instant,
    ) -> Vec<Effect> {
        self.event_time = now;
        let mut effects = Vec::new();
        // Nothing but the sign is drawn there: no press can be meant for anything.
        if area.height < LEAST_ROWS {
            return effects;
        }
        self.input_at(area, now);
        let press = matches!(event.kind, MouseKind::Press(_)).then_some((event.col, event.row));
        if event.kind == MouseKind::Press(MouseButton::Left) {
            let at = (event.col, event.row);
            self.press_on_top(area, at);
            if self.click_sign(area, at, &mut effects) {
                self.input_done(area, press);
                return effects;
            }
        }
        if press.is_some_and(|at| !self.press_is_meant(area, at)) {
            return effects;
        }
        if press.is_some() {
            self.line_is_left();
        }
        let effects = self.on_meant_mouse(event, area);
        self.field_again();
        self.input_done(area, press);
        effects
    }

    fn on_meant_mouse(&mut self, event: MouseEvent, area: Rect) -> Vec<Effect> {
        let mut effects = Vec::new();
        let windows = self.window_area(area);
        let at = (event.col, event.row);
        if let MouseKind::Press(button) = event.kind
            && self.prefix_armed()
            && self.press_on_sheet(button, at, area, &mut effects)
        {
            return effects;
        }
        if event.kind == MouseKind::Press(MouseButton::Left)
            && let Some(key) = self.hint_at(area, at)
        {
            let key = self.press_hint(key);
            return self.on_typed(&key, area);
        }
        if self.help {
            match event.kind {
                MouseKind::Press(_) => self.press_on_help(windows, event.col, event.row),
                MouseKind::WheelUp => self.scroll_help(windows, false, 3),
                MouseKind::WheelDown => self.scroll_help(windows, true, 3),
                MouseKind::Drag(_) | MouseKind::Release(_) => {}
            }
            return effects;
        }
        if event.kind == MouseKind::Press(MouseButton::Left)
            && self.new_pressed_again(area, at, &mut effects)
        {
            return effects;
        }
        if let Some(open) = &mut self.overlay {
            match event.kind {
                MouseKind::Press(_) => {
                    let outcome = open.click(windows, event.col, event.row);
                    self.on_outcome(outcome, area, &mut effects);
                }
                MouseKind::WheelUp => open.wheel(windows, true),
                MouseKind::WheelDown => open.wheel(windows, false),
                MouseKind::Drag(_) | MouseKind::Release(_) => {}
            }
            return effects;
        }
        match event.kind {
            MouseKind::Press(button) => self.on_press(button, event, area, &mut effects),
            MouseKind::Drag(button) => self.on_drag(button, event, area, &mut effects),
            MouseKind::Release(_) => self.on_release(event, area, &mut effects),
            MouseKind::WheelUp | MouseKind::WheelDown => self.on_wheel(event, area, &mut effects),
        }
        effects
    }

    fn on_press(
        &mut self,
        button: MouseButton,
        event: MouseEvent,
        area: Rect,
        effects: &mut Vec<Effect>,
    ) {
        let (col, row) = (event.col, event.row);
        if let Some(card) = self.card(area)
            && hits::contains(card.outer, col, row)
        {
            let hit = card.buttons.iter().find(|b| hits::contains(b.0, col, row));
            if button == MouseButton::Left
                && self.questions.settled(self.event_time)
                && let Some((_, _, target)) = hit
            {
                self.on_target(*target, area, effects);
            }
            return;
        }
        if (button == MouseButton::Left && self.press_on_offer(area, (col, row), effects))
            || self.press_on_toast(button, area, (col, row), effects)
            || self.press_on_welcome(button, area, (col, row), effects)
        {
            return;
        }
        // Right click copies a selection, like Windows Terminal does (F-14).
        if button == MouseButton::Right
            && self
                .selection
                .as_ref()
                .is_some_and(|s| self.shown_in_active_tab(&s.session))
            && let Some(text) = self.selected_text()
        {
            self.selection = None;
            self.notice = Some(Notice::Copied(text.chars().count()));
            effects.push(Effect::Copy { text });
            return;
        }
        if button == MouseButton::Middle
            && let Some(Target::Tab(index)) = self.target_at(area, col, row)
        {
            self.act(Action::CloseTab(index), area, effects);
            return;
        }
        if button == MouseButton::Right && self.open_menu(area, col, row) {
            self.selection = None;
            self.notice = None;
            self.drag = None;
            return;
        }
        if button == MouseButton::Left {
            self.selection = None;
            self.notice = None;
            self.drag = None;
            if let Some(target) = self.target_at(area, col, row) {
                // A workspace opens when it is let go: until then it may be moved.
                if let Target::Workspace(index) = target
                    && let Some(workspace) = self.workspaces.get(index)
                {
                    self.drag = Some(Drag::Workspace(workspace.path.clone(), false));
                    return;
                }
                let held = self.takes_hold_of(target);
                self.on_target(target, area, effects);
                self.drag = held;
                return;
            }
            if self.press_on_ended(area, (col, row), effects) {
                return;
            }
            if self.click_title(area, (col, row)) {
                return;
            }
            if let Some(tab) = self.layout.active()
                && self.shown_panes(area).len() > 1
            {
                let panes = self.panes(area);
                if let Some(handle) = split_border_at(tab, model_rect(panes), col, row) {
                    let at = match handle.dir() {
                        SplitDir::SideBySide => col,
                        SplitDir::Stacked => row,
                    };
                    let offset = at.saturating_sub(handle.first_end()).min(1);
                    self.drag = Some(Drag::Border(handle, offset));
                    return;
                }
            }
        }
        let Some(Shown { pane, inner, .. }) = self.pane_at(area, col, row) else {
            if button == MouseButton::Left && self.layout.active().is_none() {
                self.press_on_empty(self.panes(area), None, (col, row), area, effects);
            }
            return;
        };
        if button == MouseButton::Left {
            self.focus(pane);
        }
        let Some(session) = self.session_in(pane).cloned() else {
            // An empty pane (for example after a restart) offers what to start.
            if button == MouseButton::Left {
                self.press_on_empty(inner, Some(pane), (col, row), area, effects);
            }
            return;
        };
        if button == MouseButton::Left && self.press_on_link(&session, inner, event, effects) {
            return;
        }
        if self.wants_mouse(&session) {
            self.forward(&session, inner, event, effects);
            self.drag = Some(Drag::Program { session, inner });
        } else if button == MouseButton::Left
            && self.sessions.contains_key(&session)
            && hits::contains(inner, col, row)
        {
            let at = (row - inner.y, col - inner.x);
            let now = self.event_time;
            let count = match self.clicks {
                Some((when, cell, n))
                    if cell == (col, row)
                        && n < 3
                        && now.saturating_duration_since(when) <= MULTI_CLICK =>
                {
                    n + 1
                }
                _ => 1,
            };
            self.clicks = Some((now, (col, row), count));
            let (anchor, head) = match (count, self.sessions.get(&session)) {
                (2, Some(s)) => word_bounds(s.parser.screen(), at, inner.width),
                (3, Some(s)) => line_bounds(s.parser.screen(), at.0, inner.width),
                _ => (at, at),
            };
            self.selection = Some(Selection {
                session,
                inner,
                anchor,
                head,
            });
            self.drag = Some(if count == 1 {
                Drag::Select
            } else {
                Drag::Fixed
            });
        }
    }

    /// Opens the menu of what is under a right click; `false` when the click belongs to the
    /// program in the pane or nothing there has a menu (W-5, W-8).
    fn open_menu(&mut self, area: Rect, col: u16, row: u16) -> bool {
        let at = (col, row);
        let menu = match self.target_at(area, col, row) {
            Some(Target::Tab(index)) => Some(self.tab_menu(index, at)),
            Some(Target::Workspace(index)) => self.workspace_menu(index, at),
            Some(Target::Terminal(index) | Target::Work(index, _)) => self.terminal_menu(index, at),
            _ => self
                .pane_at(area, col, row)
                .filter(|s| {
                    // A program that asked for the mouse keeps its own right click; the
                    // pane's border still opens the menu. An agent only pastes with it,
                    // which is the menu's first line.
                    let keeps =
                        |id: &SessionId| self.wants_mouse(id) && !self.agents.follows(id.as_str());
                    !(hits::contains(s.inner, col, row)
                        && self.session_in(s.pane).is_some_and(keeps))
                })
                .map(|s| {
                    self.focus(s.pane);
                    self.pane_menu(s.pane, at)
                }),
        };
        let opened = menu.is_some();
        if opened {
            self.overlay = menu;
            self.offer_links(area, at);
        }
        opened
    }

    pub(in crate::tui) fn on_target(
        &mut self,
        target: Target,
        area: Rect,
        effects: &mut Vec<Effect>,
    ) {
        let pane_command = |pane, command| (Some(pane), command);
        let (pane, command) = match target {
            Target::Tab(index) => {
                if index != self.layout.active_tab {
                    self.layout.active_tab = index;
                    effects.push(Effect::SaveLayout);
                }
                return;
            }
            Target::EarlierTab | Target::LaterTab => {
                // The nearest tab that is not shown on that side.
                let shown = self.tab_bar(area).into_iter().filter_map(|(_, t)| match t {
                    Target::Tab(index) => Some(index),
                    _ => None,
                });
                let next = if target == Target::EarlierTab {
                    shown.min().and_then(|i| i.checked_sub(1))
                } else {
                    shown.max().map(|i| i + 1)
                };
                if let Some(index) = next.filter(|i| *i < self.layout.tabs.len()) {
                    self.layout.active_tab = index;
                    effects.push(Effect::SaveLayout);
                }
                return;
            }
            Target::Workspace(index) => {
                if let Some(workspace) = self.workspaces.get(index) {
                    self.act(Action::OpenWorkspace(workspace.path.clone()), area, effects);
                }
                return;
            }
            Target::NewWorkspace => {
                self.act(Action::NewWorkspace, area, effects);
                return;
            }
            Target::Question(button) => {
                if let Some(action) = self.on_card_button(button) {
                    self.act(action, area, effects);
                }
                return;
            }
            Target::TeamShare(index) => {
                self.on_team_share(index, effects);
                return;
            }
            Target::TeamShares => {
                self.open_page(Page::TeamShares, effects);
                return;
            }
            Target::AllWorkspaces => (None, TuiCommand::Workspaces),
            Target::Team => (None, TuiCommand::Team),
            Target::Settings => (None, TuiCommand::Settings),
            Target::Work(index, work) => {
                self.look_at_nth(index, work, effects);
                return;
            }
            Target::Terminal(index) => {
                self.go_to_nth(index, effects);
                return;
            }
            Target::MoreTerminals => {
                self.overlay = Some(self.terminal_list());
                return;
            }
            Target::PaneMenu(pane) => {
                let buttons = self.pane_buttons(area);
                let button = buttons.iter().find(|(_, t)| *t == target);
                let at = button.map_or((area.x, area.y), |(r, _)| (r.x, r.y + 1));
                self.focus(pane);
                self.overlay = Some(self.pane_menu(pane, at));
                self.offer_links(area, at);
                return;
            }
            // The search's own buttons: `on_mouse_at` has them.
            Target::Press(_) => return,
            Target::Updates => {
                self.open_updates(effects);
                return;
            }
            Target::Answering => {
                let id = self.questions.answering().map(|q| q.id.clone());
                self.read_question(id.as_deref());
                return;
            }
            Target::Answers => {
                self.open_answers(effects);
                return;
            }
            Target::Do(command) => (None, command),
            Target::NewTab => (None, TuiCommand::NewTerminal),
            Target::Commands => (None, TuiCommand::Commands),
            Target::ClosePane(pane) => pane_command(pane, TuiCommand::ClosePane),
        };
        if let Some(pane) = pane {
            self.focus(pane);
        }
        self.command(command, area, effects);
    }

    fn on_drag(
        &mut self,
        button: MouseButton,
        event: MouseEvent,
        area: Rect,
        effects: &mut Vec<Effect>,
    ) {
        let at = (event.col, event.row);
        match self.drag.clone() {
            Some(Drag::Tab(pane)) if button == MouseButton::Left => {
                self.drag_tab(pane, area, at, effects);
            }
            Some(Drag::Workspace(path, _)) if button == MouseButton::Left => {
                if self.drag_workspace(&path, area, at, effects) {
                    self.drag = Some(Drag::Workspace(path, true));
                }
            }
            Some(Drag::Border(handle, offset)) if button == MouseButton::Left => {
                self.layout.drag_split(
                    &handle,
                    event.col.saturating_sub(offset),
                    event.row.saturating_sub(offset),
                );
            }
            Some(Drag::Select) if button == MouseButton::Left => {
                if let Some(selection) = &mut self.selection {
                    let (col, row) = clamp_into(selection.inner, event.col, event.row);
                    selection.head = (row, col);
                }
            }
            Some(Drag::Program { session, inner }) => self.forward(&session, inner, event, effects),
            _ => {}
        }
    }

    fn on_release(&mut self, event: MouseEvent, area: Rect, effects: &mut Vec<Effect>) {
        match self.drag.take() {
            Some(Drag::Tab(_)) => {}
            Some(Drag::Workspace(path, moved)) => {
                let over = self.target_at(area, event.col, event.row);
                if let Some(Target::Workspace(index)) = over.filter(|_| !moved)
                    && self.workspaces.get(index).is_some_and(|w| w.path == path)
                {
                    self.act(Action::OpenWorkspace(path), area, effects);
                }
            }
            Some(Drag::Border(..)) => effects.push(Effect::SaveLayout),
            Some(Drag::Select) => {
                if let Some(selection) = &mut self.selection {
                    let (col, row) = clamp_into(selection.inner, event.col, event.row);
                    selection.head = (row, col);
                }
                if let Some(Selection { session, inner, .. }) = &self.selection
                    && self.selected_text().is_none()
                {
                    let (session, inner) = (session.clone(), *inner);
                    self.explain_link(&session, inner, (event.col, event.row));
                }
                let text = self.selected_text();
                if text.is_some() {
                    // A drag is not the first click of a double click.
                    self.clicks = None;
                }
                match text {
                    Some(text) if !text.is_empty() => {
                        self.notice = Some(Notice::Copied(text.chars().count()));
                        effects.push(Effect::Copy { text });
                    }
                    _ => self.selection = None,
                }
            }
            Some(Drag::Fixed) => match self.selection_text() {
                // A double click on blank space must not empty the clipboard.
                Some(text) if !text.is_empty() => {
                    self.notice = Some(Notice::Copied(text.chars().count()));
                    effects.push(Effect::Copy { text });
                }
                _ => self.selection = None,
            },
            Some(Drag::Program { session, inner }) => {
                self.forward(&session, inner, event, effects);
            }
            None => {}
        }
    }

    /// The text of the current selection; `None` when it is a single click.
    fn selected_text(&self) -> Option<String> {
        let selection = self.selection.as_ref()?;
        if selection.anchor == selection.head {
            return None;
        }
        self.selection_text()
    }

    /// The text of the current selection, also when it is one cell (a one-letter word).
    pub(super) fn selection_text(&self) -> Option<String> {
        let selection = self.selection.as_ref()?;
        let session = self.sessions.get(&selection.session)?;
        let ((r1, c1), (r2, c2)) = selection.ordered();
        let screen = session.parser.screen();
        // The selection may be older than the screen's size: never read outside it.
        let (rows, cols) = screen.size();
        let (last_row, last_col) = (rows.get() - 1, cols.get() - 1);
        let (r1, r2) = (r1.min(last_row), r2.min(last_row));
        let (mut c1, c2) = (c1.min(last_col), c2.min(last_col));
        // Starting on the right half of a wide character still copies that character.
        if c1 > 0
            && screen
                .cell(r1, c1)
                .is_some_and(vt100::Cell::is_wide_continuation)
        {
            c1 -= 1;
        }
        let text = screen.contents_between(r1, c1, r2, c2 + 1);
        // Like terminals do, spaces at line ends are not copied (programs often paint them).
        let lines: Vec<&str> = text.split('\n').map(|l| l.trim_end_matches(' ')).collect();
        Some(lines.join("\n").trim_end_matches('\n').to_owned())
    }

    fn on_wheel(&mut self, event: MouseEvent, area: Rect, effects: &mut Vec<Effect>) {
        let Some(Shown { pane, inner, .. }) = self.pane_at(area, event.col, event.row) else {
            return;
        };
        let Some(id) = self.session_in(pane).cloned() else {
            return;
        };
        if self.wants_mouse(&id) {
            self.forward(&id, inner, event, effects);
            return;
        }
        let up = event.kind == MouseKind::WheelUp;
        let Some(session) = self.sessions.get_mut(&id) else {
            return;
        };
        let screen = session.parser.screen();
        if screen.alternate_screen() {
            if session.ended.is_none() {
                let key: &[u8] = match (screen.application_cursor(), up) {
                    (true, true) => b"\x1bOA",
                    (true, false) => b"\x1bOB",
                    (false, true) => b"\x1b[A",
                    (false, false) => b"\x1b[B",
                };
                effects.push(Effect::Input {
                    session: id,
                    bytes: key.repeat(WHEEL_LINES),
                });
            }
            return;
        }
        let now = screen.scrollback();
        let next = if up {
            now + WHEEL_LINES
        } else {
            now.saturating_sub(WHEEL_LINES)
        };
        session.parser.screen_mut().set_scrollback(next);
        self.selection = None;
    }

    /// Sends `event` to the program in a pane, in the pane's coordinates and the encoding and
    /// mode the program asked for (F-9).
    fn forward(&self, id: &SessionId, inner: Rect, event: MouseEvent, effects: &mut Vec<Effect>) {
        let Some(session) = self.running(id) else {
            return;
        };
        let screen = session.parser.screen();
        let (col, row) = clamp_into(inner, event.col, event.row);
        if let Some(bytes) = encode_mouse(
            event,
            col,
            row,
            screen.mouse_protocol_mode(),
            screen.mouse_protocol_encoding(),
        ) {
            effects.push(Effect::Input {
                session: id.clone(),
                bytes,
            });
        }
    }
}
