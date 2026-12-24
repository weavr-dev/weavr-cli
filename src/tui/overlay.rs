//! Windows drawn over the panes: menus, lists and one-line text fields (session-4 W-5, W-7).
//! While one is open it gets every key and click, and nothing reaches a session.

use std::path::PathBuf;

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::Line;
use ratatui::widgets::{Block, Clear, Paragraph};
use weavr_types::{PaneId, SessionId};

use super::field::Field;
use super::folders::{Completion, Inside, Kind, Picker, Row};
use super::form::Form;
use super::hits::{contains, width};
use super::keys::{KeyInput, TuiCommand};
use super::launch::{Launcher, What, Where};
use super::meant::Spot;
use super::palette::Palette;
use super::pasting::Pasted;
use super::questions::Decision;
use super::sharing::Choice;
use super::theme::Theme;
use crate::ipc::ShareWhat;
use crate::team::{ShownTeam, TeamShare};

/// Widest a centred window gets, border included.
const MAX_WIDTH: u16 = 72;
/// The widest window with the output of a program.
const WIDE: u16 = 120;
const MIN_WIDTH: u16 = 44;
/// Closes a window; the same sign as a pane has.
pub(super) const CLOSE: &str = "[x]";
/// Rows of the list under the folder field.
const LIST_ROWS: u16 = 14;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    Enter,
    Esc,
    Tab,
    Backspace,
    Delete,
    PageUp,
    PageDown,
    /// Ctrl+U: empties the field, as shells do with the line.
    Clear,
    Char(char),
}

impl Key {
    /// What a terminal sends for it, for the few that a hint can stand for.
    fn sent(self) -> &'static [u8] {
        match self {
            Key::Enter => b"\r",
            Key::Esc => b"\x1b",
            Key::Tab => b"\t",
            Key::Down => b"\x1b[B",
            Key::Char(' ') => b" ",
            _ => b"",
        }
    }

    /// The key as input of the interface.
    pub(super) fn typed(self) -> KeyInput {
        KeyInput::Forward(self.sent().to_vec())
    }
}

/// What stands between two hints in a row of them.
pub(super) const HINT_GAP: &str = "   ";

/// The key a hint such as `Enter accept` begins with, when a click on it can stand for it.
pub(super) fn hint_key(hint: &str) -> Option<Key> {
    match hint.split(' ').next()? {
        "Enter" => Some(Key::Enter),
        "Esc" => Some(Key::Esc),
        "Tab" => Some(Key::Tab),
        "Space" => Some(Key::Char(' ')),
        _ => None,
    }
}

/// The key of the hint that is `col` columns into the row `hints`.
pub(super) fn key_in(hints: &str, col: u16) -> Option<Key> {
    let mut from = 0;
    for hint in hints.split(HINT_GAP) {
        let to = from + width(hint);
        if (from..to).contains(&col) {
            return hint_key(hint);
        }
        from = to + width(HINT_GAP);
    }
    None
}

/// The keys in terminal input. Escape sequences this interface does not use are dropped whole.
pub fn decode(bytes: &[u8]) -> Vec<Key> {
    let text = String::from_utf8_lossy(bytes);
    let mut chars = text.chars().peekable();
    let mut keys = Vec::new();
    while let Some(c) = chars.next() {
        let key = match c {
            '\r' | '\n' => Key::Enter,
            '\t' => Key::Tab,
            '\u{8}' | '\u{7f}' => Key::Backspace,
            '\u{15}' => Key::Clear,
            '\u{1b}' => match chars.next_if(|c| *c == '[' || *c == 'O') {
                None => Key::Esc,
                Some(_) => {
                    let mut number = String::new();
                    let end = loop {
                        match chars.next() {
                            Some(c) if c.is_ascii_digit() || c == ';' => number.push(c),
                            other => break other,
                        }
                    };
                    match (end, number.as_str()) {
                        (Some('A'), _) => Key::Up,
                        (Some('B'), _) => Key::Down,
                        (Some('C'), _) => Key::Right,
                        (Some('D'), _) => Key::Left,
                        (Some('H'), _) | (Some('~'), "1") => Key::Home,
                        (Some('F'), _) | (Some('~'), "4") => Key::End,
                        (Some('~'), "3") => Key::Delete,
                        (Some('~'), "5") => Key::PageUp,
                        (Some('~'), "6") => Key::PageDown,
                        _ => continue,
                    }
                }
            },
            c if c.is_control() => continue,
            c => Key::Char(c),
        };
        keys.push(key);
    }
    keys
}

/// A window whose content follows the interface's state (`panels`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Team,
    Settings,
    /// The colours by name.
    Colours,
    Integrations,
    Question,
    /// Sharing: the window, and the people when they are many.
    Share,
    ShareWho,
    /// What is shared in the team.
    TeamShares,
    /// The questions this computer sent, and one of them.
    Asked,
    Answer,
    /// What an agent runs in the background.
    Work,
    /// Remote access for the person's own browsers, and pairing one.
    Browsers,
    PairBrowser,
    /// The menu of the sign that a browser is connected.
    Connected,
}

