//! State of the terminal interface: layout, session screens and what keys do (K-9).
//! No terminal and no I/O here; the caller carries out the returned effects.

use std::collections::HashMap;
use std::num::NonZeroU16;
use std::path::{Path, PathBuf};

use ratatui::layout::Rect;
use vt100::{MouseProtocolEncoding, MouseProtocolMode};
use weavr_types::{
    Alias, Description, Direction, Layout, PaneId, PaneNode, SessionId, SplitDir, SplitHandle,
    pane_rects, split_border_at, workspace_key,
};

use super::asking::Asking;
use super::begun::Begun;
use super::browsers::Browsers;
use super::ended::{Again, Endings};
use super::find::HISTORY_LINES;
use super::folders::{Completion, Inside};
use super::hits::{self, Labels, Target};
use super::keys::{KeyInput, KeyParser, MouseButton, MouseEvent, MouseKind, TuiCommand};
use super::keysheet::HelpAt;
use super::launch::{What, Where};
use super::meant::Meant;
use super::overlay::Page;
use super::overlay::{self, Action, Input, Item, Outcome, Overlay, Panel, Purpose};
use super::panels::TeamState;
use super::questions::{Decision, Questions};
use super::shares::Shares;
use super::sharing::ShareForm;
use super::shown::{Alone, LEAST_ROWS, NAMES_FROM, Shown};
use super::theme::{self, AUTO, Colours, Theme};
use super::toasts::{Opens, Toasts};
use super::tree::{Elsewhere, sidebar_width};
use super::watch::{Mark, Watch};
use super::welcome::Welcome;
use weavr_types::Scope;

use crate::ipc::{Request, ShareWhat};
use crate::messages::Messages;
use crate::settings::Settings;
use crate::team::{Change, TeamShare};
use weavr_client::Held;

/// Width of the left column with the workspaces.
/// Cells a pane's resize key moves the split by, in per mille.
pub const GROW_STEP: i16 = 50;
/// How long a lone Esc waits to be told apart from the start of a split mouse report.
pub const ESCAPE_WAIT: std::time::Duration = std::time::Duration::from_millis(30);
/// How long the rest of a paste may take to come. A slow connection pauses, but whoever types into
/// a paste that lost its end gets the keyboard back.
const PASTE_WAIT: std::time::Duration = std::time::Duration::from_secs(2);
/// Lines one wheel step scrolls a pane's history (F-8).
pub const WHEEL_LINES: usize = 3;
/// Clicks on the same cell within this time count as a double or triple click (F-16);
/// Windows' default double-click time.
pub const MULTI_CLICK: std::time::Duration = std::time::Duration::from_millis(500);
/// Characters that end a word for a double click besides spaces; `\ / : . - _` stay inside
/// words so paths and `file:line` are selected whole.
const WORD_DELIMITERS: &str = "()[]{}<>'\"`,;|│";

/// A session shown in a pane.
pub struct PaneSession {
    pub alias: String,
    pub parser: vt100::Parser,
    /// A view was just opened: its first snapshot has the history too.
    pub(super) opened: bool,
    /// `Some(code)` once the process ended.
    pub ended: Option<Option<i32>>,
    /// The service has no last screen of it any more.
    pub(super) screen_gone: bool,
}

/// What the interface asks its caller to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    /// Sends a question to a teammate's agent.
    Ask {
        share: TeamShare,
        text: String,
    },
    TakeBack {
        id: String,
    },
    /// An answer was opened: it is read now, in every surface.
    AnswerRead {
        id: String,
    },
    Input {
        session: SessionId,
        bytes: Vec<u8>,
    },
    /// Start a terminal in the workspace folder and show it in `pane`.
    Start {
        pane: PaneId,
        what: What,
    },
    /// Start in `pane` what `session`, which ended there, was started with.
    StartAgain {
        pane: PaneId,
        session: SessionId,
        how: Again,
    },
    Terminate {
        session: SessionId,
    },
    Resize {
        session: SessionId,
        cols: u16,
        rows: u16,
    },
    SaveLayout,
    /// Ask the terminal what it is drawn on.
    AskBackground,
    /// Put `text` on the system clipboard (F-7).
    Copy {
        text: String,
    },
    /// Read the system clipboard and type it into `session` (F-14).
    Paste {
        session: SessionId,
    },
    /// Open a view on a session that was listed but not attached, now shown in a pane.
    Attach {
        session: SessionId,
        alias: String,
    },
    RenameSession {
        session: SessionId,
        alias: String,
    },
    /// An empty `description` takes it back.
    DescribeSession {
        session: SessionId,
        description: String,
    },
    /// Leave this workspace, its sessions running, and show the one at `path`.
    OpenWorkspace {
        path: PathBuf,
    },
    /// Open the folder typed as `text`; the window stays open when there is none (W-4).
    OpenFolder {
        text: String,
    },
    /// Tab in the folder field.
    CompleteFolder {
        text: String,
    },
    /// Look for the folders to offer under the folder field.
    FindProjects,
    /// An empty `title` returns the workspace to its folder's name.
    RenameWorkspace {
        path: PathBuf,
        title: String,
    },
    /// The workspaces in the order their owner gave them.
    OrderWorkspaces {
        paths: Vec<PathBuf>,
    },
    ForgetWorkspace {
        path: PathBuf,
    },
    /// Log in to the relay at `server`; the interface goes on meanwhile (W-10).
    Connect {
        server: String,
    },
    CancelLogin,
    Browse {
        url: String,
    },
    /// Open an address that stands in a terminal.
    OpenLink {
        address: String,
    },
    LoadTeam,
    ChangeTeam(Change),
    SaveSettings,
    /// The card of the first run was closed for good.
    Welcomed,
    /// Tell the service what the owner decided about a question.
    Decide {
        id: String,
        decision: Decision,
    },
    StopSharing {
        grant: String,
        about: String,
    },
    /// Ask the service for a grant the person chose in the share window.
    Share {
        request: Box<Request>,
        about: String,
    },
    /// See which AI tools are installed.
    FindAgents,
    /// Look for the AI tools a terminal can start with.
    FindTools,
    /// Install the skill that teaches them to use Weavr, or take it away (`adapter-3`).
    Skill {
        install: bool,
    },
    /// Let paired browsers reach this computer (`remote-1`).
    TurnBrowsersOn,
    /// Weavr's own updates.
    Update(super::updates::UpdateAsk),
    /// Cut off every browser and turn remote access off.
    CutBrowsers,
    /// Ask for a code that pairs a browser.
    PairBrowser,
    /// Put the code on show on the clipboard; it is not repeated here.
    CopyPairCode,
    ForgetBrowser {
        id: String,
    },
    Quit,
}

/// A row of the workspace list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Workspace {
    pub path: PathBuf,
    /// The name its owner gave it, if any.
    pub title: Option<String>,
    /// Sessions running in its folder.
    pub running: usize,
    /// Where its owner put it, if they did.
    pub place: Option<u32>,
}

impl Workspace {
    fn name(&self) -> String {
        self.title
            .clone()
            .unwrap_or_else(|| folder_name(&self.path))
    }
}

/// The last part of `path`, or all of it for a drive or root.
fn folder_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}

/// A short message in the status bar until the next key or click.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Notice {
    /// Characters copied to the clipboard.
    Copied(usize),
    Text(String),
}

/// Text selected with the mouse inside one pane (F-7). Positions are (row, col) on the
/// pane's visible screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selection {
    pub session: SessionId,
    /// The pane's inner area on the whole terminal.
    pub inner: Rect,
    pub anchor: (u16, u16),
    pub head: (u16, u16),
}

impl Selection {
    /// First and last selected cell, in reading order.
    pub fn ordered(&self) -> ((u16, u16), (u16, u16)) {
        if self.anchor <= self.head {
            (self.anchor, self.head)
        } else {
            (self.head, self.anchor)
        }
    }

    /// One past the rightmost selected column, on the pane's screen.
    pub fn cols_end(&self) -> u16 {
        self.anchor.1.max(self.head.1) + 1
    }

    pub fn contains(&self, row: u16, col: u16) -> bool {
        let (start, end) = self.ordered();
        (row, col) >= start && (row, col) <= end
    }
}

/// What a held mouse button is doing.
#[derive(Debug, Clone)]
pub(super) enum Drag {
    /// The tab with this pane.
    Tab(PaneId),
    /// A workspace of the list, and whether it was moved: if not, it opens when let go.
    Workspace(PathBuf, bool),
    /// A split's border, grabbed this many cells past the first pane's edge (0 or 1).
    Border(SplitHandle, u16),
    Select,
    /// A word or line chosen by a double or triple click; the release copies it as it is.
    Fixed,
    /// Events go to the program in the pane at `inner`, which asked for the mouse (F-9).
    Program {
        session: SessionId,
        inner: Rect,
    },
}

/// After a key, how long the person counts as typing.
const TYPING: std::time::Duration = std::time::Duration::from_secs(5);

pub struct App {
    pub workspace: PathBuf,
    pub layout: Layout,
    pub sessions: HashMap<SessionId, PaneSession>,
    /// Aliases of sessions lost when the service stopped unexpectedly (shown as a banner).
    pub lost: Vec<String>,
    pub help: bool,
    /// The menu or window over the panes; it gets every key and click (W-7).
    pub overlay: Option<Overlay>,
    /// How it is drawn; what was chosen is in the settings.
    pub theme: Theme,
    pub colours: Colours,
    /// What the terminal is drawn on, once it has said so.
    pub background: Option<[u8; 3]>,
    pub texts: Messages,
    pub settings: Settings,
    pub team: TeamState,
    pub agents: Watch,
    /// The list of people of the share window is open.
    pub(super) share_list: bool,
    pub updates: super::updates::Updates,
    /// AI tools found on this computer, once looked for.
    pub installed: Option<Vec<weavr_types::Provider>>,
    /// Those of them that take questions, once the service said so.
    pub answering: Option<Vec<weavr_types::Provider>>,
    /// Tools followed through templates the person added, and files that cannot be read (A-3).
    pub added_agents: (Vec<String>, Vec<String>),
    /// Where the installed tools read the Weavr skill, once looked for.
    pub skill: Vec<crate::skill::Place>,
    pub labels: Labels,
    pub selection: Option<Selection>,
    /// The field that finds text in the terminal in use.
    pub(super) find: Option<super::find::Find>,
    pub notice: Option<Notice>,
    /// Teammates' questions (`conversation-2`).
    pub questions: Questions,
    /// Questions to teammates' agents, and what came of them.
    pub asking: Asking,
    pub shares: Shares,
    /// The person's own browsers (`remote-1`).
    pub browsers: Browsers,
    /// The choices of the share window.
    pub share: Option<ShareForm>,
    /// What teammates share with this person, by owner and name.
    pub team_shares: Vec<TeamShare>,
    /// What runs in other workspaces.
    pub elsewhere: Vec<Elsewhere>,
    /// Panes opened for a terminal that has not started yet.
    pub(super) made: Vec<PaneId>,
    pub(super) alone: Alone,
    /// Short messages over the panes.
    pub(super) toasts: Toasts,
    /// What terminals nobody named are called on the screen: after the agents in them.
    pub(super) agent_names: HashMap<SessionId, String>,
    /// What the terminals were started with that this interface started.
    pub started: HashMap<SessionId, What>,
    /// What ended, and what it was started with.
    pub endings: Endings,
    /// The card of the first run.
    pub(super) welcome: Option<Welcome>,
    /// Since when the prefix waits for its key, and whether that was long enough for the sheet.
    pub(super) armed_since: Option<std::time::Instant>,
    pub(super) sheet: bool,
    pub(super) help_at: HelpAt,
    /// What the running sessions of this folder are for.
    pub descriptions: HashMap<SessionId, String>,
    pub(super) keys: KeyParser,
    sizes: HashMap<SessionId, (u16, u16)>,
    /// Sessions whose size a browser has; their screens have that size, not their panes'.
    sized: HashMap<SessionId, (u16, u16)>,
    drag: Option<Drag>,
    /// The last left click in a pane: when, where and how many in a row.
    clicks: Option<(std::time::Instant, (u16, u16), u8)>,
    /// When the mouse report being handled arrived.
    pub(super) event_time: std::time::Instant,
    pub(super) meant: Meant,
    pub(super) begun: Begun,
    /// When the escape sequence waiting in the key parser started waiting.
    escape_since: Option<std::time::Instant>,
    /// When something of the paste that is being read last came.
    paste_since: Option<std::time::Instant>,
    /// Running sessions of this folder started elsewhere: listed, but attached (and so
    /// resized) only when brought into a pane.
    unattached: Vec<(SessionId, String)>,
    /// Whether the service's sessions were listed since this workspace was opened.
    pub(super) synced: bool,
    /// When a key was last pressed.
    pub(super) typed_at: Option<std::time::Instant>,
    /// It has been said how an address is opened.
    pub(super) told_of_links: bool,
    /// The colours a list shows while one moves over them.
    pub(super) shown_theme: Option<&'static str>,
    /// By name; the open one is always among them.
    workspaces: Vec<Workspace>,
    /// Workspace folders, the latest used first.
    pub recent: Vec<PathBuf>,
    /// The session to go to once its workspace is open.
    pub(super) going_to: Option<SessionId>,
}

pub(crate) fn nonzero(n: u16) -> NonZeroU16 {
    NonZeroU16::new(n).unwrap_or(NonZeroU16::MIN)
}

