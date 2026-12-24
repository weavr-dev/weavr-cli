//! State of the terminal interface: layout, session screens and what keys do (K-9).
//! No terminal and no I/O here; the caller carries out the returned effects.

mod actions;
mod menus;
mod mouse;
#[cfg(test)]
mod tests;
mod typing;

use std::collections::HashMap;
use std::num::NonZeroU16;
use std::path::{Path, PathBuf};

use ratatui::layout::Rect;
use weavr_types::{Alias, Layout, PaneId, SessionId, SplitHandle, pane_rects, workspace_key};

use super::asking::Asking;
use super::begun::Begun;
use super::browsers::Browsers;
use super::ended::{Again, Endings};
use super::find::HISTORY_LINES;
use super::folders::{Completion, Inside};
use super::hits::{self, Labels, Target};
use super::keys::KeyParser;
use super::keysheet::HelpAt;
use super::launch::What;
use super::meant::Meant;
use super::overlay::{Action, Overlay, Panel, Purpose};
use super::panels::TeamState;
use super::questions::{Decision, Questions};
use super::shares::Shares;
use super::sharing::ShareForm;
use super::shown::{Alone, NAMES_FROM, Shown};
use super::theme::{self, AUTO, Colours, Theme};
use super::toasts::{Opens, Toasts};
use super::tree::{Elsewhere, sidebar_width};
use super::watch::{Mark, Watch};
use super::welcome::Welcome;

use crate::ipc::Request;
use crate::messages::Messages;
use crate::settings::Settings;
use crate::team::{Change, TeamShare};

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
    /// Ask what this background work did so far.
    LookAt {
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
    /// Ask in which of these sessions something goes on; in all when there is none.
    WhatGoesOn {
        sessions: Vec<SessionId>,
        why: super::closing::Purpose,
    },
    /// End those in which nothing goes on.
    EndIdle {
        sessions: Vec<SessionId>,
    },
    /// Leave, and start the service again.
    Restart,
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
    /// Those on this computer that only a template describes.
    pub other_tools: Vec<crate::ipc::OtherTool>,
    /// Those of them that take questions, once the service said so.
    pub answering: Option<Vec<weavr_types::Provider>>,
    /// Tools followed through templates the person added, and files that cannot be read (A-3).
    pub added_agents: (Vec<String>, Vec<String>),
    /// Where the installed tools read the Weavr skill, once looked for.
    pub skill: Vec<crate::skill::Place>,
    pub(super) teaching: super::teaching::Teaching,
    pub labels: Labels,
    pub selection: Option<Selection>,
    /// The field that finds text in the terminal in use.
    pub(super) find: Option<super::find::Find>,
    pub notice: Option<Notice>,
    /// Teammates' questions (`conversation-2`).
    pub questions: Questions,
    /// Questions to teammates' agents, and what came of them.
    pub asking: Asking,
    /// The background work in the open window.
    pub(super) looked: Option<super::work::Looked>,
    pub shares: Shares,
    /// The person's own browsers (`remote-1`).
    pub browsers: Browsers,
    /// The choices of the share window.
    pub share: Option<ShareForm>,
    /// What teammates share with this person, by owner and name.
    pub team_shares: Vec<TeamShare>,
    /// What runs in other workspaces.
    pub elsewhere: Vec<Elsewhere>,
    /// What was closed and can still be taken back.
    pub closings: super::closing::Closings,
    /// To be done with the next turn of the loop.
    pub soon: Vec<Effect>,
    /// Weavr starts again when the interface is left.
    pub restarting: bool,
    /// Where each session is listed, and where it runs.
    pub places: HashMap<SessionId, super::tree::Listed>,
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

/// The area inside a pane's border.
pub(super) fn inner(r: Rect) -> Rect {
    Rect {
        x: r.x + 1,
        y: r.y + 1,
        width: r.width.saturating_sub(2),
        height: r.height.saturating_sub(2),
    }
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
            other_tools: Vec::new(),
            answering: None,
            skill: Vec::new(),
            teaching: Default::default(),
            added_agents: Default::default(),
            labels: Labels::from_messages(&texts),
            texts,
            selection: None,
            find: None,
            notice: None,
            questions: Questions::default(),
            asking: Asking::default(),
            looked: None,
            shares: Shares::default(),
            browsers: Browsers::default(),
            share: None,
            team_shares: Vec::new(),
            elsewhere: Vec::new(),
            closings: Default::default(),
            soon: Vec::new(),
            restarting: false,
            places: HashMap::new(),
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
        self.closings.leave();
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
            .find_map(|t| t.root.leaf(pane))
            .flatten()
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
        let at = tabs.position(|t| t.root.leaf(pane).is_some())?;
        let name = Alias::from_text(self.layout.tabs[at].title.as_deref()?)?;
        let there = self.running_in_tab(at);
        let taken = |n: &str| there.iter().any(|id| self.alias_of(id) == Some(n));
        Some(name.free(taken).to_string())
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
        shown.extend(tab.root.sessions());
        let focused = tab.root.leaf(tab.focus).flatten();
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
            shown.extend(tab.root.sessions());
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
        let hidden = hidden.into_iter().map(|(_, id)| id);
        hidden
            .filter(|id| !self.closings.has(id))
            .cloned()
            .collect()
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
                .find(|(pane, _)| tab.root.leaf(*pane) == Some(Some(id)))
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
        tabs.find_map(|(i, tab)| Some((i, tab.root.pane_of(id)?)))
    }

    fn shown_in_active_tab(&self, id: &SessionId) -> bool {
        let mut shown = Vec::new();
        if let Some(tab) = self.layout.active() {
            shown.extend(tab.root.sessions());
        }
        shown.contains(&id)
    }

    pub(super) fn running(&self, id: &SessionId) -> Option<&PaneSession> {
        self.sessions.get(id).filter(|s| s.ended.is_none())
    }

    pub(super) fn focus(&mut self, pane: PaneId) {
        if let Some(session) = self.session_in(pane).cloned() {
            self.agents.looked_at(session.as_str());
        }
        if let Some(tab) = self.layout.tabs.get_mut(self.layout.active_tab) {
            tab.focus = pane;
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