/// What a chosen menu item does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Dismiss,
    /// Install or remove the skill that teaches AI tools to use Weavr.
    Skill {
        install: bool,
    },
    OpenPage(Page),
    Copy(String),
    /// Open an address in the browser.
    Browse(String),
    /// The same for one that stands in a terminal.
    OpenLink(String),
    Connect,
    CancelLogin,
    AskServer,
    LoadTeam,
    UseTeam(String),
    AskTeamName,
    AskJoinCode,
    AskInvite(ShownTeam),
    OpenInvite(ShownTeam),
    SetTheme(&'static str),
    SetLanguage(&'static str),
    ToggleSound,
    ToggleMessages,
    /// What the owner decided about a teammate's question.
    Decide(String, Decision),
    /// The owner writes the answer to this question.
    OwnAnswer(String),
    /// Puts a question aside until something new happens.
    Later(String),
    /// A question to the agent in a teammate's terminal.
    AskTeammate(TeamShare),
    ReadAnswer(String),
    /// The field with a question that could not be sent.
    OpenUnsent(u64),
    /// Takes a question back that has no answer yet.
    TakeBack(String),
    /// The share window for these places, narrowest first.
    OpenShare(Vec<(ShareWhat, String)>),
    Choose(Choice),
    ShareNow,
    /// Takes a grant back; `about` says which one.
    StopSharing {
        grant: String,
        about: String,
    },
    TurnBrowsersOn,
    /// Something about Weavr's own updates.
    Update(super::updates::UpdateAsk),
    TurnBrowsersOff,
    PairBrowser,
    CopyPairCode,
    /// Asks first.
    AskForgetBrowser {
        id: String,
        name: String,
    },
    ForgetBrowser(String),
    Paste(SessionId),
    /// Pastes this text, which has line breaks; asked before.
    PasteLines(SessionId, Pasted),
    /// Asks before ending the tab's sessions; then ends these and closes the tab.
    /// Ends these programs and closes what they are in.
    EndAndClose(super::closing::Closing, Vec<SessionId>),
    /// Closes it; its programs go on.
    ToBackground(super::closing::Closing),
    /// Undoes the last closing.
    TakeBackClosed,
    ToggleAskClosing,
    ToggleGoingOn,
    /// The service ends and starts again, in the version that is installed now.
    RestartWeavr,
    SplitSide(PaneId),
    SplitStacked(PaneId),
    ClosePane(PaneId),
    NewTab,
    /// Asks what to start beside a pane.
    NewTerminal(PaneId),
    Start(What, Where),
    /// Starts in a pane again what ended there.
    Restart(PaneId),
    /// The same with the conversation it had.
    Continue(PaneId),
    /// Goes on with every tool that was open here when the service ended.
    ContinueAll,
    ChooseToContinue,
    /// Every tab in which nothing runs.
    CloseEndedTabs,
    NoneContinues,
    /// Puts the line that offers the skill away until Weavr is opened again.
    TeachLater,
    RenameTab(usize),
    CloseTab(usize),
    /// Puts the tab at the first place at the second.
    MoveTab(usize, usize),
    MoveWorkspace(PathBuf, usize),
    ShowSession(SessionId),
    RenameSession(SessionId),
    /// Says what the session is for (`session-5`).
    DescribeSession(SessionId),
    /// Asks first (W-6).
    AskTerminate(SessionId),
    Terminate(SessionId),
    /// A command, as its key gives it.
    Do(TuiCommand),
    /// Goes to a terminal, in whichever workspace it is.
    GoTo(SessionId),
    GoToTab(usize),
    /// Opens the window of an agent's background work, or goes to its terminal.
    LookAt(SessionId, weavr_types::Child),
    ToggleF1,
    /// Whether agents without the Weavr skill are offered it.
    ToggleSkillOffer,
    /// Weavr's own version, in the settings.
    ShowUpdates,
    /// What the mouse does, in the help.
    MouseHelp,
    /// Who decides how the text looks.
    FontHelp,
    OpenWorkspace(PathBuf),
    NewWorkspace,
    RenameWorkspace(PathBuf),
    ForgetWorkspace(PathBuf),
}

/// What a text field's value is for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Purpose {
    SessionName(SessionId),
    SessionDescription(SessionId),
    TabName(usize),
    WorkspaceName(PathBuf),
    Folder,
    Server,
    TeamName,
    JoinCode,
    InviteLogin(ShownTeam),
    OwnAnswer(String),
    Ask(Box<TeamShare>),
}

impl Purpose {
    /// Whoever opens the field mostly wants another value, not a longer one.
    fn is_replaced(&self) -> bool {
        use Purpose::{SessionDescription, SessionName, TabName, WorkspaceName};
        matches!(
            self,
            SessionName(_)
                | SessionDescription(_)
                | TabName(_)
                | WorkspaceName(_)
                | Purpose::Server
        )
    }

    /// Its value is a message to somebody: pasted line breaks belong to it.
    pub(super) fn is_message(&self) -> bool {
        matches!(self, Purpose::OwnAnswer(_) | Purpose::Ask(_))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub label: String,
    pub action: Action,
    /// The current choice, for example the open workspace.
    pub marked: bool,
    /// A line above it sets it apart.
    pub rule: bool,
}

impl Item {
    pub fn new(label: String, action: Action) -> Item {
        Item {
            label,
            action,
            marked: false,
            rule: false,
        }
    }