/// Where the panes go inside the whole terminal `area`: right of the workspaces, under the
/// tab row, above the status bar.
pub fn panes_area(area: Rect, banner: bool) -> Rect {
    let sidebar = sidebar_width(area.width);
    let top = 1 + u16::from(banner);
    Rect {
        x: area.x + sidebar,
        y: area.y + top,
        width: area.width - sidebar,
        height: area.height.saturating_sub(1 + top),
    }
}

/// The same rectangle in the layout model's type.
pub(crate) fn model_rect(r: Rect) -> weavr_types::Rect {
    weavr_types::Rect {
        x: r.x,
        y: r.y,
        width: r.width,
        height: r.height,
    }
}

pub(crate) fn view_rect(r: weavr_types::Rect) -> Rect {
    Rect {
        x: r.x,
        y: r.y,
        width: r.width,
        height: r.height,
    }
}

pub(super) fn leaf_session(node: &PaneNode, target: PaneId) -> Option<Option<&SessionId>> {
    match node {
        PaneNode::Leaf { pane, session } => (*pane == target).then_some(session.as_ref()),
        PaneNode::Split { first, second, .. } => {
            leaf_session(first, target).or_else(|| leaf_session(second, target))
        }
    }
}

fn leaf_with(node: &PaneNode, wanted: &SessionId) -> Option<PaneId> {
    match node {
        PaneNode::Leaf { pane, session } => (session.as_ref() == Some(wanted)).then_some(*pane),
        PaneNode::Split { first, second, .. } => {
            leaf_with(first, wanted).or_else(|| leaf_with(second, wanted))
        }
    }
}

pub(super) fn collect_sessions<'a>(node: &'a PaneNode, out: &mut Vec<&'a SessionId>) {
    match node {
        PaneNode::Leaf { session, .. } => out.extend(session.iter()),
        PaneNode::Split { first, second, .. } => {
            collect_sessions(first, out);
            collect_sessions(second, out);
        }
    }
}