    pub fn marked(self, marked: bool) -> Item {
        Item { marked, ..self }
    }

    pub fn apart(self) -> Item {
        Item { rule: true, ..self }
    }
}

/// A menu at the mouse, or a centred window with text and choices.
#[derive(Clone, PartialEq, Eq, Default)]
pub struct Panel {
    pub page: Option<Page>,
    /// Where the menu was asked for; centred without one.
    pub at: Option<(u16, u16)>,
    pub title: String,
    pub lines: Vec<String>,
    pub items: Vec<Item>,
    pub selected: usize,
    /// Rows of the text scrolled past, when it does not fit; past its end it stays at the end
    /// when more is added.
    pub scroll: usize,
    /// Takes the width there is: for the output of programs.
    pub wide: bool,
}

/// Leaves out the text: it can be a pairing code.
impl std::fmt::Debug for Panel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Panel")
            .field("page", &self.page)
            .field("title", &self.title)
            .field("items", &self.items)
            .field("selected", &self.selected)
            .finish_non_exhaustive()
    }
}

/// A one-line text field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Input {
    pub title: String,
    pub hint: String,
    pub purpose: Purpose,
    /// Why the last value was not accepted.
    pub error: Option<String>,
    field: Field,
    /// What the field held at first.
    began: String,
    /// What Enter and Esc do, for the mouse.
    buttons: [String; 2],
    /// The list under a folder field, and what it says while it is looked for.
    picker: Option<(Picker, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Overlay {
    Panel(Panel),
    Input(Input),
    /// The command list.
    Palette(Palette),
    /// What to start, and where.
    Launcher(Launcher),
    /// Values that are changed in place.
    Form(Form),
}

/// What a key or click did to a window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Stay,
    Close,
    Run(Action),
    Submit(Purpose, String),
    /// Tab in the folder field, which holds this.
    Complete(String),
}

/// Where a panel's parts are; the view and the mouse both read it.
pub struct PanelRects {
    pub outer: Rect,
    /// Wrapped text and its rows.
    pub lines: Vec<(Rect, String)>,
    /// Visible items by index.
    pub items: Vec<(Rect, usize)>,
    /// The lines between groups of items.
    pub rules: Vec<Rect>,
    /// Rows of text shown at once, and how far they can scroll.
    page: usize,
    furthest: usize,
}

pub(super) fn centred(area: Rect, width: u16, height: u16) -> Rect {
    let (width, height) = (width.min(area.width), height.min(area.height));
    Rect {
        x: area.x + (area.width - width) / 2,
        y: area.y + (area.height - height) / 2,
        width,
        height,
    }
}

/// `text` in rows of at most `limit` columns, broken at spaces; a longer word is cut.
pub(super) fn wrap(text: &str, limit: u16) -> Vec<String> {
    let limit = limit.max(1);
    let mut rows = vec![String::new()];
    let fits = |s: &str| width(s) <= limit;
    for word in text.split(' ') {
        let row = rows.last_mut().map(std::mem::take).unwrap_or_default();
        let joined = if row.is_empty() {
            word.to_owned()
        } else {
            format!("{row} {word}")
        };
        if fits(&joined) {
            if let Some(last) = rows.last_mut() {
                *last = joined;
            }
            continue;
        }
        if row.is_empty() {
            rows.pop();
        } else if let Some(last) = rows.last_mut() {
            *last = row;
        }
        let mut part = String::new();
        for c in word.chars() {
            part.push(c);
            if !fits(&part) {
                part.pop();
                rows.push(std::mem::take(&mut part));
                part.push(c);
            }
        }
        rows.push(part);
    }
    rows
}

pub(super) fn title(text: &str, theme: &Theme) -> Line<'static> {
    let style = Style::default().fg(theme.text);
    Line::styled(format!(" {text} "), style.add_modifier(Modifier::BOLD))
}

/// A row of a list; the chosen one has `›` before it, not only another colour.
pub(super) fn draw_row(
    frame: &mut Frame<'_>,
    rect: Rect,
    label: &str,
    chosen: bool,
    theme: &Theme,
) {
    let sign = if chosen { '›' } else { ' ' };
    let mut line = Line::from(format!("{sign}{label}"));
    let fill = usize::from(rect.width).saturating_sub(line.width());
    line.push_span(" ".repeat(fill));
    if chosen {
        line = line.style(theme.selected());
    }
    frame.render_widget(Paragraph::new(line), rect);
}

impl Panel {
    pub fn rects(&self, area: Rect) -> PanelRects {
        let widest = self
            .items
            .iter()
            .map(|i| width(&i.label) + 3)
            .chain([width(&self.title) + 2])
            .max()
            .unwrap_or(0);
        let text = self.lines.iter().map(|l| width(l) + 2).max().unwrap_or(0);
        let wanted = widest.max(text) + 2;
        let wanted = match self.at {
            Some(_) => wanted.min(MAX_WIDTH.max(widest + 2)),
            None if self.wide => WIDE.min(area.width.saturating_sub(4)),
            None => wanted.clamp(MIN_WIDTH, MAX_WIDTH),
        };
        let outer_width = wanted.min(area.width);
        let inner_width = outer_width.saturating_sub(2);
        let mut lines: Vec<String> = self
            .lines
            .iter()
            .flat_map(|l| wrap(l, inner_width.saturating_sub(2)))
            .collect();
        if !lines.is_empty() && !self.items.is_empty() {
            lines.push(String::new());
        }
        let count = |n: usize| u16::try_from(n).unwrap_or(u16::MAX);
        // An item by its index, or a line.
        let mut listed: Vec<Option<usize>> = Vec::new();
        for (index, item) in self.items.iter().enumerate() {
            listed.extend((item.rule && index > 0).then_some(None));
            listed.push(Some(index));
        }
        if lines.len() + listed.len() + 2 > usize::from(area.height) {
            listed.retain(Option::is_some);
        }
        let height = count(lines.len() + listed.len()).saturating_add(2);
        let outer = match self.at {
            None => centred(area, outer_width, height),
            Some((col, row)) => {
                let height = height.min(area.height);
                Rect {
                    x: col.min(area.x + area.width - outer_width),
                    y: row.min(area.y + area.height - height),
                    width: outer_width,
                    height,
                }
            }
        };
        let rows = usize::from(outer.height.saturating_sub(2));
        // The choices matter more than the text when the terminal is short.
        let item_rows = listed.len().min(rows);
        let line_rows = lines.len().min(rows - item_rows);
        // Text that does not fit scrolls; its last row says how much more there is.
        let page = if lines.len() > line_rows {
            line_rows.saturating_sub(1)
        } else {
            line_rows
        };
        let furthest = lines.len() - page.min(lines.len());
        let scroll = self.scroll.min(furthest);
        if furthest > 0 {
            let more = format!("↑ {scroll}  ↓ {}", furthest - scroll);
            lines = lines.into_iter().skip(scroll).take(page).collect();
            lines.push(more);
        }
        let chosen = listed.iter().position(|i| *i == Some(self.selected));
        let first = (chosen.unwrap_or(0) + 1).saturating_sub(item_rows);
        let shown = listed.iter().skip(first).take(item_rows).enumerate();
        let shown = shown.map(|(i, item)| (i, *item));
        let row_at = |offset: usize| Rect {
            x: outer.x + 1,
            y: outer.y + 1 + count(offset),
            width: inner_width,
            height: 1,
        };
        PanelRects {
            outer,
            lines: lines
                .into_iter()
                .take(line_rows)
                .enumerate()
                .map(|(i, l)| (row_at(i), l))
                .collect(),
            rules: (shown.clone())
                .filter(|(_, item)| item.is_none())
                .map(|(i, _)| row_at(line_rows + i))
                .collect(),
            items: shown
                .filter_map(|(i, item)| Some((row_at(line_rows + i), item?)))
                .collect(),
            page,
            furthest,
        }
    }

    /// Moves the text by `rows`; `false` when all of it is shown.
    fn scroll(&mut self, area: Rect, down: bool, rows: Option<usize>) -> bool {
        let shown = self.rects(area);
        let rows = rows.unwrap_or(shown.page.max(1));
        let from = self.scroll.min(shown.furthest);
        self.scroll = if down && shown.furthest > 0 && from + rows >= shown.furthest {
            usize::MAX
        } else if down {
            from.saturating_add(rows).min(shown.furthest)
        } else {
            from.saturating_sub(rows)
        };
        shown.furthest > 0
    }

    fn step(&mut self, down: bool) {
        let count = self.items.len();
        if count > 0 {
            self.selected = (self.selected + if down { 1 } else { count - 1 }) % count;
        }
    }

    fn choose(&self, index: usize) -> Outcome {
        self.items
            .get(index)
            .map_or(Outcome::Close, |i| Outcome::Run(i.action.clone()))
    }
}

impl Input {
    pub fn new(title: String, hint: String, purpose: Purpose, text: &str) -> Input {
        Input {
            title,
            hint,
            error: None,
            field: match purpose.is_replaced() {
                true => Field::chosen(text),
                false => Field::new(text),
            },
            purpose,
            began: text.to_owned(),
            buttons: Default::default(),
            picker: None,
        }
    }

    /// The buttons under the field.
    pub fn with_buttons(self, accept: String, cancel: String) -> Input {
        Input {
            buttons: [accept, cancel],
            ..self
        }
    }

    pub fn value(&self) -> String {
        self.field.value()
    }

    /// Inserts at the cursor; line breaks and other controls are left out.
    pub fn insert(&mut self, text: &str) {
        self.field.insert(text);
        self.error = None;
        self.changed();
    }

    /// Whether something was typed that must not be lost.
    pub(super) fn is_changed(&self) -> bool {
        self.value() != self.began
    }

    /// Gives the field a list of folders under it; `looking` is shown until it arrives.
    pub fn offer_folders(&mut self, looking: String) {
        self.picker = Some((Picker::new(&self.value()), looking));
    }

    pub fn projects_found(&mut self, list: Vec<PathBuf>, home: Option<PathBuf>) {
        let typed = self.value();
        if let Some((picker, _)) = &mut self.picker {
            picker.found(list, home, &typed);
        }
    }

    /// The folder to look into for the list, once for each.
    pub fn folder_wanted(&mut self) -> Option<String> {
        let typed = self.value();
        self.picker.as_mut()?.0.wanted(&typed)
    }