/// The area inside a pane's border.
pub(super) fn inner(r: Rect) -> Rect {
    Rect {
        x: r.x + 1,
        y: r.y + 1,
        width: r.width.saturating_sub(2),
        height: r.height.saturating_sub(2),
    }
}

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
fn encode_mouse(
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
    pub fn new(workspace: PathBuf, layout: Layout, lost: Vec<String>) -> App {
        let texts = Messages::for_language("en");
        let mut app = App {
            workspace,
            layout,
            sessions: HashMap::new(),
            lost,
            help: false,
            overlay: None,
            theme: Theme::default(),
            colours: Colours::Full,
            background: None,
            settings: Settings::default(),
            team: TeamState::default(),
            agents: Watch::default(),
            share_list: false,
            updates: super::updates::Updates::default(),
            installed: None,
            answering: None,
            skill: Vec::new(),
            added_agents: Default::default(),
            labels: Labels::from_messages(&texts),
            texts,
            selection: None,
            find: None,
            notice: None,
            questions: Questions::default(),
            asking: Asking::default(),
            shares: Shares::default(),
            browsers: Browsers::default(),
            share: None,
            team_shares: Vec::new(),
            elsewhere: Vec::new(),
            made: Vec::new(),
            toasts: Toasts::default(),
            alone: Alone::default(),
            agent_names: HashMap::new(),
            started: HashMap::new(),
            endings: Endings::default(),
            welcome: None,
            armed_since: None,
            sheet: false,
            help_at: HelpAt::default(),
            descriptions: HashMap::new(),
            keys: KeyParser::default(),
            sizes: HashMap::new(),
            sized: HashMap::new(),
            drag: None,
            clicks: None,
            event_time: std::time::Instant::now(),
            meant: Meant::default(),
            begun: Begun::default(),
            escape_since: None,
            paste_since: None,
            unattached: Vec::new(),
            synced: false,
            typed_at: None,
            told_of_links: false,
            shown_theme: None,
            workspaces: Vec::new(),
            recent: Vec::new(),
            going_to: None,
        };
        app.set_workspaces(Vec::new());
        app
    }

    /// Draws with the theme from the settings, as far as the terminal can show it.
    pub fn colour(&mut self) {
        let theme = self.shown_theme.unwrap_or(self.chosen_theme());
        self.theme = match self.colours {
            Colours::Full if theme == AUTO => theme::automatic(self.background),
            Colours::Full => Theme::named(theme),
            Colours::Few | Colours::None => Theme::default(),
        };
    }

    /// The id of the theme in the settings, whether the terminal can show it or not.
    pub(super) fn chosen_theme(&self) -> &'static str {
        match self.settings.theme.as_deref() {
            None | Some(AUTO) => AUTO,
            Some(id) => Theme::named(id).id,
        }
    }

    /// Whether the terminal is to be asked for its background.
    pub fn asks_background(&self) -> bool {
        let useful = self.colours == Colours::Full && self.chosen_theme() == AUTO;
        useful && self.background.is_none()
    }

    /// Uses `texts` for everything the interface says.
    pub fn speak(&mut self, texts: Messages) {
        self.labels = Labels::from_messages(&texts);
        self.texts = texts;
    }

    /// Shows another workspace. Its sessions are added by the caller; those of the old one
    /// keep running, only their views are gone.
    pub fn switch(&mut self, workspace: PathBuf, layout: Layout) {
        self.workspace = workspace;
        self.layout = layout;
        self.sessions.clear();
        self.sizes.clear();
        self.sized.clear();
        self.unattached.clear();
        self.synced = false;
        self.selection = None;
        self.drag = None;
        self.clicks = None;
        self.overlay = None;
        self.keep_fields(|_| false);
        let known = std::mem::take(&mut self.workspaces);
        self.set_workspaces(known);
    }

    /// The same workspace with the tabs as somebody else left them. What is being written or read
    /// stays open, or the rest of it would be typed into a terminal; a menu is about the old tabs.
    pub(super) fn follow(&mut self, layout: Layout) {
        let page = self.page().is_some();
        let stays = |open: &Overlay| match open {
            Overlay::Input(input) => !matches!(input.purpose, Purpose::TabName(_)),
            open => page || open.asks_to_paste(),
        };
        let open = self.overlay.take().filter(stays);
        self.keep_fields(stays);
        self.stay_in(layout);
        self.overlay = open;
    }

    /// Replaces the workspace list. The open workspace stays in it even if `list` lacks it.
    pub fn set_workspaces(&mut self, mut list: Vec<Workspace>) {
        if !list.iter().any(|w| self.is_open(&w.path)) {
            list.push(Workspace {
                path: self.workspace.clone(),
                title: None,
                running: 0,
                place: None,
            });
        }
        for workspace in &mut list {
            if self.is_open(&workspace.path) {
                workspace.title.clone_from(&self.layout.title);
            }
        }
        list.sort_by_cached_key(|w| {
            let place = w.place.unwrap_or(u32::MAX);
            (place, w.name().to_lowercase(), w.path.clone())
        });
        self.workspaces = list;
    }

    /// Puts the workspace at `from` at `to`; all of them in the order they have now.
    pub(super) fn reorder_workspaces(&mut self, from: usize, to: usize) -> Vec<PathBuf> {
        let moved = self.workspaces.remove(from);
        self.workspaces.insert(to, moved);
        for (place, workspace) in (0..).zip(&mut self.workspaces) {
            workspace.place = Some(place);
        }
        self.workspaces.iter().map(|w| w.path.clone()).collect()
    }

    /// What the mouse holds is not held any more.
    pub(super) fn let_go(&mut self) {
        self.drag = None;
    }

    /// The workspace that is being moved.
    pub(super) fn held_workspace(&self) -> Option<usize> {
        let Some(Drag::Workspace(path, true)) = &self.drag else {
            return None;
        };
        self.workspaces.iter().position(|w| w.path == *path)
    }

    pub fn workspaces(&self) -> &[Workspace] {
        &self.workspaces
    }

    pub fn is_open(&self, path: &Path) -> bool {
        workspace_key(path) == workspace_key(&self.workspace)
    }

    /// The open workspace's place in the list.
    pub fn open_workspace(&self) -> usize {
        self.workspaces
            .iter()
            .position(|w| self.is_open(&w.path))
            .unwrap_or(0)
    }

    /// How many sessions run in the workspace at `index`; exact for the open one.
    pub fn workspace_running(&self, index: usize) -> usize {
        match self.workspaces.get(index) {
            Some(w) if self.is_open(&w.path) => self.running_count() + self.hidden_sessions().len(),
            Some(w) => w.running,
            None => 0,
        }
    }

    /// Whether the workspace at `index`, or a session running in it, is shared.
    pub fn workspace_shared(&self, index: usize) -> bool {
        self.workspaces
            .get(index)
            .is_some_and(|w| self.shares.in_workspace(&workspace_key(&w.path)))
    }

    /// The most pressing sign among the terminals of the workspace at `index`.
    pub fn workspace_mark(&self, index: usize) -> Option<Mark> {
        let workspace = self.workspaces.get(index)?;
        let failed = self.failed_in_workspace(&workspace.path);
        let failed = failed.then_some(Mark::Failed);
        let agents = self.agents.workspace_mark(&workspace_key(&workspace.path));
        agents.max(failed)
    }

    /// The name in the list; two alike are told apart by their parent folder (W-2).
    pub fn workspace_name(&self, index: usize) -> String {
        let Some(workspace) = self.workspaces.get(index) else {
            return String::new();
        };
        let name = workspace.name();
        let alike = self.workspaces.iter().filter(|w| w.name() == name).count() > 1;
        match workspace.path.parent().filter(|_| alike) {
            Some(parent) => format!("{name} ({})", folder_name(parent)),
            None => name,
        }
    }

    pub fn add_session(&mut self, id: SessionId, alias: String, cols: u16, rows: u16) {
        let parser = vt100::Parser::new(nonzero(rows), nonzero(cols), HISTORY_LINES);
        self.sessions.insert(
            id,
            PaneSession {
                alias,
                parser,
                opened: true,
                ended: None,
                screen_gone: false,
            },
        );
    }

    /// Puts a newly started session in `pane`.
    pub fn assign(&mut self, pane: PaneId, id: SessionId, alias: String, cols: u16, rows: u16) {
        self.made.retain(|p| *p != pane);
        self.layout.assign(pane, id.clone());
        self.add_session(id, alias, cols, rows);
    }

    /// The first snapshot of a view replaces all there is. A later one has only the screen, so
    /// the history stays (F-19); lines the view was left out of are missing from it.
    pub fn on_snapshot(&mut self, id: &SessionId, bytes: &[u8]) {
        let Some(session) = self.sessions.get_mut(id) else {
            return;
        };
        if !std::mem::take(&mut session.opened) {
            self.feed(id, bytes);
            return;
        }
        // An empty screen that is there comes with the bytes that clear it.
        session.screen_gone = session.ended.is_some() && bytes.is_empty();
        let (rows, cols) = session.parser.screen().size();
        session.parser = vt100::Parser::new(rows, cols, HISTORY_LINES);
        session.parser.process(bytes);
        self.find_from_scratch(id);
    }

    /// The session has a browser's size now, or this computer's again. Its screen follows.
    pub fn on_resized(&mut self, id: &SessionId, (cols, rows): (u16, u16), by_browser: bool) {
        let last_screen = self.sessions.get(id).is_some_and(|s| s.ended.is_some());
        let size = if last_screen {
            (cols, rows)
        } else if by_browser {
            self.sized.insert(id.clone(), (cols, rows));
            (cols, rows)
        } else {
            self.sized.remove(id);
            self.sizes.get(id).copied().unwrap_or((cols, rows))
        };
        if self.selection.as_ref().is_some_and(|s| s.session == *id) {
            self.selection = None;
        }
        if let Some(session) = self.sessions.get_mut(id) {
            session.parser.set_size(nonzero(size.1), nonzero(size.0));
        }
    }

    pub fn sized_by_browser(&self, id: &SessionId) -> bool {
        self.sized.contains_key(id) && self.running(id).is_some()
    }

    pub fn on_output(&mut self, id: &SessionId, bytes: &[u8]) {
        self.feed(id, bytes);
    }

    /// The size of the pane that shows the session, once it was fitted to it.
    pub(super) fn pane_size(&self, id: &SessionId) -> Option<(u16, u16)> {
        self.sizes.get(id).copied()
    }

    /// Running sessions shown in the workspace's panes.
    pub fn running_count(&self) -> usize {
        let mut shown = Vec::new();
        for tab in &self.layout.tabs {
            collect_sessions(&tab.root, &mut shown);
        }
        shown
            .iter()
            .filter(|id| self.sessions.get(**id).is_some_and(|s| s.ended.is_none()))
            .count()
    }

    pub(super) fn running_session_in_focus(&self) -> Option<SessionId> {
        let id = self.session_in(self.focused_pane()?)?;
        self.sessions
            .get(id)
            .filter(|s| s.ended.is_none())
            .map(|_| id.clone())
    }

    pub fn focused_pane(&self) -> Option<PaneId> {
        self.layout.active().map(|t| t.focus)
    }

    pub fn session_in(&self, pane: PaneId) -> Option<&SessionId> {
        self.layout
            .tabs
            .iter()
            .find_map(|t| leaf_session(&t.root, pane))
            .flatten()
    }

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
    fn on_typed(&mut self, inputs: &[KeyInput], area: Rect) -> Vec<Effect> {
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

    pub(super) fn command(&mut self, command: TuiCommand, area: Rect, effects: &mut Vec<Effect>) {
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
                    let goes_on = self.running_session_in_focus();
                    self.layout.close(pane);
                    if let Some(id) = goes_on {
                        self.say_goes_on(id);
                    }
                    effects.push(Effect::SaveLayout);
                }
            }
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

    pub(super) fn item(&self, key: &str, action: Action) -> Item {
        Item::new(self.texts.get(key), action)
    }

    pub(super) fn menu(at: (u16, u16), title: String, items: Vec<Item>) -> Overlay {
        Overlay::Panel(Panel {
            at: Some(at),
            title,
            items,
            ..Panel::default()
        })
    }

    pub(super) fn pane_menu(&self, pane: PaneId, at: (u16, u16)) -> Overlay {
        let session = self
            .session_in(pane)
            .filter(|id| self.running(id).is_some())
            .cloned();
        let mut items = self.restart_items(pane);
        if let Some(id) = &session {
            items.push(self.item("tui.menu.paste", Action::Paste(id.clone())));
        }
        items.push(self.item("tui.menu.split_side", Action::SplitSide(pane)));
        items.push(self.item("tui.menu.split_stacked", Action::SplitStacked(pane)));
        items.push(self.item("tui.menu.new_terminal", Action::NewTerminal(pane)));
        if let Some(id) = &session {
            items.push(self.item("tui.menu.rename_session", Action::RenameSession(id.clone())));
            items.push(self.item("tui.menu.describe", Action::DescribeSession(id.clone())));
        }
        if let Some(id) = &session {
            items.push(self.share_item(Some(id), &self.workspace));
            items.extend(self.stop_sharing(self.shares.of_session(id.as_str())));
        }
        if self.session_in(pane).is_some() {
            items.push(self.item("tui.cmd.find", Action::Do(TuiCommand::Find)));
        }
        items.push(self.item("tui.menu.new_tab", Action::NewTab));
        let close = Action::ClosePane(pane);
        let close_text = match session {
            Some(_) => "tui.menu.close_pane",
            None => "tui.menu.close_ended",
        };
        items.push(self.item(close_text, close).apart());
        if self.ended_in(pane).is_some() {
            items.extend(self.close_ended_item());
        }
        if let Some(id) = &session {
            items.push(self.item("tui.menu.terminate", Action::AskTerminate(id.clone())));
        }
        let named = |id| Some(self.full_name(id, self.alias_of(id)?));
        let title = self.session_in(pane).and_then(named);
        App::menu(at, title.unwrap_or_default(), items)
    }

    /// "Share…" for a session or a workspace; the window can also widen it from there.
    fn share_item(&self, session: Option<&SessionId>, folder: &Path) -> Item {
        let key = workspace_key(folder);
        let known = self.workspaces.iter();
        let mut known = known.enumerate().map(|(i, w)| (i, workspace_key(&w.path)));
        let name = known
            .find(|(_, k)| *k == key)
            .map_or_else(|| folder_name(folder), |(i, _)| self.workspace_name(i));
        let workspace = self.texts.fmt("grant.workspace", &[("name", &name)]);
        let mut places = Vec::new();
        if let Some(id) = session {
            let alias = self.alias_of(id).unwrap_or_default().to_owned();
            places.push((ShareWhat::Session(id.to_string()), alias));
        }
        places.push((ShareWhat::Workspace(folder.to_path_buf()), workspace));
        places.push((ShareWhat::Device, self.texts.get("grant.device")));
        self.item("tui.menu.share", Action::OpenShare(places))
    }

    /// The menu's ways to end sharing (C-6): each grant that reaches the place, with whom it
    /// is and how far it goes, since ending a wide one ends it everywhere.
    pub(super) fn stop_sharing(&self, grants: Vec<&Held>) -> Vec<Item> {
        let item = |g: &Held| {
            let (who, place) = self.grant_words(g);
            let key = match g.scope() {
                Some(Scope::Workspace(_)) => "tui.menu.stop_workspace",
                Some(Scope::Device) => "tui.menu.stop_device",
                _ => "tui.menu.stop_sharing",
            };
            let action = Action::StopSharing {
                grant: g.id.clone(),
                about: format!("{place} ({who})"),
            };
            Item::new(self.texts.fmt(key, &[("who", &who)]), action)
        };
        grants.into_iter().map(item).collect()
    }

    fn tab_menu(&self, index: usize, at: (u16, u16)) -> Overlay {
        let mut items = vec![
            self.item("tui.menu.new_tab", Action::NewTab),
            self.item("tui.menu.rename_tab", Action::RenameTab(index)),
        ];
        items.extend(self.move_tab_items(index));
        // The session the tab is worked in is the one meant.
        let focus = self.layout.tabs.get(index).map(|t| t.focus);
        let session = focus.and_then(|pane| self.session_in(pane)).cloned();
        if let Some(id) = session.filter(|id| self.running(id).is_some()) {
            items.push(self.share_item(Some(&id), &self.workspace));
            items.extend(self.stop_sharing(self.shares.of_session(id.as_str())));
        }
        items.push(
            self.item("tui.menu.close_tab", Action::CloseTab(index))
                .apart(),
        );
        if !self.running_in_tab(index).is_empty() {
            items.push(self.item("tui.menu.terminate_tab", Action::AskTerminateTab(index)));
        }
        App::menu(at, self.tab_label(index), items)
    }

    fn running_in_tab(&self, index: usize) -> Vec<SessionId> {
        let mut shown = Vec::new();
        if let Some(tab) = self.layout.tabs.get(index) {
            collect_sessions(&tab.root, &mut shown);
        }
        let running = shown.into_iter().filter(|id| self.running(id).is_some());
        running.cloned().collect()
    }

    /// Teammates know a terminal by its own name, so a tab's new name goes to the terminal in
    /// it as well; of several, to those whose name nobody chose.
    fn names_after_tab(&self, index: usize, title: &str) -> Vec<Effect> {
        let (Some(name), Some(tab)) = (Alias::from_text(title), self.layout.tabs.get(index)) else {
            return Vec::new();
        };
        let mut sessions = self.running_in_tab(index);
        if sessions.len() > 1 {
            let shell = weavr_types::default_name();
            let before = tab.title.as_deref().and_then(Alias::from_text);
            sessions.retain(|id| {
                let alias = self.alias_of(id).and_then(|a| Alias::new(a).ok());
                alias.is_some_and(|a| {
                    a.is_numbered(&shell) || before.as_ref().is_some_and(|b| a.is_numbered(b))
                })
            });
        }
        let there = self.running_in_tab(index);
        let others = there.iter().filter(|id| !sessions.contains(id));
        let others = others.filter_map(|id| self.alias_of(id));
        let mut given: Vec<String> = others.map(str::to_owned).collect();
        let kept = given.len();
        for _ in &sessions {
            let next = name.free(|n| given.iter().any(|g| g == n));
            given.push(next.to_string());
        }
        let renames = sessions.into_iter().zip(given.split_off(kept));
        renames
            .filter(|(id, alias)| self.alias_of(id) != Some(alias))
            .map(|(session, alias)| Effect::RenameSession { session, alias })
            .collect()
    }

    /// The name for a terminal started in `pane`: its tab's, when that has one.
    pub fn name_for(&self, pane: PaneId) -> Option<String> {
        let mut tabs = self.layout.tabs.iter();
        let at = tabs.position(|t| leaf_session(&t.root, pane).is_some())?;
        let name = Alias::from_text(self.layout.tabs[at].title.as_deref()?)?;
        let there = self.running_in_tab(at);
        let taken = |n: &str| there.iter().any(|id| self.alias_of(id) == Some(n));
        Some(name.free(taken).to_string())
    }

    fn workspace_menu(&self, index: usize, at: (u16, u16)) -> Option<Overlay> {
        let path = self.workspaces.get(index)?.path.clone();
        let open = self.is_open(&path);
        let mut items = Vec::new();
        if !open {
            items.push(self.item(
                "tui.menu.open_workspace",
                Action::OpenWorkspace(path.clone()),
            ));
        }
        items.push(self.item("tui.menu.new_workspace", Action::NewWorkspace));
        items.push(self.item(
            "tui.menu.rename_workspace",
            Action::RenameWorkspace(path.clone()),
        ));
        items.extend(self.move_workspace_items(index));
        items.push(self.share_item(None, &path));
        items.extend(self.stop_sharing(self.shares.of_workspace(&workspace_key(&path))));
        // Taking the open one off the list shows another, so there must be another.
        if !open || self.workspaces.len() > 1 {
            let forget = Action::ForgetWorkspace(path);
            items.push(self.item("tui.menu.forget_workspace", forget).apart());
        }
        Some(App::menu(at, self.workspace_name(index), items))
    }

    pub(super) fn hidden_menu(&self, id: SessionId, at: (u16, u16)) -> Overlay {
        let title = self.full_name(&id, self.alias_of(&id).unwrap_or_default());
        let mut items = vec![
            self.item("tui.menu.show_session", Action::ShowSession(id.clone())),
            self.item("tui.menu.rename_session", Action::RenameSession(id.clone())),
            self.item("tui.menu.describe", Action::DescribeSession(id.clone())),
        ];
        items.push(self.share_item(Some(&id), &self.workspace));
        items.extend(self.stop_sharing(self.shares.of_session(id.as_str())));
        let terminate = Action::AskTerminate(id);
        items.push(self.item("tui.menu.terminate", terminate).apart());
        App::menu(at, title, items)
    }

    /// Every workspace in one window, for the keyboard and for lists too long for the column.
    fn workspace_list(&self) -> Overlay {
        let open = self.open_workspace();
        let mut items: Vec<Item> = (0..self.workspaces.len())
            .map(|i| {
                let action = Action::OpenWorkspace(self.workspaces[i].path.clone());
                Item::new(self.workspace_name(i), action).marked(i == open)
            })
            .collect();
        items.push(self.item("tui.menu.new_workspace", Action::NewWorkspace));
        Overlay::Panel(Panel {
            title: self.labels.workspaces.clone(),
            items,
            selected: open,
            ..Panel::default()
        })
    }

    /// Says why something was not done. Nothing opens over a terminal or a field by itself: what
    /// is typed next would go there. Then it is a message, and a click shows all of it.
    pub fn tell(&mut self, text: String) {
        match &self.overlay {
            None | Some(Overlay::Input(_)) => self.say_to_open(Opens::Text(text.clone()), text),
            Some(_) => self.show_text(text),
        }
    }

    /// Shows `text` in a window until it is closed.
    pub(super) fn show_text(&mut self, text: String) {
        self.overlay = Some(Overlay::Panel(Panel {
            title: "Weavr".to_owned(),
            lines: vec![text],
            items: vec![self.item("tui.menu.ok", Action::Dismiss)],
            ..Panel::default()
        }));
    }

    /// Says in the open text field why its value was not accepted.
    pub fn input_error(&mut self, text: String) {
        if let Some(input) = self.fields().next() {
            input.error = Some(text);
        }
    }

    /// Lists the folders offered for a new workspace, if its field is still open.
    pub fn projects_found(&mut self, mut list: Vec<PathBuf>, home: Option<PathBuf>) {
        list.retain(|path| !self.is_open(path));
        for input in self.fields() {
            input.projects_found(list.clone(), home.clone());
        }
    }

    /// The folder to look into for the open folder field, once for each.
    pub fn folder_wanted(&mut self) -> Option<String> {
        match &mut self.overlay {
            Some(Overlay::Input(input)) => input.folder_wanted(),
            _ => None,
        }
    }

    pub fn folder_seen(&mut self, inside: Inside) {
        for input in self.fields() {
            input.folder_seen(inside.clone());
        }
    }

    /// Puts what Tab made of `typed` in the folder field, unless it changed meanwhile.
    pub fn folder_completed(&mut self, typed: &str, done: Completion) {
        let mut fields = self.fields();
        if let Some(input) = fields.find(|input| input.value() == typed) {
            input.completed(done);
        }
    }

    fn ask_text(&mut self, kind: &str, purpose: Purpose, value: &str) {
        let title = self.texts.get(&format!("tui.input.{kind}"));
        self.ask_text_titled(kind, title, purpose, value);
    }

    pub(super) fn ask_text_titled(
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

    fn on_outcome(&mut self, outcome: Outcome, area: Rect, effects: &mut Vec<Effect>) {
        match outcome {
            Outcome::Stay => {}
            Outcome::Close => self.overlay = None,
            Outcome::Complete(text) => effects.push(Effect::CompleteFolder { text }),
            Outcome::Run(action) => self.run(action, area, effects),
            Outcome::Submit(purpose, text) => self.submit(purpose, text, effects),
        }
    }

    /// Does what a menu item says.
    pub(super) fn act(&mut self, action: Action, area: Rect, effects: &mut Vec<Effect>) {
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

    /// The label of tab `index` in exactly `room` columns, its agent's sign at the end.
    pub(super) fn tab_text(&self, index: usize, room: u16) -> String {
        let sign = self.tab_sign(index).map(|(sign, _)| format!(" {sign}"));
        let sign = sign.unwrap_or_default();
        let left = room.saturating_sub(hits::width(&sign));
        let label = hits::clip(&self.tab_label(index), left);
        let gap = " ".repeat(usize::from(left.saturating_sub(hits::width(&label))));
        format!("{label}{gap}{sign}")
    }

    /// The text of tab `index`: its name, or else the session it shows (F-10). Only a tab that has
    /// neither is called by its number.
    pub fn tab_label(&self, index: usize) -> String {
        let Some(tab) = self.layout.tabs.get(index) else {
            return String::new();
        };
        let mut shown = Vec::new();
        collect_sessions(&tab.root, &mut shown);
        let focused = leaf_session(&tab.root, tab.focus).flatten();
        let name = focused
            .or_else(|| shown.first().copied())
            .and_then(|id| self.name_of(id));
        let name = tab.title.as_deref().or(name).map(str::to_owned);
        name.unwrap_or_else(|| (index + 1).to_string())
    }

    /// Running sessions of this view that no pane shows (for example after `[x]`), by name.
    pub fn hidden_sessions(&self) -> Vec<SessionId> {
        let mut shown = Vec::new();
        for tab in &self.layout.tabs {
            collect_sessions(&tab.root, &mut shown);
        }
        let mut hidden: Vec<(&String, &SessionId)> = self
            .sessions
            .iter()
            .filter(|(id, s)| s.ended.is_none() && !shown.contains(id))
            .map(|(id, s)| (&s.alias, id))
            .chain(
                self.unattached
                    .iter()
                    .filter(|(id, _)| !shown.contains(&id))
                    .map(|(id, alias)| (alias, id)),
            )
            .collect();
        hidden.sort_by(|a, b| {
            a.0.cmp(b.0)
                .then_with(|| a.1.to_string().cmp(&b.1.to_string()))
        });
        hidden.into_iter().map(|(_, id)| id.clone()).collect()
    }

    /// Shows a running session that no pane shows in a tab of its own and focuses it.
    pub(super) fn bring_back(&mut self, id: SessionId, effects: &mut Vec<Effect>) {
        let pane = self.empty_tab();
        self.show_in(pane, id, effects);
    }

    /// The pane of a new tab, which is in front.
    pub(super) fn empty_tab(&mut self) -> PaneId {
        let name = (self.layout.tabs.len() + 1).to_string();
        let pane = self.layout.new_tab(&name);
        self.focus(pane);
        pane
    }

    /// Shows a session that no pane shows in `pane`.
    pub(super) fn show_in(&mut self, pane: PaneId, id: SessionId, effects: &mut Vec<Effect>) {
        self.layout.assign(pane, id.clone());
        self.focus(pane);
        self.line_is_found(&id);
        effects.push(Effect::SaveLayout);
        if let Some(at) = self.unattached.iter().position(|(other, _)| *other == id) {
            let (session, alias) = self.unattached.remove(at);
            effects.push(Effect::Attach { session, alias });
        }
    }

    /// The name of a session this view knows, attached or only listed.
    pub fn alias_of(&self, id: &SessionId) -> Option<&str> {
        self.sessions.get(id).map(|s| s.alias.as_str()).or_else(|| {
            self.unattached
                .iter()
                .find(|(other, _)| other == id)
                .map(|(_, alias)| alias.as_str())
        })
    }

    /// Follows the service's running sessions of this workspace: ended ones leave the list,
    /// renamed ones get their new name, and one that was started elsewhere (in a browser, on
    /// the command line) gets a tab. That comes to the front, unless the person is typing or
    /// reading a window, or it was there before the workspace was opened.
    pub fn sync_running(&mut self, running: Vec<(SessionId, String)>) -> Vec<Effect> {
        self.sync_unattached(running);
        let opening = !std::mem::replace(&mut self.synced, true);
        let recent = self.typed_at.is_some_and(|at| at.elapsed() < TYPING);
        let busy = recent || self.is_within_a_line();
        let front = !(opening || busy || self.overlay.is_some());
        let (mut effects, mut behind) = (Vec::new(), Vec::new());
        let (known, new): (Vec<_>, Vec<_>) = std::mem::take(&mut self.unattached)
            .into_iter()
            .partition(|(id, _)| self.layout.is_background(id) || self.pane_of(id).is_some());
        self.unattached = known;
        for (session, alias) in new {
            let active = self.layout.active_tab;
            let first = self.layout.tabs.is_empty();
            let name = (self.layout.tabs.len() + 1).to_string();
            let pane = self.layout.new_tab(&name);
            self.layout.assign(pane, session.clone());
            if !(front || first) {
                self.layout.active_tab = active;
                if !opening {
                    behind.push((session.clone(), alias.clone()));
                }
            }
            effects.push(Effect::Attach { session, alias });
        }
        if !effects.is_empty() {
            effects.push(Effect::SaveLayout);
        }
        self.say_opened(behind);
        effects
    }

    fn sync_unattached(&mut self, running: Vec<(SessionId, String)>) {
        for (id, alias) in &running {
            if let Some(session) = self.sessions.get_mut(id) {
                session.alias.clone_from(alias);
            }
        }
        self.unattached = running
            .into_iter()
            .filter(|(id, _)| !self.sessions.contains_key(id))
            .collect();
    }

    /// Lists a running session of this folder that no pane shows, without attaching to it.
    #[cfg(test)]
    pub(super) fn add_unattached(&mut self, id: SessionId, alias: String) {
        if !self.sessions.contains_key(&id) && !self.unattached.iter().any(|(o, _)| *o == id) {
            self.unattached.push((id, alias));
        }
    }

    /// The size the pane showing `id` (in any tab) gives it, remembered as already fitted:
    /// a view attached at this size replays the session's snapshot exactly.
    pub fn view_size(&mut self, id: &SessionId, area: Rect) -> Option<(u16, u16)> {
        let panes = self.panes(area);
        let size = self.layout.tabs.iter().find_map(|tab| {
            pane_rects(tab, model_rect(panes))
                .into_iter()
                .find(|(pane, _)| leaf_session(&tab.root, *pane) == Some(Some(id)))
                .map(|(_, r)| {
                    (
                        r.width.saturating_sub(2).max(1),
                        r.height.saturating_sub(2).max(1),
                    )
                })
        })?;
        self.sizes.insert(id.clone(), size);
        Some(size)
    }

    /// Where the panes are now.
    pub fn panes(&self, area: Rect) -> Rect {
        let panes = panes_area(area, !self.lost.is_empty());
        match self.settings.no_column {
            true => Rect::new(area.x, panes.y, area.width, panes.height),
            false => panes,
        }
    }

    /// The left column's part of the terminal, from the top line to the status bar, if the
    /// terminal is wide enough to show it.
    pub fn sidebar_area(&self, area: Rect) -> Option<Rect> {
        let panes = self.panes(area);
        (panes.x > area.x).then(|| Rect {
            width: sidebar_width(area.width),
            ..area
        })
    }

    /// The row above the panes where the tabs are.
    pub fn tab_row(&self, area: Rect) -> Rect {
        let panes = self.panes(area);
        let burger = self.burger(area).map_or(0, |r| r.width);
        Rect {
            x: panes.x + burger,
            y: panes.y - 1,
            width: panes.width - burger,
            height: 1,
        }
    }

    pub fn tab_bar(&self, area: Rect) -> Vec<(Rect, Target)> {
        if self.shown_panes(area).iter().any(|s| !s.bordered()) {
            return Vec::new();
        }
        let widest = match area.width < NAMES_FROM {
            true => hits::TAB_LEAST,
            false => hits::TAB_WIDTH,
        };
        hits::tab_bar(
            self.tab_row(area),
            (self.layout.tabs.len(), self.layout.active_tab),
            widest,
            &self.labels.new_tab,
        )
    }

    /// Everything to click outside the panes.
    pub fn targets(&self, area: Rect) -> Vec<(Rect, Target)> {
        let bar = self.status_bar(area);
        let mut targets = hits::buttons_of(bar.right);
        // On a single line the bar and the left column share a row.
        if area.height > 1 {
            targets.extend(bar.said);
            targets.extend(hits::buttons_of(bar.fixed));
        }
        if self.is_bare(area) {
            return targets;
        }
        if let Some(column) = self.sidebar_area(area) {
            let width = hits::width(&self.labels.weavr).min(column.width);
            let button = Rect::new(column.x, column.y, width, 1);
            targets.push((button, Target::Commands));
            let rows = self.column_rows(column, &self.terminals());
            targets.extend(rows.into_iter().map(|(rect, (target, _))| (rect, target)));
        }
        let burger = self.burger(area).map(|rect| (rect, Target::Commands));
        let tabs = self.tab_bar(area);
        targets.extend(burger.filter(|_| !tabs.is_empty()));
        targets.extend(tabs);
        targets
    }

    /// The pane under (`col`, `row`) and its inner area, in the active tab.
    pub(super) fn pane_at(&self, area: Rect, col: u16, row: u16) -> Option<Shown> {
        let shown = self.shown_panes(area).into_iter();
        shown.rev().find(|s| hits::contains(s.outer, col, row))
    }

    /// The buttons of the focused pane; the others have none, so their titles have room.
    pub(super) fn pane_buttons(&self, area: Rect) -> Vec<(Rect, Target)> {
        let focus = self.focused_pane();
        let shown = self.shown_panes(area).into_iter();
        let mut focused = shown.filter(|s| s.bordered() && Some(s.pane) == focus);
        focused.next().map_or_else(Vec::new, |s| {
            hits::pane_buttons(s.outer, s.pane, &self.labels)
        })
    }

    /// The button, tab or status-bar target under (`col`, `row`).
    pub(super) fn target_at(&self, area: Rect, col: u16, row: u16) -> Option<Target> {
        let mut targets = self.targets(area);
        targets.extend(self.pane_buttons(area));
        targets
            .into_iter()
            .find(|(r, _)| hits::contains(*r, col, row))
            .map(|(_, t)| t)
    }

    /// The tab and the pane that show the session.
    pub(super) fn pane_of(&self, id: &SessionId) -> Option<(usize, PaneId)> {
        let mut tabs = self.layout.tabs.iter().enumerate();
        tabs.find_map(|(i, tab)| Some((i, leaf_with(&tab.root, id)?)))
    }

    fn shown_in_active_tab(&self, id: &SessionId) -> bool {
        let mut shown = Vec::new();
        if let Some(tab) = self.layout.active() {
            collect_sessions(&tab.root, &mut shown);
        }
        shown.contains(&id)
    }

    pub(super) fn running(&self, id: &SessionId) -> Option<&PaneSession> {
        self.sessions.get(id).filter(|s| s.ended.is_none())
    }

    fn wants_mouse(&self, id: &SessionId) -> bool {
        self.running(id)
            .is_some_and(|s| s.parser.screen().mouse_protocol_mode() != MouseProtocolMode::None)
    }

    pub(super) fn focus(&mut self, pane: PaneId) {
        if let Some(session) = self.session_in(pane).cloned() {
            self.agents.looked_at(session.as_str());
        }
        if let Some(tab) = self.layout.tabs.get_mut(self.layout.active_tab) {
            tab.focus = pane;
        }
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
            MouseKind::Release(button) => self.on_release(button, event, area, &mut effects),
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

    pub(super) fn on_target(&mut self, target: Target, area: Rect, effects: &mut Vec<Effect>) {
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
            Target::Terminal(index) | Target::Work(index, _) => {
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

    fn on_release(
        &mut self,
        button: MouseButton,
        event: MouseEvent,
        area: Rect,
        effects: &mut Vec<Effect>,
    ) {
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
            None => {
                let _ = button;
            }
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
    fn selection_text(&self) -> Option<String> {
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

    /// Fits each visible session to its pane (inside the border); returns the resizes to send.
    pub fn fit_sessions(&mut self, area: Rect) -> Vec<Effect> {
        // While a border is dragged, sessions are fitted once on release, not on every step.
        if matches!(self.drag, Some(Drag::Border(..))) {
            return Vec::new();
        }
        self.settle_alone();
        let mut effects = Vec::new();
        for shown in self.shown_panes(area) {
            let Some(id) = self.session_in(shown.pane).cloned() else {
                continue;
            };
            let size = (shown.inner.width.max(1), shown.inner.height.max(1));
            if self.sizes.get(&id) == Some(&size) {
                continue;
            }
            self.sizes.insert(id.clone(), size);
            if self.selection.as_ref().is_some_and(|s| s.session == id) {
                self.selection = None;
            }
            if self.fit_last_screen(&id, size) {
                continue;
            }
            // While a browser has the size, the service only remembers this one.
            if !self.sized.contains_key(&id)
                && let Some(session) = self.sessions.get_mut(&id)
            {
                session.parser.set_size(nonzero(size.1), nonzero(size.0));
            }
            effects.push(Effect::Resize {
                session: id,
                cols: size.0,
                rows: size.1,
            });
        }
        effects
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use super::*;

    const AREA: Rect = Rect {
        x: 0,
        y: 0,
        width: 100,
        height: 30,
    };

    fn sid(c: char) -> SessionId {
        SessionId::parse(&format!("ses_{}", c.to_string().repeat(32))).unwrap()
    }

    fn app_with_one_session() -> App {
        let mut app = App::new(
            PathBuf::from("C:/proje"),
            Layout::new(Some(sid('a'))),
            Vec::new(),
        );
        app.add_session(sid('a'), "api".into(), 80, 24);
        app
    }

    #[test]
    fn typed_bytes_go_to_the_focused_session() {
        let mut app = app_with_one_session();
        assert_eq!(
            app.on_keys("ls çğ\r".as_bytes(), AREA),
            vec![Effect::Input {
                session: sid('a'),
                bytes: "ls çğ\r".as_bytes().to_vec()
            }]
        );
    }

    #[test]
    fn prefix_percent_splits_focused_pane() {
        let mut app = app_with_one_session();
        let effects = app.on_keys(b"\x02%", AREA);
        let new = app.focused_pane().unwrap();
        assert_ne!(Some(new), Some(PaneId(0)));
        assert_eq!(
            effects,
            vec![
                Effect::SaveLayout,
                Effect::Start {
                    pane: new,
                    what: What::Shell
                }
            ]
        );
        assert!(app.session_in(new).is_none());
        assert_eq!(app.session_in(PaneId(0)), Some(&sid('a')));
    }

    #[test]
    fn prefix_x_closes_view_but_not_session() {
        let mut app = app_with_one_session();
        app.layout.split(PaneId(0), SplitDir::SideBySide).unwrap();
        app.layout.move_focus(
            weavr_types::Direction::Left,
            weavr_types::Rect {
                x: 0,
                y: 0,
                width: 100,
                height: 30,
            },
        );
        let effects = app.on_keys(b"\x02x", AREA);
        assert_eq!(effects, vec![Effect::SaveLayout]);
        assert!(app.sessions.contains_key(&sid('a')));
        assert!(app.session_in(PaneId(0)).is_none());
    }

    #[test]
    fn enter_in_an_empty_pane_starts_a_shell() {
        let mut app = App::new(PathBuf::from("C:/proje"), Layout::new(None), Vec::new());
        assert_eq!(app.on_keys(b"x", AREA), vec![]);
        assert_eq!(
            app.on_keys(b"\r", AREA),
            vec![Effect::Start {
                pane: PaneId(0),
                what: What::Shell
            }]
        );
    }

    #[test]
    fn terminate_asks_for_confirmation() {
        let mut app = app_with_one_session();
        assert_eq!(app.on_keys(b"\x02X", AREA), vec![]);
        assert_eq!(app.on_keys(b"\r", AREA), vec![], "Enter alone keeps it");
        assert!(app.overlay.is_none());
        app.on_keys(b"\x02X", AREA);
        assert_eq!(
            app.on_keys(b"\x1b[B\r", AREA),
            vec![Effect::Terminate { session: sid('a') }]
        );
    }

    #[test]
    fn the_menu_of_an_ended_terminal_does_not_say_that_it_runs() {
        let mut app = app_with_one_session();
        let text = |app: &App| {
            let Overlay::Panel(menu) = app.pane_menu(app.focused_pane().unwrap(), (30, 3)) else {
                panic!("no menu")
            };
            assert!(!menu.title.is_empty(), "it says whose menu it is");
            menu.items.last().unwrap().label.clone() + &menu.items[menu.items.len() - 2].label
        };
        assert!(text(&app).contains("its terminal keeps running"));
        let id = app.session_in(app.focused_pane().unwrap()).unwrap().clone();
        app.on_ended(&id, Some(0));
        let said = text(&app);
        assert!(
            said.contains("Close the pane") && !said.contains("running"),
            "{said}"
        );
    }

    #[test]
    fn detach_quits_and_help_toggles() {
        let mut app = app_with_one_session();
        assert_eq!(app.on_keys(b"\x02?", AREA), vec![]);
        assert!(app.help);
        assert_eq!(app.on_keys(b"q", AREA), vec![]);
        assert!(app.help, "another key does nothing");
        assert_eq!(app.on_keys(b"\x02?", AREA), vec![]);
        assert!(!app.help);
        assert_eq!(app.on_keys(b"\x02d", AREA), vec![Effect::Quit]);
    }

    #[test]
    fn ended_sessions_get_no_input_and_are_not_counted() {
        let mut app = app_with_one_session();
        assert_eq!(app.running_count(), 1);
        app.on_ended(&sid('a'), Some(3));
        assert_eq!(app.running_count(), 0);
        assert_eq!(app.on_keys(b"ls\r", AREA), vec![]);
    }

    #[test]
    fn sessions_are_fitted_to_their_panes_once() {
        let mut app = app_with_one_session();
        let first = app.fit_sessions(AREA);
        assert!(
            matches!(first.as_slice(), [Effect::Resize { .. }]),
            "{first:?}"
        );
        assert!(app.fit_sessions(AREA).is_empty());
    }

    #[test]
    fn snapshot_replaces_the_screen() {
        let mut app = app_with_one_session();
        app.on_output(&sid('a'), b"eski");
        app.on_snapshot(&sid('a'), b"\x1b[H\x1b[Jyeni");
        let text = app.sessions[&sid('a')].parser.screen().contents();
        assert!(text.contains("yeni") && !text.contains("eski"), "{text}");
    }

    // --- mouse (session-3) ---

    use super::super::hits::{Target, pane_buttons};
    use super::super::keys::{MouseButton, MouseEvent, MouseKind};

    fn ev(kind: MouseKind, col: u16, row: u16) -> MouseEvent {
        MouseEvent {
            kind,
            col,
            row,
            mods: 0,
        }
    }
    fn press(col: u16, row: u16) -> MouseEvent {
        ev(MouseKind::Press(MouseButton::Left), col, row)
    }
    fn drag(col: u16, row: u16) -> MouseEvent {
        ev(MouseKind::Drag(MouseButton::Left), col, row)
    }
    fn release(col: u16, row: u16) -> MouseEvent {
        ev(MouseKind::Release(MouseButton::Left), col, row)
    }

    /// One session in a pane split side by side with an empty pane: left (22,1,39,28), right (61,1,39,28).
    fn split_app() -> (App, PaneId, PaneId) {
        let mut app = app_with_one_session();
        let left = app.focused_pane().unwrap();
        let right = app.layout.split(left, SplitDir::SideBySide).unwrap();
        app.fit_sessions(AREA);
        (app, left, right)
    }

    fn click(app: &mut App, col: u16, row: u16) -> Vec<Effect> {
        let mut effects = app.on_mouse(press(col, row), AREA);
        effects.extend(app.on_mouse(release(col, row), AREA));
        effects
    }

    fn center(r: Rect) -> (u16, u16) {
        (r.x + r.width / 2, r.y + r.height / 2)
    }

    #[test]
    fn click_on_a_pane_moves_the_focus() {
        let (mut app, left, right) = split_app();
        assert_eq!(app.focused_pane(), Some(right));
        click(&mut app, 30, 11);
        assert_eq!(app.focused_pane(), Some(left));
        click(&mut app, 80, 11);
        assert_eq!(app.focused_pane(), Some(right));
    }

    /// Where `target` is drawn.
    fn place(app: &App, target: Target) -> Rect {
        app.targets(AREA)
            .into_iter()
            .find(|(_, t)| *t == target)
            .unwrap_or_else(|| panic!("{target:?} is not shown"))
            .0
    }

    fn click_on(app: &mut App, target: Target) -> Vec<Effect> {
        let (col, row) = center(place(app, target));
        click(app, col, row)
    }

    #[test]
    fn click_on_a_tab_switches_and_the_new_tab_button_opens_one() {
        let (mut app, _, _) = split_app();
        assert_eq!(place(&app, Target::Tab(0)).y, 0, "tabs are above the panes");
        click_on(&mut app, Target::NewTab);
        let effects = app.on_keys(b"\r", AREA);
        assert_eq!(app.layout.tabs.len(), 2);
        assert!(effects.iter().any(|e| matches!(e, Effect::Start { .. })));
        assert_eq!(app.layout.active_tab, 1);
        click_on(&mut app, Target::Tab(0));
        assert_eq!(app.layout.active_tab, 0);
    }

    #[test]
    fn pane_buttons_open_the_menu_and_close_that_pane() {
        let (mut app, left, _) = split_app();
        let rect = |app: &App, i: usize| {
            view_rect(
                pane_rects(
                    app.layout.active().unwrap(),
                    model_rect(panes_area(AREA, false)),
                )[i]
                    .1,
            )
        };
        let buttons = pane_buttons(rect(&app, 0), left, &app.labels);
        assert_eq!(
            buttons.iter().map(|(_, t)| *t).collect::<Vec<_>>(),
            vec![Target::PaneMenu(left), Target::ClosePane(left)]
        );
        // The pane has no buttons until it has the keyboard.
        let (col, row) = center(buttons[1].0);
        assert!(click(&mut app, col, row).is_empty());
        assert_eq!((app.focused_pane(), count(&app)), (Some(left), 2));
        let (col, row) = center(buttons[0].0);
        assert!(click(&mut app, col, row).is_empty());
        assert_eq!(menu(&app).items[0].action, Action::Paste(sid('a')));
        assert_eq!(
            menu(&app).at,
            Some((buttons[0].0.x, buttons[0].0.y + 1)),
            "under its button"
        );
        app.on_keys(b"\x1b", AREA);
        app.on_idle(AREA);
        assert!(app.overlay.is_none());
        click(&mut app, col, row);
        let effects = choose(&mut app, &Action::SplitStacked(left));
        assert!(
            effects.iter().any(|e| matches!(e, Effect::Start { .. })),
            "split stacked starts a shell"
        );
        assert_eq!(count(&app), 3);
        // The left pane is now the top half; its close button closes it, its session lives on.
        app.focus(left);
        let close = pane_buttons(rect(&app, 0), left, &app.labels)[1].0;
        let (col, row) = center(close);
        click(&mut app, col, row);
        assert_eq!(count(&app), 2);
        assert!(
            app.sessions.contains_key(&sid('a')),
            "closing a pane keeps its session"
        );
    }

    fn count(app: &App) -> usize {
        pane_rects(
            app.layout.active().unwrap(),
            model_rect(panes_area(AREA, false)),
        )
        .len()
    }

    #[test]
    fn the_buttons_of_the_last_row_open_the_settings_and_the_team() {
        for (target, page) in [
            (Target::Settings, Page::Settings),
            (Target::Team, Page::Team),
        ] {
            let (mut app, _, _) = split_app();
            assert_eq!(place(&app, target).y, AREA.bottom() - 1);
            click_on(&mut app, target);
            assert_eq!(app.page().map(|p| p.0), Some(page));
        }
    }

    #[test]
    fn dragging_a_border_resizes_and_saves_on_release() {
        let (mut app, _, _) = split_app();
        assert!(app.on_mouse(press(60, 11), AREA).is_empty());
        app.on_mouse(drag(75, 11), AREA);
        let rects = pane_rects(
            app.layout.active().unwrap(),
            model_rect(panes_area(AREA, false)),
        );
        assert_eq!(
            rects[0].1.x + rects[0].1.width - 1,
            75,
            "the left pane now ends at the mouse"
        );
        assert_eq!(
            app.on_mouse(release(75, 11), AREA),
            vec![Effect::SaveLayout]
        );
    }

    fn write_lines(app: &mut App, id: &SessionId, lines: &[&str]) {
        let text = lines.join("\r\n");
        app.on_output(id, text.as_bytes());
    }

    #[test]
    fn drag_selects_only_inside_the_pane_and_copies_its_text() {
        let (mut app, left, _) = split_app();
        write_lines(
            &mut app,
            &sid('a'),
            &["birinci satir", "ikinci satir", "ucuncu"],
        );
        // Inner area of the left pane starts at (23, 2). Drag from "birinci" past the right pane.
        app.on_mouse(press(23, 2), AREA);
        app.on_mouse(drag(95, 3), AREA);
        let effects = app.on_mouse(release(95, 3), AREA);
        assert_eq!(
            effects,
            vec![Effect::Copy {
                text: "birinci satir\nikinci satir".into()
            }]
        );
        assert_eq!(app.focused_pane(), Some(left));
        let selection = app.selection.as_ref().unwrap();
        assert!(
            selection.cols_end() <= 37,
            "selection stays inside the pane"
        );
        assert!(matches!(app.notice, Some(Notice::Copied(26))));
        app.on_keys(b"x", AREA);
        assert!(
            app.selection.is_none() && app.notice.is_none(),
            "typing clears the selection"
        );
    }

    #[test]
    fn click_without_drag_does_not_copy() {
        let (mut app, _, _) = split_app();
        write_lines(&mut app, &sid('a'), &["metin"]);
        let effects = click(&mut app, 24, 2);
        assert!(effects.is_empty(), "{effects:?}");
        assert!(app.selection.is_none());
    }

    #[test]
    fn wheel_scrolls_history_and_typing_returns_to_live() {
        let (mut app, left, _) = split_app();
        let lines: Vec<String> = (0..100).map(|i| format!("satir {i}")).collect();
        let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
        write_lines(&mut app, &sid('a'), &refs);
        app.on_mouse(ev(MouseKind::WheelUp, 30, 10), AREA);
        app.on_mouse(ev(MouseKind::WheelUp, 30, 10), AREA);
        assert_eq!(app.sessions[&sid('a')].parser.screen().scrollback(), 6);
        app.on_mouse(ev(MouseKind::WheelDown, 30, 10), AREA);
        assert_eq!(app.sessions[&sid('a')].parser.screen().scrollback(), 3);
        app.layout.tabs[0].focus = left;
        let effects = app.on_keys(b"l", AREA);
        assert_eq!(app.sessions[&sid('a')].parser.screen().scrollback(), 0);
        assert_eq!(
            effects,
            vec![Effect::Input {
                session: sid('a'),
                bytes: b"l".to_vec()
            }]
        );
    }

    #[test]
    fn wheel_in_a_full_screen_program_sends_arrow_keys() {
        let (mut app, _, _) = split_app();
        app.on_output(&sid('a'), b"\x1b[?1049h");
        let effects = app.on_mouse(ev(MouseKind::WheelDown, 30, 10), AREA);
        assert_eq!(
            effects,
            vec![Effect::Input {
                session: sid('a'),
                bytes: b"\x1b[B\x1b[B\x1b[B".to_vec()
            }]
        );
    }

    #[test]
    fn a_program_that_wants_the_mouse_gets_it_in_pane_coordinates() {
        let (mut app, _, _) = split_app();
        app.on_output(&sid('a'), b"\x1b[?1002h\x1b[?1006h");
        // Inner area starts at (23, 2): screen (30, 5) is pane cell (7, 4), reported 1-based.
        let effects = app.on_mouse(press(30, 6), AREA);
        assert_eq!(
            effects,
            vec![Effect::Input {
                session: sid('a'),
                bytes: b"\x1b[<0;8;5M".to_vec()
            }]
        );
        let effects = app.on_mouse(drag(31, 6), AREA);
        assert_eq!(
            effects,
            vec![Effect::Input {
                session: sid('a'),
                bytes: b"\x1b[<32;9;5M".to_vec()
            }]
        );
        let effects = app.on_mouse(release(31, 6), AREA);
        assert_eq!(
            effects,
            vec![Effect::Input {
                session: sid('a'),
                bytes: b"\x1b[<0;9;5m".to_vec()
            }]
        );
        assert!(
            app.selection.is_none(),
            "no selection in a pane whose program owns the mouse"
        );
    }

    #[test]
    fn default_mouse_encoding_and_press_only_mode() {
        let (mut app, _, _) = split_app();
        app.on_output(&sid('a'), b"\x1b[?9h");
        assert_eq!(
            app.on_mouse(press(30, 6), AREA),
            vec![Effect::Input {
                session: sid('a'),
                bytes: vec![0x1b, b'[', b'M', 32, 32 + 8, 32 + 5]
            }]
        );
        assert!(
            app.on_mouse(release(30, 6), AREA).is_empty(),
            "press-only mode drops releases"
        );
    }

    #[test]
    fn a_tab_is_called_after_the_focused_session() {
        let (app, _, _) = split_app();
        assert_eq!(app.tab_label(0), "api");
        let (mut app, left, _) = split_app();
        app.layout.tabs[0].focus = left;
        assert_eq!(app.tab_label(0), "api");
    }

    #[test]
    fn click_in_an_empty_pane_starts_a_shell_there() {
        let (mut app, _, right) = split_app();
        assert_eq!(click(&mut app, 80, 11), [], "beside what it offers");
        let effects = click(&mut app, 68, 4);
        assert_eq!(
            effects,
            vec![Effect::Start {
                pane: right,
                what: What::Shell
            }]
        );
    }

    #[test]
    fn prefix_key_is_shown_as_waiting_for_a_command() {
        let (mut app, _, _) = split_app();
        assert!(!app.prefix_armed());
        app.on_keys(b"\x02", AREA);
        assert!(app.prefix_armed());
        app.on_keys(b"?", AREA);
        assert!(!app.prefix_armed() && app.help);
    }

    #[test]
    fn a_lone_escape_reaches_the_session_when_flushed() {
        let (mut app, left, _) = split_app();
        app.layout.tabs[0].focus = left;
        assert!(app.on_keys(b"\x1b", AREA).is_empty());
        assert!(app.pending_input());
        assert_eq!(
            app.on_idle(AREA),
            vec![Effect::Input {
                session: sid('a'),
                bytes: vec![0x1b]
            }]
        );
        assert!(!app.pending_input());
    }

    #[test]
    fn sessions_are_fitted_once_after_a_border_drag() {
        let (mut app, _, _) = split_app();
        app.on_mouse(press(60, 11), AREA);
        app.on_mouse(drag(75, 11), AREA);
        assert!(
            app.fit_sessions(AREA).is_empty(),
            "no resize while dragging"
        );
        app.on_mouse(release(75, 11), AREA);
        assert!(
            app.fit_sessions(AREA).iter().any(
                |e| matches!(e, Effect::Resize { session, cols: 52, .. } if *session == sid('a'))
            ),
            "the session gets its new width on release"
        );
    }

    #[test]
    fn the_output_of_an_ended_session_can_be_selected_and_copied() {
        let (mut app, _, _) = split_app();
        write_lines(&mut app, &sid('a'), &["hata: dosya yok"]);
        app.on_ended(&sid('a'), Some(1));
        app.on_mouse(press(23, 2), AREA);
        app.on_mouse(drag(27, 2), AREA);
        assert_eq!(
            app.on_mouse(release(27, 2), AREA),
            vec![Effect::Copy {
                text: "hata:".into()
            }]
        );
    }

    #[test]
    fn copied_lines_have_no_trailing_spaces() {
        let (mut app, _, _) = split_app();
        write_lines(&mut app, &sid('a'), &["kisa", "iki  ", "son"]);
        app.on_mouse(press(23, 2), AREA);
        app.on_mouse(drag(50, 2), AREA);
        assert_eq!(
            app.on_mouse(release(50, 2), AREA),
            vec![Effect::Copy {
                text: "kisa".into()
            }],
            "one row selected past its end"
        );
        app.on_mouse(press(23, 2), AREA);
        app.on_mouse(drag(50, 3), AREA);
        assert_eq!(
            app.on_mouse(release(50, 3), AREA),
            vec![Effect::Copy {
                text: "kisa\niki".into()
            }]
        );
    }

    fn right(col: u16, row: u16) -> MouseEvent {
        ev(MouseKind::Press(MouseButton::Right), col, row)
    }

    fn menu(app: &App) -> &overlay::Panel {
        match &app.overlay {
            Some(Overlay::Panel(panel)) => panel,
            other => panic!("no menu: {other:?}"),
        }
    }

    /// Clicks the item of the open menu that does `action`.
    fn choose(app: &mut App, action: &Action) -> Vec<Effect> {
        let panel = menu(app);
        let index = panel.items.iter().position(|i| i.action == *action);
        let index = index.unwrap_or_else(|| panic!("no {action:?} in {panel:?}"));
        let rects = panel.rects(app.window_area(AREA));
        let (col, row) = center(rects.items[index].0);
        app.a_while_later(AREA);
        click(app, col, row)
    }

    #[test]
    fn right_click_opens_the_panes_menu_with_paste_first() {
        let (mut app, left, _) = split_app();
        assert!(app.on_mouse(right(30, 6), AREA).is_empty());
        assert_eq!(app.focused_pane(), Some(left));
        assert_eq!(menu(&app).items[0].action, Action::Paste(sid('a')));
        assert_eq!(
            choose(&mut app, &Action::Paste(sid('a'))),
            vec![Effect::Paste { session: sid('a') }]
        );
        assert!(app.overlay.is_none());
    }

    #[test]
    fn nothing_typed_reaches_the_session_while_a_menu_is_open() {
        let (mut app, left, _) = split_app();
        app.layout.tabs[0].focus = left;
        // The command key and more input in one read: the rest already belongs to the menu.
        assert!(app.on_keys(b"\x02mrm -rf\x1b[B", AREA).is_empty());
        assert_eq!(menu(&app).selected, 1);
        assert!(app.on_keys(b"\x02c", AREA).is_empty(), "no commands either");
        assert_eq!(app.layout.tabs.len(), 1);
        assert!(app.on_keys(b"\x1b", AREA).is_empty());
        assert!(app.on_idle(AREA).is_empty());
        assert!(app.overlay.is_none(), "Esc closes it");
        assert_eq!(
            app.on_keys(b"x", AREA),
            vec![Effect::Input {
                session: sid('a'),
                bytes: b"x".to_vec()
            }]
        );
    }

    #[test]
    fn a_click_outside_closes_the_menu_and_does_nothing_else() {
        let (mut app, left, _) = split_app();
        app.on_mouse(right(30, 6), AREA);
        assert!(click(&mut app, 90, 20).is_empty());
        assert!(app.overlay.is_none());
        assert_eq!(app.focused_pane(), Some(left), "the click only closed it");
    }

    #[test]
    fn a_program_with_the_mouse_gets_right_clicks_but_its_border_opens_the_menu() {
        let (mut app, _, _) = split_app();
        app.on_output(&sid('a'), b"\x1b[?1000h\x1b[?1006h");
        assert!(matches!(
            app.on_mouse(right(30, 6), AREA).as_slice(),
            [Effect::Input { .. }]
        ));
        assert!(app.overlay.is_none());
        app.on_mouse(ev(MouseKind::Release(MouseButton::Right), 30, 6), AREA);
        assert!(app.on_mouse(right(30, 1), AREA).is_empty());
        assert!(app.overlay.is_some());
    }

    #[test]
    fn right_click_opens_the_menu_over_an_agent_that_has_the_mouse() {
        let (mut app, _, _) = split_app();
        app.on_output(&sid('a'), b"\x1b[?1000h\x1b[?1006h");
        let idle = weavr_types::Stage::Idle;
        app.agents.observe(vec![super::super::watch::Sample {
            session: sid('a').to_string(),
            workspace: "proje".into(),
            stage: Some(idle),
            ..Default::default()
        }]);
        assert!(app.on_mouse(right(30, 6), AREA).is_empty());
        assert_eq!(menu(&app).items[0].action, Action::Paste(sid('a')));
        // Its other clicks still reach it.
        app.overlay = None;
        app.a_while_later(AREA);
        assert!(matches!(
            app.on_mouse(press(30, 6), AREA).as_slice(),
            [Effect::Input { .. }]
        ));
    }

    #[test]
    fn a_tab_is_ended_with_its_sessions_from_its_menu_after_a_question() {
        let (mut app, _, second) = split_app();
        app.add_session(sid('b'), "web".into(), 40, 24);
        app.layout.assign(second, sid('b'));
        let (col, row) = center(place(&app, Target::Tab(0)));
        app.on_mouse(right(col, row), AREA);
        let both = vec![sid('a'), sid('b')];
        assert!(choose(&mut app, &Action::AskTerminateTab(0)).is_empty());
        let lines = menu(&app).lines.join(" ");
        assert!(lines.contains("api") && lines.contains("web"), "{lines}");
        assert_eq!(
            menu(&app).items[menu(&app).selected].action,
            Action::Dismiss
        );
        assert_eq!(
            choose(&mut app, &Action::TerminateTab(0, both)),
            vec![
                Effect::Terminate { session: sid('a') },
                Effect::Terminate { session: sid('b') },
                Effect::SaveLayout
            ]
        );
        assert!(app.layout.tabs.is_empty());
    }

    #[test]
    fn a_tab_that_changed_meanwhile_is_not_ended() {
        let (mut app, _, _) = split_app();
        app.act(Action::AskTerminateTab(0), AREA, &mut Vec::new());
        app.layout.new_tab("yeni");
        app.layout.close_tab(0);
        let effects = choose(&mut app, &Action::TerminateTab(0, vec![sid('a')]));
        assert!(effects.is_empty(), "{effects:?}");
        assert_eq!(app.layout.tabs.len(), 1);
    }

    #[test]
    fn a_tab_is_shared_from_its_menu() {
        let (mut app, left, _) = split_app();
        app.layout.tabs[0].focus = left;
        let (col, row) = center(place(&app, Target::Tab(0)));
        app.on_mouse(right(col, row), AREA);
        let share = menu(&app).items.iter().find_map(|i| match &i.action {
            Action::OpenShare(places) => Some(places[0].1.clone()),
            _ => None,
        });
        assert_eq!(share.as_deref(), Some("api"));
    }

    #[test]
    fn a_tab_is_renamed_and_closed_from_its_menu() {
        let (mut app, _, _) = split_app();
        let open = |app: &mut App| {
            let (col, row) = center(place(app, Target::Tab(0)));
            app.on_mouse(ev(MouseKind::Press(MouseButton::Right), col, row), AREA);
        };
        open(&mut app);
        choose(&mut app, &Action::RenameTab(0));
        assert_eq!(
            app.on_keys("ön yüz\r".as_bytes(), AREA),
            vec![Effect::SaveLayout, renamed('a', "ön-yüz")]
        );
        assert_eq!(app.tab_label(0), "ön yüz");
        open(&mut app);
        assert_eq!(
            choose(&mut app, &Action::CloseTab(0)),
            vec![Effect::SaveLayout]
        );
        assert!(app.layout.tabs.is_empty());
        assert_eq!(app.hidden_sessions(), vec![sid('a')], "its session runs on");
    }

    fn rename_tab(app: &mut App, name: &str) -> Vec<Effect> {
        app.act(Action::RenameTab(0), AREA, &mut Vec::new());
        app.on_keys(format!("{name}\r").as_bytes(), AREA)
    }

    fn renamed(session: char, alias: &str) -> Effect {
        Effect::RenameSession {
            session: sid(session),
            alias: alias.into(),
        }
    }

    /// Teammates see the terminal's name, never the tab's: naming the tab names both.
    #[test]
    fn a_tab_with_one_terminal_names_that_terminal_too() {
        let mut app = app_with_one_session();
        assert_eq!(
            rename_tab(&mut app, "ön yüz @web/1"),
            vec![Effect::SaveLayout, renamed('a', "ön-yüz-web-1")]
        );
        assert_eq!(app.tab_label(0), "ön yüz @web/1");
        // Nothing of it can be a name: the tab has it, the terminal keeps its own.
        app.layout.tabs[0].title = None;
        assert_eq!(rename_tab(&mut app, "@ /"), vec![Effect::SaveLayout]);
    }

    /// With several terminals only those nobody named follow the tab, each with its own name.
    #[test]
    fn a_tab_with_several_terminals_names_those_nobody_named() {
        let (mut app, _, right) = split_app();
        let shell = weavr_types::default_name().to_string();
        app.assign(right, sid('b'), format!("{shell}-2"), 40, 20);
        let more = app.layout.split(right, SplitDir::Stacked).unwrap();
        app.assign(more, sid('c'), shell, 40, 20);
        assert_eq!(
            rename_tab(&mut app, "Arka"),
            vec![
                Effect::SaveLayout,
                renamed('b', "Arka"),
                renamed('c', "Arka-2")
            ],
            "`api` was named by its owner"
        );
        app.assign(right, sid('b'), "Arka".into(), 40, 20);
        app.assign(more, sid('c'), "Arka-2".into(), 40, 20);
        assert_eq!(
            rename_tab(&mut app, "\x7f\x7f\x7f\x7fOrta"),
            vec![
                Effect::SaveLayout,
                renamed('b', "Orta"),
                renamed('c', "Orta-2")
            ],
            "names that came from the tab follow it"
        );
    }

    #[test]
    fn a_new_terminal_in_a_named_tab_is_named_after_it() {
        let (mut app, left, right) = split_app();
        assert_eq!(app.name_for(right), None);
        app.layout.tabs[0].title = Some("Arka uç".into());
        assert_eq!(app.name_for(right).as_deref(), Some("Arka-uç"));
        app.assign(left, sid('a'), "Arka-uç".into(), 40, 20);
        assert_eq!(app.name_for(right).as_deref(), Some("Arka-uç-2"));
    }

    #[test]
    fn a_session_name_that_is_not_allowed_keeps_the_window_open() {
        let (mut app, left, _) = split_app();
        app.layout.tabs[0].focus = left;
        app.act(Action::RenameSession(sid('a')), AREA, &mut Vec::new());
        assert!(app.on_keys(b"\x1b[F x\r", AREA).is_empty());
        let Some(Overlay::Input(input)) = &app.overlay else {
            panic!("closed")
        };
        assert!(input.error.is_some());
        assert_eq!(
            app.on_keys(b"\x7f\x7f2\r", AREA),
            vec![Effect::RenameSession {
                session: sid('a'),
                alias: "api2".into()
            }]
        );
        assert!(app.overlay.is_none());
    }

    /// `session-5` K-2: the field opens with what is there; an empty one takes it back.
    #[test]
    fn a_session_is_described_from_its_menu() {
        let (mut app, left, _) = split_app();
        app.layout.tabs[0].focus = left;
        app.descriptions.insert(sid('a'), "Ödeme".into());
        app.overlay = Some(app.pane_menu(left, (5, 5)));
        assert!(choose(&mut app, &Action::DescribeSession(sid('a'))).is_empty());
        let said = |description: &str| {
            vec![Effect::DescribeSession {
                session: sid('a'),
                description: description.into(),
            }]
        };
        assert_eq!(
            app.on_keys("\x1b[F servisi\r".as_bytes(), AREA),
            said("Ödeme servisi")
        );
        assert!(app.overlay.is_none());

        let open = |app: &mut App| {
            app.act(Action::DescribeSession(sid('a')), AREA, &mut Vec::new());
        };
        open(&mut app);
        assert!(
            app.on_keys(format!("{}\r", "x".repeat(161)).as_bytes(), AREA)
                .is_empty()
        );
        let Some(Overlay::Input(input)) = &app.overlay else {
            panic!("closed")
        };
        assert!(input.error.is_some());
        app.overlay = None;
        open(&mut app);
        assert_eq!(app.on_keys(b"\x7f\x7f\x7f\x7f\x7f\r", AREA), said(""));
    }

    fn with_workspaces(app: &mut App, paths: &[&str]) {
        app.set_workspaces(
            paths
                .iter()
                .map(|p| Workspace {
                    path: PathBuf::from(p),
                    title: None,
                    running: 1,
                    place: None,
                })
                .collect(),
        );
    }

    #[test]
    fn workspaces_are_listed_by_name_and_same_names_are_told_apart() {
        let (mut app, _, _) = split_app();
        with_workspaces(&mut app, &["C:/z/web", "C:/proje", "C:/a/web", "C:/Api"]);
        let names: Vec<String> = (0..4).map(|i| app.workspace_name(i)).collect();
        assert_eq!(names, vec!["Api", "proje", "web (a)", "web (z)"]);
        assert_eq!(app.open_workspace(), 1);
        with_workspaces(&mut app, &["C:/Api"]);
        assert_eq!(app.workspaces().len(), 2, "the open one is always listed");
    }

    #[test]
    fn a_click_on_a_workspace_opens_it_and_its_own_row_does_nothing() {
        let (mut app, _, _) = split_app();
        with_workspaces(&mut app, &["C:/proje", "C:/web"]);
        assert!(click_on(&mut app, Target::Workspace(0)).is_empty());
        assert_eq!(
            click_on(&mut app, Target::Workspace(1)),
            vec![Effect::OpenWorkspace {
                path: "C:/web".into()
            }]
        );
        app.switch("C:/web".into(), Layout::new(Some(sid('b'))));
        app.add_session(sid('b'), "web".into(), 80, 24);
        assert_eq!(app.open_workspace(), 1);
        assert!(!app.sessions.contains_key(&sid('a')));
        assert!(
            matches!(app.fit_sessions(AREA).as_slice(), [Effect::Resize { session, .. }] if *session == sid('b'))
        );
    }

    #[test]
    fn the_only_workspace_cannot_be_taken_off_the_list() {
        let (mut app, _, _) = split_app();
        let forget = Action::ForgetWorkspace("C:/proje".into());
        let has = |app: &App| menu(app).items.iter().any(|i| i.action == forget);
        let (col, row) = center(place(&app, Target::Workspace(0)));
        app.on_mouse(ev(MouseKind::Press(MouseButton::Right), col, row), AREA);
        assert!(!has(&app));
        app.overlay = None;
        app.a_while_later(AREA);
        with_workspaces(&mut app, &["C:/proje", "C:/web"]);
        app.on_mouse(ev(MouseKind::Press(MouseButton::Right), col, row), AREA);
        assert!(has(&app));
    }

    #[test]
    fn a_folder_that_does_not_exist_keeps_the_window_open() {
        let (mut app, _, _) = split_app();
        click_on(&mut app, Target::NewWorkspace);
        let effects = app.on_keys(b"yok\r", AREA);
        let [Effect::OpenFolder { text }] = effects.as_slice() else {
            panic!("{effects:?}")
        };
        assert!(text.ends_with("yok"), "{text}");
        app.input_error("no such folder".into());
        assert!(matches!(
            &app.overlay,
            Some(Overlay::Input(i)) if i.error.as_deref() == Some("no such folder")
        ));
    }

    fn folder_field(app: &App) -> &Input {
        let Some(Overlay::Input(input)) = &app.overlay else {
            panic!("{:?}", app.overlay)
        };
        input
    }

    fn open_folder_field(app: &mut App) {
        let effects = click_on(app, Target::NewWorkspace);
        assert!(effects.contains(&Effect::FindProjects), "{effects:?}");
        let projects = ["C:/kod/api", "C:/kod/web", "C:/proje"];
        app.projects_found(projects.map(PathBuf::from).to_vec(), None);
        app.a_while_later(AREA);
    }

    #[test]
    fn a_typed_path_still_opens_with_projects_listed() {
        let (mut app, _, _) = split_app();
        open_folder_field(&mut app);
        let effects = app.on_keys(b"api\r", AREA);
        let [Effect::OpenFolder { text }] = effects.as_slice() else {
            panic!("{effects:?}")
        };
        assert!(text.ends_with("api") && text != "C:/kod/api", "{text}");
        app.on_keys(b"\x1b", AREA);
        app.on_idle(AREA);
        assert_eq!(app.overlay, None);
        // A search that ends after the window closed opens nothing.
        app.projects_found(vec!["C:/kod/api".into()], None);
        assert_eq!(app.overlay, None);
    }

    #[test]
    fn a_project_is_opened_with_the_arrows_or_a_click() {
        let (mut app, _, _) = split_app();
        open_folder_field(&mut app);
        let open = |path: &str| vec![Effect::OpenFolder { text: path.into() }];
        // The open workspace is not offered: the second row down is the other project.
        assert_eq!(app.on_keys(b"\x1b[B\x1b[B\r", AREA), open("C:/kod/web"));

        let screen = drawn(&app);
        let row = screen.iter().position(|l| l.contains("web  ")).unwrap();
        let col = screen[row].split("web  ").next().unwrap().chars().count();
        let at = (col as u16, row as u16);
        let effects = app.on_mouse(ev(MouseKind::Press(MouseButton::Left), at.0, at.1), AREA);
        assert_eq!(effects, open("C:/kod/web"));
    }

    fn drawn(app: &App) -> Vec<String> {
        let backend = ratatui::backend::TestBackend::new(AREA.width, AREA.height);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        let overlay = app.overlay.as_ref().unwrap();
        terminal
            .draw(|f| overlay.render(f, app.window_area(AREA), &app.theme))
            .unwrap();
        let cells = terminal.backend().buffer().content();
        cells
            .chunks(usize::from(AREA.width))
            .map(|row| row.iter().map(|c| c.symbol()).collect())
            .collect()
    }

    #[test]
    fn a_click_goes_from_folder_to_folder_and_the_button_opens() {
        let (mut app, _, _) = split_app();
        open_folder_field(&mut app);
        let of = app.folder_wanted().unwrap();
        assert_eq!(app.folder_wanted(), None);
        let root = if cfg!(windows) { "D:/" } else { "/" };
        let see = |app: &mut App, of: &str, names: &[&str]| {
            let folder = |n: &&str| ((*n).to_owned(), PathBuf::from(format!("{of}{n}")));
            app.folder_seen(Inside {
                of: of.into(),
                up: Some(root.into()),
                folders: names.iter().map(folder).collect(),
                projects: Default::default(),
            });
        };
        see(&mut app, &of, &["shop-api", "shop-web"]);
        let click = |app: &mut App, text: &str| {
            let screen = drawn(app);
            let row = screen.iter().position(|l| l.contains(text)).unwrap();
            let col = screen[row].split(text).next().unwrap().chars().count();
            let press = ev(MouseKind::Press(MouseButton::Left), col as u16, row as u16);
            app.a_while_later(AREA);
            app.on_mouse(press, AREA)
        };
        assert_eq!(click(&mut app, "shop-web"), vec![]);
        let inside = folder_field(&app).value();
        assert!(
            inside.starts_with(&of) && inside.contains("shop-web"),
            "{inside}"
        );
        assert_eq!(app.folder_wanted(), Some(inside.clone()));
        see(&mut app, &inside, &["src"]);
        assert_eq!(click(&mut app, &format!("..  {root}")), vec![]);
        assert_eq!(folder_field(&app).value(), root);
        let open = app.texts.get("tui.input.folder_ok");
        let effects = click(&mut app, &open);
        assert_eq!(effects, vec![Effect::OpenFolder { text: root.into() }]);
    }

    #[test]
    fn tab_asks_for_completion_and_a_late_answer_is_dropped() {
        let (mut app, _, _) = split_app();
        open_folder_field(&mut app);
        let effects = app.on_keys(b"we\t\r", AREA);
        let [Effect::CompleteFolder { text }] = effects.as_slice() else {
            panic!("{effects:?}")
        };
        let typed = text.clone();
        let done = |text: &str| Completion {
            text: text.into(),
            candidates: Vec::new(),
        };
        app.folder_completed("something else", done("C:/yanlis/"));
        assert_eq!(folder_field(&app).value(), typed);
        app.folder_completed(&typed, done("C:/dogru/"));
        assert_eq!(folder_field(&app).value(), "C:/dogru/");
    }

    #[test]
    fn right_click_with_a_selection_copies_it_instead() {
        let (mut app, _, _) = split_app();
        write_lines(&mut app, &sid('a'), &["kopya metni"]);
        app.on_mouse(press(23, 2), AREA);
        app.on_mouse(drag(27, 2), AREA);
        app.on_mouse(release(27, 2), AREA);
        assert_eq!(
            app.on_mouse(right(30, 6), AREA),
            vec![Effect::Copy {
                text: "kopya".into()
            }]
        );
        assert!(
            app.selection.is_none(),
            "the selection is cleared after copying"
        );
    }

    #[test]
    fn pasted_text_uses_enter_for_line_breaks_and_bracketed_paste_when_asked() {
        let (mut app, _, _) = split_app();
        assert_eq!(
            app.paste_bytes(&sid('a'), "bir\r\niki\nüç"),
            "bir\riki\rüç".as_bytes().to_vec()
        );
        app.on_output(&sid('a'), b"\x1b[?2004h");
        assert_eq!(
            app.paste_bytes(&sid('a'), "a\nb"),
            b"\x1b[200~a\rb\x1b[201~".to_vec()
        );
        assert_eq!(
            app.paste_bytes(&sid('a'), "x\x1b[201~y"),
            b"\x1b[200~x[201~y\x1b[201~".to_vec(),
            "a pasted end marker cannot end the paste early"
        );
    }

    #[test]
    fn a_closed_panes_session_is_listed_and_a_click_brings_it_back() {
        let (mut app, left, right) = split_app();
        app.set_workspaces(Vec::new());
        app.assign(right, sid('b'), "web".into(), 40, 20);
        app.layout.tabs[0].focus = left;
        app.on_keys(b"\x02x", AREA);
        assert_eq!(app.hidden_sessions(), vec![sid('a')]);
        // Below what still has a pane.
        let effects = click_on(&mut app, Target::Terminal(1));
        assert!(effects.contains(&Effect::SaveLayout));
        assert!(app.hidden_sessions().is_empty());
        let shown = app.focused_pane().unwrap();
        assert_ne!(shown, right);
        assert_eq!((app.layout.tabs.len(), app.layout.active_tab), (2, 1));
        assert_eq!(app.session_in(shown), Some(&sid('a')));
    }

    #[test]
    fn ended_sessions_are_not_listed_as_background() {
        let (mut app, left, _) = split_app();
        app.layout.tabs[0].focus = left;
        app.on_keys(b"\x02x", AREA);
        app.on_ended(&sid('a'), Some(0));
        assert!(app.hidden_sessions().is_empty());
    }

    fn click_at_time(app: &mut App, col: u16, row: u16, at: std::time::Instant) -> Vec<Effect> {
        let mut effects = app.on_mouse_at(press(col, row), AREA, at);
        effects.extend(app.on_mouse_at(release(col, row), AREA, at));
        effects
    }

    #[test]
    fn double_click_copies_a_word_and_triple_click_the_line() {
        let (mut app, _, _) = split_app();
        write_lines(
            &mut app,
            &sid('a'),
            &["cd C:\\proje\\ön-yüz && ls", "(src/main.rs:12) tamam"],
        );
        let t0 = std::time::Instant::now();
        let ms = |n| t0 + std::time::Duration::from_millis(n);
        // Inner area starts at (23, 2); column 23 + 6 is inside "C:\proje\ön-yüz".
        assert!(click_at_time(&mut app, 29, 2, ms(0)).is_empty());
        assert_eq!(
            click_at_time(&mut app, 29, 2, ms(200)),
            vec![Effect::Copy {
                text: "C:\\proje\\ön-yüz".into()
            }]
        );
        assert_eq!(
            click_at_time(&mut app, 29, 2, ms(350)),
            vec![Effect::Copy {
                text: "cd C:\\proje\\ön-yüz && ls".into()
            }]
        );
        // Inside the parentheses the word stops at them.
        assert!(click_at_time(&mut app, 26, 3, ms(2000)).is_empty());
        assert_eq!(
            click_at_time(&mut app, 26, 3, ms(2100)),
            vec![Effect::Copy {
                text: "src/main.rs:12".into()
            }]
        );
    }

    #[test]
    fn a_slow_second_click_is_a_new_single_click() {
        let (mut app, _, _) = split_app();
        write_lines(&mut app, &sid('a'), &["kelime"]);
        let t0 = std::time::Instant::now();
        assert!(click_at_time(&mut app, 24, 2, t0).is_empty());
        assert!(
            click_at_time(&mut app, 24, 2, t0 + std::time::Duration::from_millis(900)).is_empty()
        );
        assert!(app.selection.is_none());
    }

    // --- review fixes (session-3) ---

    #[test]
    fn a_selection_does_not_survive_its_pane_shrinking() {
        let (mut app, _, _) = split_app();
        write_lines(
            &mut app,
            &sid('a'),
            &["uzun bir satir burada", "ikinci", "ucuncu"],
        );
        app.on_mouse(press(50, 2), AREA);
        app.on_mouse(drag(55, 4), AREA);
        app.on_mouse(release(55, 4), AREA);
        assert!(app.selection.is_some());
        let narrow = Rect { width: 60, ..AREA };
        app.fit_sessions(narrow);
        assert!(
            app.selection.is_none(),
            "a resize drops the selection of that session"
        );
        let effects = app.on_mouse(right(30, 6), narrow);
        assert!(effects.is_empty() && app.overlay.is_some(), "{effects:?}");
    }

    #[test]
    fn selection_text_never_reads_outside_the_screen() {
        let (mut app, _, _) = split_app();
        write_lines(&mut app, &sid('a'), &["metin"]);
        app.selection = Some(Selection {
            session: sid('a'),
            inner: Rect::new(23, 1, 80, 40),
            anchor: (0, 60),
            head: (35, 70),
        });
        let _ = app.selection_text();
    }

    #[test]
    fn a_double_click_on_blank_space_leaves_the_clipboard_alone() {
        let (mut app, _, _) = split_app();
        write_lines(&mut app, &sid('a'), &["a"]);
        let t0 = std::time::Instant::now();
        let ms = |n| t0 + std::time::Duration::from_millis(n);
        click_at_time(&mut app, 40, 11, ms(0));
        assert!(click_at_time(&mut app, 40, 11, ms(100)).is_empty());
        assert!(
            click_at_time(&mut app, 40, 11, ms(200)).is_empty(),
            "triple click on an empty line"
        );
        assert!(app.notice.is_none());
    }

    #[test]
    fn clicks_are_timed_when_they_arrive_not_when_handled() {
        let (mut app, _, _) = split_app();
        write_lines(&mut app, &sid('a'), &["kelime"]);
        let t0 = std::time::Instant::now();
        app.on_keys_at(b"\x1b[<0;25;3M\x1b[<0;25;3m", AREA, t0);
        let effects = app.on_keys_at(
            b"\x1b[<0;25;3M\x1b[<0;25;3m",
            AREA,
            t0 + std::time::Duration::from_millis(150),
        );
        assert_eq!(
            effects,
            vec![Effect::Copy {
                text: "kelime".into()
            }]
        );
    }

    #[test]
    fn a_waiting_escape_has_a_fixed_deadline() {
        let (mut app, _, _) = split_app();
        let t0 = std::time::Instant::now();
        assert!(app.escape_due().is_none());
        app.on_keys_at(b"\x1b", AREA, t0);
        let due = app.escape_due().unwrap();
        assert_eq!(due, t0 + ESCAPE_WAIT);
        app.on_output(&sid('a'), b"busy output");
        app.on_keys_at(b"", AREA, t0 + std::time::Duration::from_millis(10));
        assert_eq!(
            app.escape_due(),
            Some(due),
            "other activity does not move the deadline"
        );
        app.on_idle(AREA);
        assert!(app.escape_due().is_none());
    }

    #[test]
    fn a_border_grabbed_on_either_side_follows_the_mouse_exactly() {
        for grab in [60, 61] {
            let (mut app, _, _) = split_app();
            app.on_mouse(press(grab, 11), AREA);
            app.on_mouse(drag(grab + 10, 11), AREA);
            app.on_mouse(release(grab + 10, 11), AREA);
            let rects = pane_rects(
                app.layout.active().unwrap(),
                model_rect(panes_area(AREA, false)),
            );
            assert_eq!(
                rects[1].1.x, 71,
                "grabbed at {grab}: the border moved 10 cells"
            );
        }
    }

    #[test]
    fn a_selection_starting_on_the_right_half_of_a_wide_character_keeps_it() {
        let (mut app, _, _) = split_app();
        app.on_output(&sid('a'), "ab\u{4e2d}\u{6587}cd".as_bytes());
        // Columns: a=0 b=1, the first wide character takes 2-3, the second 4-5, c=6.
        app.on_mouse(press(23 + 3, 2), AREA);
        app.on_mouse(drag(23 + 6, 2), AREA);
        assert_eq!(
            app.on_mouse(release(23 + 6, 2), AREA),
            vec![Effect::Copy {
                text: "\u{4e2d}\u{6587}c".into()
            }]
        );
    }

    #[test]
    fn right_click_does_not_copy_a_selection_that_is_no_longer_shown() {
        let (mut app, left, _) = split_app();
        write_lines(&mut app, &sid('a'), &["gizli metin"]);
        app.on_mouse(press(23, 2), AREA);
        app.on_mouse(drag(27, 2), AREA);
        app.on_mouse(release(27, 2), AREA);
        app.layout.tabs[0].focus = left;
        app.on_mouse(press(23, 2), AREA);
        app.on_mouse(drag(27, 2), AREA);
        app.on_mouse(release(27, 2), AREA);
        app.command(TuiCommand::ClosePane, AREA, &mut Vec::new());
        let effects = app.on_mouse(right(80, 11), AREA);
        assert!(
            !effects.iter().any(|e| matches!(e, Effect::Copy { .. })),
            "{effects:?}"
        );
    }

    #[test]
    fn utf8_mouse_encoding_sends_large_coordinates_as_utf8() {
        let (mut app, _, _) = split_app();
        app.on_output(&sid('a'), b"\x1b[?1000h\x1b[?1005h");
        let narrow = MouseEvent {
            kind: MouseKind::Press(MouseButton::Left),
            col: 30,
            row: 5,
            mods: 0,
        };
        let bytes = encode_mouse(
            narrow,
            120,
            5,
            MouseProtocolMode::PressRelease,
            MouseProtocolEncoding::Utf8,
        )
        .unwrap();
        let text = String::from_utf8(bytes).expect("valid UTF-8");
        assert_eq!(
            text,
            format!(
                "\x1b[M{}{}{}",
                char::from(32),
                char::from_u32(32 + 121).unwrap(),
                char::from(32 + 6)
            )
        );
    }

    #[test]
    fn x10_mode_gets_plain_presses_only() {
        let press = |kind, mods| MouseEvent {
            kind,
            col: 1,
            row: 1,
            mods,
        };
        let enc = |e| {
            encode_mouse(
                e,
                1,
                1,
                MouseProtocolMode::Press,
                MouseProtocolEncoding::Default,
            )
        };
        assert!(
            enc(press(MouseKind::WheelUp, 0)).is_none(),
            "X10 has no wheel"
        );
        assert_eq!(
            enc(press(MouseKind::Press(MouseButton::Left), 4)),
            Some(vec![0x1b, b'[', b'M', 32, 34, 34]),
            "X10 reports no modifiers"
        );
    }

    #[test]
    fn a_session_is_attached_at_the_size_of_its_pane_in_any_tab() {
        let (mut app, _, _) = split_app();
        // The left pane (22,1,39,28) shows 37x26 inside its border.
        assert_eq!(app.view_size(&sid('a'), AREA), Some((37, 26)));
        let tab = app.layout.new_tab("2");
        app.layout.assign(tab, sid('b'));
        app.layout.active_tab = 0;
        assert_eq!(
            app.view_size(&sid('b'), AREA),
            Some((76, 26)),
            "a pane in another tab"
        );
        assert!(
            app.fit_sessions(AREA)
                .iter()
                .all(|e| !matches!(e, Effect::Resize { session, .. } if *session == sid('a'))),
            "no second resize for a session attached at its pane size"
        );
    }

    #[test]
    fn sessions_from_elsewhere_are_listed_but_attached_only_when_brought_back() {
        let (mut app, _, _) = split_app();
        app.set_workspaces(Vec::new());
        app.add_unattached(sid('c'), "disari".into());
        assert_eq!(app.hidden_sessions(), vec![sid('c')]);
        assert!(
            !app.sessions.contains_key(&sid('c')),
            "not attached, so not resized"
        );
        assert_eq!(
            app.alias_of(&sid('c')),
            Some("disari"),
            "its name is known for the list"
        );
        let effects = click_on(&mut app, Target::Terminal(1));
        assert!(
            effects.contains(&Effect::Attach {
                session: sid('c'),
                alias: "disari".into()
            }),
            "{effects:?}"
        );
        assert!(app.hidden_sessions().is_empty());
        assert_eq!(app.session_in(app.focused_pane().unwrap()), Some(&sid('c')));
    }

    fn running(list: &[(char, &str)]) -> Vec<(SessionId, String)> {
        list.iter()
            .map(|(id, alias)| (sid(*id), (*alias).to_owned()))
            .collect()
    }

    /// A terminal opened from the browser, or with `weavr session start`, gets a tab of its own
    /// and is brought to the front.
    #[test]
    fn a_session_started_elsewhere_opens_in_front_in_its_own_tab() {
        let (mut app, _, _) = split_app();
        let known = [('a', "api")];
        assert_eq!(app.sync_running(running(&known)), vec![]);
        let now = [('a', "api"), ('c', "yeni")];
        let effects = app.sync_running(running(&now));
        let attach = Effect::Attach {
            session: sid('c'),
            alias: "yeni".into(),
        };
        assert_eq!(effects, vec![attach, Effect::SaveLayout]);
        assert_eq!(app.layout.tabs.len(), 2);
        assert_eq!(app.session_in(app.focused_pane().unwrap()), Some(&sid('c')));
        assert!(app.hidden_sessions().is_empty());
        assert_eq!(app.sync_running(running(&now)), vec![], "only once");
    }

    /// What is typed must not land in a terminal that has just come to the front.
    #[test]
    fn a_new_tab_waits_behind_while_the_person_types_or_a_window_is_open() {
        let (mut app, _, _) = split_app();
        app.sync_running(running(&[('a', "api")]));
        app.on_keys(b"l", AREA);
        app.sync_running(running(&[('a', "api"), ('c', "yeni")]));
        assert_eq!((app.layout.tabs.len(), app.layout.active_tab), (2, 0));

        let (mut app, _, _) = split_app();
        app.sync_running(running(&[('a', "api")]));
        app.show_text("x".into());
        app.sync_running(running(&[('a', "api"), ('c', "yeni")]));
        assert_eq!((app.layout.tabs.len(), app.layout.active_tab), (2, 0));
    }

    /// Opening a workspace shows the tab that was open, with what was started meanwhile beside.
    #[test]
    fn what_was_started_while_the_interface_was_closed_has_a_tab_too() {
        let (mut app, _, _) = split_app();
        let effects = app.sync_running(running(&[('a', "api"), ('c', "yeni")]));
        assert_eq!(effects.len(), 2, "{effects:?}");
        assert_eq!((app.layout.tabs.len(), app.layout.active_tab), (2, 0));
    }

    #[test]
    fn a_session_whose_pane_was_closed_stays_in_the_background_list() {
        let (mut app, left, _) = split_app();
        app.focus(left);
        app.command(TuiCommand::ClosePane, AREA, &mut Vec::new());
        let hidden = app.hidden_sessions();
        assert_eq!(hidden.len(), 1);
        // The interface was closed and opened again: only listed, not attached.
        app.sessions.remove(&hidden[0]);
        let effects = app.sync_running(running(&[('a', "api")]));
        assert_eq!((effects, app.layout.tabs.len()), (vec![], 1));
        assert_eq!(app.hidden_sessions(), hidden);
        app.sync_running(running(&[]));
        assert!(
            app.hidden_sessions().is_empty(),
            "ended ones leave the list"
        );
    }
}