    pub fn folder_seen(&mut self, inside: Inside) {
        let typed = self.value();
        if let Some((picker, _)) = &mut self.picker {
            picker.looked_into(inside, &typed);
        }
    }

    /// Puts the row's path in the field, which lists what is in it.
    fn go_into(&mut self, row: &Row) -> Outcome {
        self.completed(Completion {
            text: row.value.clone(),
            candidates: Vec::new(),
        });
        Outcome::Stay
    }

    pub fn completed(&mut self, done: Completion) {
        if done.text != self.value() {
            self.field = Field::new(&done.text);
            self.error = None;
            self.changed();
        }
        if let Some((picker, _)) = &mut self.picker
            && !done.candidates.is_empty()
        {
            picker.candidates(done.candidates);
        }
    }

    fn changed(&mut self) {
        let typed = self.value();
        if let Some((picker, _)) = &mut self.picker {
            picker.filter(&typed);
        }
    }

    /// Tab: a picked row goes into the field; otherwise the typed path is completed.
    fn tab(&mut self) -> Outcome {
        let Some((picker, _)) = &self.picker else {
            return Outcome::Stay;
        };
        match picker.picked().cloned() {
            Some(row) => self.go_into(&row),
            None => Outcome::Complete(self.value()),
        }
    }

    /// Enter opens the picked row, or else what is typed; on `..` it goes there.
    fn enter(&mut self) -> Outcome {
        let picked = self.picker.as_ref().and_then(|(p, _)| p.picked().cloned());
        match picked {
            Some(row) if row.kind == Kind::Up => self.go_into(&row),
            Some(row) => Outcome::Submit(self.purpose.clone(), row.value),
            None => Outcome::Submit(self.purpose.clone(), self.value()),
        }
    }

    /// A click opens a project and looks into a folder.
    fn click_row(&mut self, index: usize) -> Outcome {
        let row = self.picker.as_ref().and_then(|(p, _)| p.rows.get(index));
        match row.cloned() {
            None => Outcome::Stay,
            Some(row) if row.kind == Kind::Project => {
                Outcome::Submit(self.purpose.clone(), row.value)
            }
            Some(row) => self.go_into(&row),
        }
    }

    /// Whether Enter takes a row of the list instead of what is typed.
    pub(super) fn has_picked(&self) -> bool {
        let picker = self.picker.as_ref();
        picker.is_some_and(|(picker, _)| picker.picked().is_some())
    }

    pub(super) fn spots(&self, area: Rect) -> Vec<Spot> {
        let buttons = self.button_rects(area).into_iter();
        let buttons = buttons.map(|(place, _, key)| (place, format!("{key:?}")));
        let picker = self.picker.as_ref().map(|(picker, _)| picker);
        let rows = self.rows(area).into_iter().filter_map(|(place, index)| {
            let row = picker?.rows.get(index)?;
            Some((place, format!("{:?} {}", row.kind, row.value)))
        });
        let spot = |(place, name): (Rect, String)| {
            let does = name.clone();
            Spot { place, name, does }
        };
        buttons.chain(rows).map(spot).collect()
    }

    /// The rows the list has room for.
    fn room(&self, area: Rect) -> usize {
        usize::from(self.rect(area).height.saturating_sub(6))
    }

    fn rect(&self, area: Rect) -> Rect {
        let list = if self.picker.is_some() { LIST_ROWS } else { 0 };
        centred(area, MAX_WIDTH, 6 + list)
    }

    /// The buttons with the key each stands for, in the last row inside the border.
    fn button_rects(&self, area: Rect) -> Vec<(Rect, &str, Key)> {
        let outer = self.rect(area);
        if outer.height < 4 {
            return Vec::new();
        }
        let mut x = outer.x + 2;
        let end = outer.right().saturating_sub(1);
        let each = self.buttons.iter().zip([Key::Enter, Key::Esc]);
        each.filter_map(|(label, key)| {
            let rect = Rect::new(x, outer.bottom() - 2, width(label), 1);
            x = rect.right() + 2;
            (rect.width > 0 && rect.right() <= end).then_some((rect, label.as_str(), key))
        })
        .collect()
    }

    /// The visible rows of the list by index, under the field and the two rows of the hint.
    fn rows(&self, area: Rect) -> Vec<(Rect, usize)> {
        let Some((picker, _)) = &self.picker else {
            return Vec::new();
        };
        let outer = self.rect(area);
        picker
            .in_sight(self.room(area))
            .zip(outer.y + 4..)
            .map(|(row, y)| {
                let rect = Rect::new(outer.x + 1, y, outer.width.saturating_sub(2), 1);
                (rect, row)
            })
            .collect()
    }
}

impl Overlay {
    pub fn title(&self) -> &str {
        match self {
            Overlay::Panel(panel) => &panel.title,
            Overlay::Input(input) => &input.title,
            Overlay::Palette(palette) => palette.title(),
            Overlay::Launcher(launcher) => launcher.title(),
            Overlay::Form(form) => &form.title,
        }
    }

    /// The frame of a window; a menu and a field have no `[x]`: a click beside them or a button
    /// does it.
    fn frame(&self, area: Rect) -> Option<Rect> {
        match self {
            Overlay::Panel(panel) if panel.at.is_none() => Some(panel.rects(area).outer),
            Overlay::Panel(_) | Overlay::Input(_) => None,
            Overlay::Palette(palette) => Some(palette.outer(area)),
            Overlay::Launcher(launcher) => Some(launcher.outer(area)),
            Overlay::Form(form) => Some(form.outer(area)),
        }
    }

    /// Where the window's `[x]` is, and whether its title reaches there.
    fn close_button(&self, area: Rect) -> Option<(Rect, bool)> {
        let outer = self.frame(area)?;
        let wide = width(CLOSE);
        let x = outer.right().checked_sub(1 + wide)?;
        let long = outer.x + 3 + width(self.title()) > x;
        (x > outer.x + 4).then(|| (Rect::new(x, outer.y, wide, 1), long))
    }

    pub fn key(&mut self, key: Key, area: Rect) -> Outcome {
        match self {
            Overlay::Palette(palette) => return palette.key(key, area),
            Overlay::Launcher(launcher) => return launcher.key(key),
            Overlay::Form(form) => return form.key(key, area),
            Overlay::Panel(panel) => match key {
                Key::Up => panel.step(false),
                Key::Down | Key::Tab => panel.step(true),
                Key::PageUp | Key::PageDown => {
                    panel.scroll(area, key == Key::PageDown, None);
                }
                Key::Enter => return panel.choose(panel.selected),
                Key::Esc => return Outcome::Close,
                _ => {}
            },
            Overlay::Input(input) => match key {
                Key::Esc => return Outcome::Close,
                Key::Enter => return input.enter(),
                Key::Tab => return input.tab(),
                Key::Up | Key::Down => {
                    // No row is picked that a short terminal cannot show.
                    let listed = input.rect(area).height > 6;
                    if let Some((picker, _)) = input.picker.as_mut().filter(|_| listed) {
                        picker.step(key == Key::Down);
                        input.error = None;
                    }
                }
                Key::Char(c) => input.insert(c.encode_utf8(&mut [0; 4])),
                key => {
                    if input.field.key(key) {
                        input.changed();
                    }
                }
            },
        }
        Outcome::Stay
    }

    /// Scrolls text that does not fit; otherwise moves the choice.
    pub fn wheel(&mut self, area: Rect, up: bool) {
        match self {
            Overlay::Panel(panel) => {
                if !panel.scroll(area, !up, Some(3)) {
                    panel.step(!up);
                }
            }
            Overlay::Palette(palette) => palette.wheel(up),
            Overlay::Launcher(launcher) => launcher.wheel(up),
            Overlay::Form(form) => form.wheel(up),
            Overlay::Input(input) => {
                let room = input.room(area);
                if let Some((picker, _)) = &mut input.picker {
                    picker.wheel(up, room);
                }
            }
        }
    }

    pub fn click(&mut self, area: Rect, col: u16, row: u16) -> Outcome {
        let close = self.close_button(area);
        if close.is_some_and(|(r, _)| contains(r, col, row)) {
            return Outcome::Close;
        }
        match self {
            Overlay::Panel(panel) => {
                let rects = panel.rects(area);
                let hit = rects.items.iter().find(|(r, _)| contains(*r, col, row));
                match hit {
                    Some((_, index)) => {
                        // The window may stay: then this is the row that was chosen.
                        panel.selected = *index;
                        panel.choose(*index)
                    }
                    None if contains(rects.outer, col, row) => Outcome::Stay,
                    None => Outcome::Close,
                }
            }
            Overlay::Input(input) if contains(input.rect(area), col, row) => {
                let buttons = input.button_rects(area);
                let pressed = buttons.iter().find(|(r, ..)| contains(*r, col, row));
                if let Some(key) = pressed.map(|(.., key)| *key) {
                    return self.key(key, area);
                }
                let rows = input.rows(area);
                let hit = rows.iter().find(|(r, _)| contains(*r, col, row));
                hit.map_or(Outcome::Stay, |(_, i)| input.click_row(*i))
            }
            // A click beside it must not throw away what was typed.
            Overlay::Input(input) if input.is_changed() => Outcome::Stay,
            Overlay::Input(_) => Outcome::Close,
            Overlay::Palette(palette) => palette.click(area, col, row),
            Overlay::Launcher(launcher) => launcher.click(area, col, row),
            Overlay::Form(form) => form.click(area, col, row),
        }
    }

    pub fn render(&self, frame: &mut Frame<'_>, area: Rect, theme: &Theme) {
        self.render_window(frame, area, theme);
        if let Some((rect, long)) = self.close_button(area) {
            if long {
                let cut = Rect::new(rect.x - 2, rect.y, 2, 1);
                frame.render_widget(Paragraph::new("… "), cut);
            }
            frame.render_widget(Paragraph::new(CLOSE).style(theme.accent()), rect);
        }
    }

    fn render_window(&self, frame: &mut Frame<'_>, area: Rect, theme: &Theme) {
        match self {
            Overlay::Palette(palette) => palette.render(frame, area, theme),
            Overlay::Launcher(launcher) => launcher.render(frame, area, theme),
            Overlay::Form(form) => form.render(frame, area, theme),
            Overlay::Panel(panel) => {
                let rects = panel.rects(area);
                frame.render_widget(Clear, rects.outer);
                let mut block = Block::bordered().border_style(theme.focus());
                if !panel.title.is_empty() {
                    block = block.title(title(&panel.title, theme));
                }
                frame.render_widget(block.style(theme.raised()), rects.outer);
                for (rect, line) in rects.lines {
                    frame.render_widget(Paragraph::new(format!(" {line}")), rect);
                }
                for rect in rects.rules {
                    let rule = "─".repeat(usize::from(rect.width));
                    frame.render_widget(Paragraph::new(rule).style(theme.border()), rect);
                }
                for (rect, index) in rects.items {
                    let item = &panel.items[index];
                    let mark = if item.marked { '•' } else { ' ' };
                    let label = format!("{mark}{}", item.label);
                    draw_row(frame, rect, &label, index == panel.selected, theme);
                }
            }
            Overlay::Input(input) => {
                let rect = input.rect(area);
                frame.render_widget(Clear, rect);
                let block = Block::bordered()
                    .title(title(&input.title, theme))
                    .border_style(theme.focus());
                let inner = block.inner(rect);
                frame.render_widget(block.style(theme.raised()), rect);
                let row = |y: u16| Rect {
                    x: inner.x + 1,
                    y: inner.y + y,
                    width: inner.width.saturating_sub(2),
                    height: u16::from(y < inner.height),
                };
                let style = Style::default().add_modifier(Modifier::UNDERLINED);
                input.field.draw(frame, row(0), style);
                let (text, style) = match &input.error {
                    Some(error) => (error, theme.warning()),
                    None => (&input.hint, theme.muted()),
                };
                frame.render_widget(
                    Paragraph::new(text.as_str())
                        .wrap(ratatui::widgets::Wrap { trim: true })
                        .style(style),
                    Rect {
                        height: inner.height.saturating_sub(2).min(2),
                        ..row(1)
                    },
                );
                for (rect, label, _) in input.button_rects(area) {
                    let button = Paragraph::new(label).style(theme.accent_fill());
                    frame.render_widget(button, rect);
                }
                if let Some((picker, looking)) = &input.picker {
                    if picker.looking() && picker.rows.is_empty() && inner.height > 4 {
                        frame.render_widget(
                            Paragraph::new(looking.as_str()).style(theme.muted()),
                            row(3),
                        );
                    }
                    for (rect, index) in input.rows(area) {
                        let label = &picker.rows[index].label;
                        draw_row(frame, rect, label, picker.selected == Some(index), theme);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use super::*;

    const AREA: Rect = Rect {
        x: 0,
        y: 0,
        width: 80,
        height: 24,
    };

    fn menu(at: Option<(u16, u16)>, count: usize) -> Panel {
        Panel {
            at,
            items: (0..count)
                .map(|i| Item::new(format!("item {i}"), Action::CloseTab(i)))
                .collect(),
            ..Panel::default()
        }
    }

    #[test]
    fn text_that_does_not_fit_scrolls_to_its_last_row() {
        let mut overlay = Overlay::Panel(Panel {
            lines: (1..=60).map(|i| format!("satır {i}")).collect(),
            ..menu(None, 2)
        });
        let shown = |overlay: &Overlay| -> Vec<String> {
            let Overlay::Panel(panel) = overlay else {
                panic!("not a panel")
            };
            let rects = panel.rects(AREA);
            assert_eq!(rects.items.len(), 2, "the choices stay in sight");
            rects.lines.into_iter().map(|(_, l)| l).collect()
        };
        let first = shown(&overlay);
        assert_eq!(first[0], "satır 1");
        assert!(first.last().unwrap().contains("↓ "), "says there is more");
        overlay.wheel(AREA, false);
        assert_eq!(shown(&overlay)[0], "satır 4");
        for _ in 0..9 {
            overlay.key(Key::PageDown, AREA);
        }
        assert!(shown(&overlay).contains(&"satır 60".to_owned()));
        overlay.key(Key::PageUp, AREA);
        assert_ne!(shown(&overlay), first, "one page back, not to the start");
        assert!(!shown(&overlay).contains(&"satır 60".to_owned()));
    }

    #[test]
    fn keys_are_told_apart_from_text() {
        assert_eq!(
            decode("ş\x1b[A\x1bOB\x1b[3~\x1b[2~\x1b[6~\x7f\r\x1b".as_bytes()),
            vec![
                Key::Char('ş'),
                Key::Up,
                Key::Down,
                Key::Delete,
                Key::PageDown,
                Key::Backspace,
                Key::Enter,
                Key::Esc
            ]
        );
    }

    #[test]
    fn a_menu_near_the_corner_stays_on_the_screen() {
        let rects = menu(Some((79, 23)), 4).rects(AREA);
        assert_eq!(rects.outer.x + rects.outer.width, 80);
        assert_eq!(rects.outer.y + rects.outer.height, 24);
        assert_eq!(rects.items.len(), 4);
    }

    #[test]
    fn a_long_list_scrolls_to_the_selected_item() {
        let mut overlay = Overlay::Panel(menu(None, 40));
        overlay.key(Key::Up, AREA);
        let Overlay::Panel(panel) = &overlay else {
            panic!()
        };
        let rects = panel.rects(AREA);
        let (rect, index) = *rects.items.last().unwrap();
        assert_eq!(index, 39);
        assert_eq!(
            overlay.click(AREA, rect.x, rect.y),
            Outcome::Run(Action::CloseTab(39))
        );
        assert_eq!(overlay.click(AREA, 0, 0), Outcome::Close);
    }

    #[test]
    fn a_text_field_edits_at_the_cursor() {
        let mut overlay =
            Overlay::Input(Input::new("t".into(), "h".into(), Purpose::Folder, "öab"));
        for key in decode("\x1b[D\x7fç\x1b[Hx\x1b[3~".as_bytes()) {
            assert_eq!(overlay.key(key, AREA), Outcome::Stay);
        }
        assert_eq!(
            overlay.key(Key::Enter, AREA),
            Outcome::Submit(Purpose::Folder, "xçb".into())
        );
    }

    fn field(began: &str) -> Overlay {
        let new = Input::new("t".into(), "h".into(), Purpose::Server, began);
        Overlay::Input(new.with_buttons("[Save]".into(), "[Cancel]".into()))
    }

    #[test]
    fn a_text_field_has_buttons_for_the_mouse() {
        for area in [AREA, Rect::new(0, 0, 30, 4)] {
            let mut overlay = field("a");
            overlay.key(Key::Char('b'), area);
            let Overlay::Input(input) = &overlay else {
                panic!("not a field")
            };
            let places: Vec<_> = input.button_rects(area).iter().map(|b| b.0).collect();
            let [save, cancel] = places[..] else {
                panic!("{places:?}")
            };
            let outer = input.rect(area);
            assert_eq!(save.y, outer.bottom() - 2, "inside the border");
            // The value it began with was chosen, so typing replaced it.
            let saved = Outcome::Submit(Purpose::Server, "b".into());
            assert_eq!(overlay.click(area, save.right() - 1, save.y), saved);
            assert_eq!(overlay.click(area, cancel.x, cancel.y), Outcome::Close);
        }
    }

    #[test]
    fn a_click_beside_a_field_keeps_what_was_typed() {
        let mut overlay = field("a");
        assert_eq!(overlay.click(AREA, 0, 0), Outcome::Close, "nothing is lost");
        overlay.key(Key::Char('b'), AREA);
        assert_eq!(overlay.click(AREA, 0, 0), Outcome::Stay);
    }

    #[test]
    fn a_hint_is_found_by_its_column() {
        let row = "↑↓ seç   Enter yap   Esc kapat";
        let at = |text: &str| u16::try_from(row[..row.find(text).unwrap()].chars().count());
        assert_eq!(key_in(row, 0), None, "no single key");
        assert_eq!(key_in(row, at("Enter").unwrap()), Some(Key::Enter));
        assert_eq!(key_in(row, at("yap").unwrap() + 2), Some(Key::Enter));
        assert_eq!(key_in(row, at("Esc").unwrap() - 1), None, "between two");
        assert_eq!(key_in(row, at("kapat").unwrap()), Some(Key::Esc));
        assert_eq!(key_in(row, 99), None);
    }

    #[test]
    fn a_folder_field_fits_any_terminal_and_keeps_the_chosen_row_in_sight() {
        let mut input = Input::new("t".into(), "h".into(), Purpose::Folder, "");
        input.offer_folders("…".into());
        input.projects_found((0..30).map(|i| format!("/p/{i}").into()).collect(), None);
        let mut overlay = Overlay::Input(input);
        overlay.key(Key::Up, AREA);
        let before = overlay.clone();
        overlay.wheel(AREA, false);
        assert_eq!(overlay, before, "the wheel does not move the choice");
        for (w, h) in [(1, 1), (10, 4), (44, 6), (80, 24)] {
            let area = Rect::new(0, 0, w, h);
            let backend = ratatui::backend::TestBackend::new(w, h);
            let mut terminal = ratatui::Terminal::new(backend).unwrap();
            terminal
                .draw(|f| overlay.render(f, area, &Theme::named("")))
                .unwrap();
            let Overlay::Input(input) = &overlay else {
                panic!("not a field")
            };
            let rows = input.rows(area);
            assert!(rows.iter().all(|(r, _)| r.bottom() < h), "{w}x{h}");
            assert!(rows.is_empty() || rows.iter().any(|(_, i)| *i == 29));
        }
    }

    #[test]
    fn text_wraps_at_spaces_and_long_words_are_cut() {
        assert_eq!(wrap("bir iki uc", 7), vec!["bir iki", "uc"]);
        assert_eq!(wrap("abcdefgh", 3), vec!["abc", "def", "gh"]);
        assert_eq!(wrap("a bcdef", 3), vec!["a", "bcd", "ef"]);
        assert_eq!(wrap("", 3), vec![""]);
    }

    #[test]
    fn windows_survive_a_tiny_terminal() {
        for (w, h) in [(1, 1), (3, 2), (10, 4)] {
            let area = Rect::new(0, 0, w, h);
            let mut panel = menu(Some((5, 5)), 6);
            panel.lines = vec!["uzun bir metin".into()];
            assert!(panel.rects(area).outer.width <= w);
            panel.at = None;
            assert!(panel.rects(area).outer.height <= h);
        }
    }
}
