//! Control messages between surfaces and the local service (K-4).

use std::fmt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use weavr_types::{
    AgentState, AnswerSource, ApprovalMode, Capability, Continues, Feature, Layout, Provider,
    SessionState, Support,
};

use crate::account::Account;
use crate::grants::Held;
use crate::watched::{QuestionView, StageView};

/// Version of the local protocol. A daemon refuses clients of another version (WR-CODE-13).
pub const PROTOCOL: u32 = 1;

/// What this build's service can be asked, as a number: it rises by one whenever a request is
/// added that a surface relies on. Within one [`PROTOCOL`] requests are only ever added, so a
/// service with a lower number still answers everything it knows. 0: from before the number.
///
/// 2: [`Request::Stages`], [`Request::Questions`]; what a [`SessionView`] was started with;
/// `empty` in [`Request::OpenWorkspace`]; revisions of layouts.
///
/// 3: last screens: [`Request::Attach`] to a session that ended, `ended` in
/// [`Request::OpenWorkspace`].
///
/// 4: [`Request::StartAgain`]; whether an agent's conversation goes on, in a [`SessionView`] and
/// in [`Response::Ended`]; panes keep the agents that ended with the service.
///
/// 5: [`Request::OrderWorkspaces`]; the place of a workspace in a [`WorkspaceView`].
///
/// 7: [`Request::Work`]; ids of background work in a [`StageView`].
///
/// 8: `go_on` in [`Request::OpenWorkspace`]; [`Request::GoingOn`]; the starter and the home of a
/// session in a [`SessionView`]; `app_available` in an [`UpdateView`].
pub const CONTRACT: u32 = 8;

/// Written by the running service to `daemon.json`; readable only by its user (K-1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DaemonFile {
    /// Named pipe name on Windows, socket path on Unix.
    pub endpoint: String,
    pub cookie: String,
    pub pid: u32,
    pub daemon_version: String,
    pub protocol: u32,
    pub instance: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum Request {
    /// The state of the link to the relay.
    LinkStatus,
    /// Re-read the account: a `weavr` from before the service logged in by itself wrote it.
    ReloadAccount,
    /// Stops the service. Accepted as the first message whatever the protocol version, so
    /// any later `weavr` can stop this one (Review Focus 1). Keep this variant forever.
    Shutdown {
        cookie: String,
    },
    Hello {
        protocol: u32,
        client_version: String,
        cookie: String,
    },
    ListSessions,
    /// Finds a running session by id or alias without changing it.
    Resolve {
        target: String,
    },
    StartSession {
        alias: Option<String>,
        program: Option<String>,
        args: Vec<String>,
        cwd: PathBuf,
        cols: u16,
        rows: u16,
    },
    /// Starts an AI tool in a terminal of its own (`adapter-8`); [`Response::Session`].
    StartAgent {
        /// Its stable name or that of its program.
        tool: String,
        /// As the tool calls it.
        model: Option<String>,
        /// What it begins with.
        task: Option<String>,
        alias: Option<String>,
        cwd: PathBuf,
        cols: u16,
        rows: u16,
    },
    Terminate {
        target: String,
    },
    Rename {
        target: String,
        alias: String,
    },
    /// Says what a session is for (`session-5`); an empty text takes it back. Only from a person.
    Describe {
        target: String,
        description: String,
    },
    /// Turns the connection into a view of one session (PR-3). A running one comes first, then
    /// the last one that ended by itself and whose last screen is still there: its stream is the
    /// size it was drawn for, that screen, and [`Response::Ended`].
    Attach {
        target: String,
        cols: u16,
        rows: u16,
    },
    /// During an attach: the view changed size.
    Resize {
        cols: u16,
        rows: u16,
    },
    StopDaemon,
    /// Opens a folder as a workspace (`Workspaces.open`).
    OpenWorkspace {
        path: PathBuf,
        cols: u16,
        rows: u16,
        /// A folder that is not stored yet begins without a shell.
        #[serde(default)]
        empty: bool,
        /// Panes also keep sessions that ended by themselves and whose last screen is still
        /// there, and those that ended with the service, whose screen is empty;
        /// `sessions` has them too, and [`Request::Attach`] shows it. Otherwise such panes are
        /// emptied, here and in the stored layout.
        #[serde(default)]
        ended: bool,
        /// With `ended`: what stopped with the service and can surely go on is started again
        /// first, in its pane, except the sessions named here. `None`: nothing starts.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        go_on: Option<Vec<String>>,
    },
    /// In which of these running sessions something goes on that closing them would end; of all
    /// when none is named. [`Response::GoingOn`]. What cannot be told goes on.
    GoingOn {
        sessions: Vec<String>,
    },
    /// Starts what ran in a session that ended once more, in a session of its own with the same
    /// name and folder. [`Response::Session`], or the code `nothing_to_continue`, or
    /// `still_running` when it has not ended.
    StartAgain {
        session: String,
        /// An AI tool takes up its conversation, as [`SessionView::continues`] says it can;
        /// otherwise it begins a new one.
        going_on: bool,
        cols: u16,
        rows: u16,
    },
    ListWorkspaces,
    /// Names a stored workspace; an empty title returns it to its folder's name.
    RenameWorkspace {
        path: PathBuf,
        title: String,
    },
    /// Gives the stored workspaces their places in the list, in this order; answered by
    /// [`Response::Saved`]. A folder that is not stored gets none, and one that is not named here
    /// loses its place.
    OrderWorkspaces {
        paths: Vec<PathBuf>,
    },
    /// Takes a workspace off the list; refused while sessions run in it.
    ForgetWorkspace {
        path: PathBuf,
    },
    SaveLayout {
        path: PathBuf,
        layout: Layout,
        /// The revision this layout was made from. The reply is then
        /// [`Response::LayoutSaved`], or the error `layout_changed` when another one is stored
        /// by now. `None`: the last one wins, and the reply is [`Response::Saved`].
        #[serde(default)]
        revision: Option<u64>,
    },
    /// Gives a teammate capabilities on one of this computer's sessions (`policy-1`). Refused
    /// when it comes from inside a session (OQ-19).
    Grant {
        /// Login; `None`: everyone on the team.
        grantee: Option<String>,
        what: ShareWhat,
        capabilities: Vec<Capability>,
        /// `None`: no end.
        duration_secs: Option<i64>,
        mode: ApprovalMode,
        team: Option<String>,
    },
    /// Takes a grant back, or one capability of it.
    Revoke {
        grant_id: String,
        capability: Option<String>,
    },
    /// Takes every grant of a session back.
    RevokeSession {
        target: String,
    },
    /// Whether the caller is a person and not a program started from a session (OQ-19): asked
    /// before a surface bothers its person with a question. The change itself is checked again.
    PersonCheck,
    /// Whether the caller may put a question to another session now: not while it answers a
    /// teammate's (`adapter-3` K-8).
    MayAsk,
    /// What the agents in the running sessions are doing, read from their screens
    /// (`adapter-2`); [`Response::Stages`] has stages and what each still runs in the
    /// background, with its name, never other screen text (A-7).
    Stages,
    /// What the background work with this id, from [`Request::Stages`], did so far
    /// (`adapter-11`): [`Response::Work`], or [`Response::NotFound`].
    Work {
        id: String,
    },
    /// Teammates' questions that wait for the owner, are being answered, or ended just now
    /// (`conversation-2`), oldest first; [`Response::Questions`].
    Questions,
    /// As [`Request::Stages`] and [`Request::Questions`], with the same objects in
    /// [`Response::Json`]: for surfaces from before those.
    AgentStages,
    OpenQuestions,
    /// Asks a teammate's session (`conversation-1`); the answer arrives later.
    AskRemote {
        owner: String,
        alias: String,
        session_id: String,
        text: String,
        /// A person asks and wants to hear how it ends: it is then `unread` in
        /// [`Request::Conversations`] until a surface has shown it. An agent looks itself.
        #[serde(default)]
        tell: bool,
    },
    /// One request this computer sent. A person who gets one that ended has read it: it is no
    /// longer `unread`, for any surface. A caller in a session does not change that, unless it
    /// asked the question on this same connection: then it waited for the answer.
    Conversation {
        request_id: String,
    },
    Conversations,
    CancelRequest {
        request_id: String,
    },
    /// Questions that came to this computer's sessions.
    Inbox,
    InboxShow {
        request_id: String,
    },
    /// The gates (a person only, OQ-19): accept or decline a question; release or discard a
    /// draft, as it is or edited.
    InboxAccept {
        request_id: String,
    },
    InboxDecline {
        request_id: String,
    },
    InboxRelease {
        request_id: String,
        text: Option<String>,
    },
    InboxDiscard {
        request_id: String,
    },
    /// Who may reach this computer from a browser (`remote-1`), and who does now. A new code
    /// and turning remote access on are a person's (OQ-19), the rest is not.
    RemoteStatus {},
    RemoteSet {
        on: bool,
    },
    /// Makes the code that introduces one browser.
    RemotePair,
    RemoteForget {
        /// Its id.
        browser: String,
    },
    /// What is known about newer versions of Weavr (`update-1`); [`Response::Update`], as for
    /// the two below. `look`: asks weavr.dev now, and installs nothing.
    UpdateStatus {
        look: bool,
    },
    /// Installs a newer version if there is one; takes as long as the download. A person's.
    UpdateNow,
    /// Whether newer versions are installed without being asked for. A person's.
    UpdateAutomatic {
        on: bool,
    },
    /// Starts logging this computer in; [`Response::LoginStarted`] has what to show. A person's,
    /// like everything that changes the account, its devices and its teams (OQ-19).
    LoginStart {
        server: String,
        /// This computer's name in the account.
        name: String,
        /// Development relays only: log in as this name.
        #[serde(default)]
        dev: Option<String>,
        /// Also when an account is still here that the relay no longer lets in.
        #[serde(default)]
        replace_removed: bool,
    },
    /// Asks once whether the login was confirmed. Asked again and again while a surface waits;
    /// without that nothing more comes of the login.
    LoginWait {
        login: String,
    },
    Logout,
    /// Whether the relay still knows this computer.
    AccountCheck,
    /// The account's computers, as the relay lists them.
    Devices,
    /// The computer with this name or id.
    DeviceFind {
        device: String,
    },
    /// `device` is an id here and below.
    DeviceRename {
        device: String,
        name: String,
    },
    /// Removing this computer logs it out.
    DeviceRemove {
        device: String,
    },
    /// The account's teams; [`Response::Teams`].
    Teams,
    /// Which team a person means by a name or an id, or by none (the active one), and which
    /// member by a login; [`Response::TeamFound`]. What comes below names both by id.
    TeamFind {
        #[serde(default)]
        team: Option<String>,
        #[serde(default)]
        member: Option<String>,
    },
    TeamMembers {
        team: String,
    },
    TeamInvites {
        team: String,
    },
    /// The sessions teammates share with this person.
    TeamSessions,
    /// Grants this account gave and got.
    Grants,
    /// Creates a team and makes it the active one.
    TeamCreate {
        name: String,
    },
    /// Makes a team the one commands act on.
    TeamUse {
        team: String,
    },
    /// Joins with an invite's code or link and makes the team the active one.
    TeamJoin {
        invite: String,
    },
    /// Invites `login`, or whoever has the code first; [`Response::TeamInvited`].
    TeamInvite {
        team: String,
        #[serde(default)]
        login: Option<String>,
        /// `None`: as long as the relay lets it.
        #[serde(default)]
        expires_in_secs: Option<i64>,
    },
    TeamUninvite {
        team: String,
        invite: String,
    },
    /// `role`: `admin` or `member`. A member is named by account id, here and below.
    TeamRole {
        team: String,
        member: String,
        role: String,
    },
    TeamRemove {
        team: String,
        member: String,
    },
    TeamLeave {
        team: String,
    },
    TeamTransfer {
        team: String,
        member: String,
    },
    TeamRename {
        team: String,
        name: String,
    },
    TeamDelete {
        team: String,
        /// The team's name as its person typed it.
        confirm_name: String,
    },
    /// The grants this computer made, from the service's own copy: no network. Their approval mode
    /// always reads `manual` here; [`Request::Grants`] has the real one.
    SharesHere,
    /// The agents in this computer's running sessions; [`Response::Agents`].
    Agents,
    /// What Weavr can do with the agent in a session; [`Response::AgentFeatures`].
    AgentFeatures {
        target: String,
    },
    /// Asks the agent in a session of this computer, read-only and in a run of its own; the
    /// reply comes when it has answered: [`Response::Answered`] or [`Response::AgentRefused`].
    /// `no_agent`: none runs there. `answering_question`: the caller answers one itself now.
    AskAgent {
        target: String,
        question: String,
        asker: Asker,
        timeout_secs: u64,
    },
    /// Which AI tools take questions, and which others are followed; [`Response::AgentTools`].
    AgentTools,
    /// How the screen of the agent in a session is read (`adapter-7`); [`Response::Json`].
    AgentExplain {
        target: String,
    },
    /// The built-in template of a tool, by its name or its program's; [`Response::Json`].
    AgentTemplate {
        tool: String,
    },
    /// Any request this build does not know; never sent. The service answers it with the code
    /// `unsupported_request` and goes on.
    #[serde(other)]
    Unsupported,
}

/// Who puts a question, as the asked agent is told.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Asker {
    /// The owner of this computer, from the command line.
    Owner,
    /// Another agent on this computer.
    Agent,
}

/// An agent found in a running session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentView {
    pub session: SessionView,
    pub provider: Provider,
    /// The provider conversation that belongs to the session, when it can be told.
    #[serde(default)]
    pub conversation: Option<String>,
    /// Several conversations of this provider in the same folder and none named: which one
    /// belongs to the session cannot be told.
    #[serde(default)]
    pub ambiguous: bool,
    pub state: AgentState,
    /// Who asked for this runs inside the agent's session.
    #[serde(default)]
    pub current: bool,
}

/// What an adapter says about one of its features.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeatureView {
    pub feature: Feature,
    pub support: Support,
}

/// An agent's answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentAnswer {
    pub agent: AgentView,
    pub text: String,
    pub source: AnswerSource,
    /// The conversation it was given in.
    #[serde(default)]
    pub conversation: Option<String>,
}

/// A session as shown to users and scripts. Field names are a contract (`--json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionView {
    pub id: String,
    pub alias: String,
    pub workspace: PathBuf,
    pub state: SessionState,
    pub started_at_ms: i64,
    pub exit_code: Option<i32>,
    /// The session's process id while it runs; lets `weavr agents` find what runs inside it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    /// In [`Response::Sessions`]: it ended before any workspace layout had it, and its last
    /// screen is there. A surface that shows layouts gives it a pane, like a running one that it
    /// did not know.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unplaced: bool,
    /// What it is for, in its owner's words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// What was started in it, to start it again: in [`Response::Sessions`] and
    /// [`Response::Workspace`], and when attaching. `None`: the default shell, or not told. The
    /// arguments can hold private things: a surface does not print them unasked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub program: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    /// Whether the conversation of the AI tool that ended here can go on: in
    /// [`Response::Workspace`] and when attaching. `None`: it runs, no such tool was started
    /// here, or the service is an older one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub continues: Option<Continues>,
    /// It did not end by itself: the service ended, or the computer.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub left: bool,
    /// The id of the session from inside which it was started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_by: Option<String>,
    /// The folder of the workspace that lists it, where that is not `workspace`. It says where a
    /// surface shows it, and nothing about who may reach it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub home: Option<PathBuf>,
}

impl SessionView {
    /// The folder of the workspace that lists it.
    pub fn listed_in(&self) -> &Path {
        self.home.as_deref().unwrap_or(&self.workspace)
    }
}

/// A session that was to go on by itself: `new` took its place, or why it could not.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WentOn {
    pub old: String,
    pub alias: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refused: Option<String>,
}

/// A running session in which something goes on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GoingOnView {
    pub session_id: String,
    pub alias: String,
    /// The agent or the program, for people; empty when it cannot be told.
    pub what: String,
    /// What the agent does, when one is in it and its screen says so.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage: Option<weavr_types::Stage>,
    /// There is an agent in it.
    pub agent: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum Response {
    Link {
        state: LinkState,
    },
    Welcome {
        daemon_version: String,
        lost: Vec<SessionView>,
        /// The service's [`CONTRACT`].
        #[serde(default)]
        contract: u32,
    },
    Rejected {
        reason: String,
        daemon_version: String,
    },
    Sessions {
        sessions: Vec<SessionView>,
    },
    Session {
        session: Box<SessionView>,
    },
    Ambiguous {
        candidates: Vec<SessionView>,
    },
    NotFound,
    Stopped,
    Workspace {
        path: PathBuf,
        layout: Box<Layout>,
        sessions: Vec<SessionView>,
        /// Tells this layout from every other one. 0: from a service before it.
        #[serde(default)]
        revision: u64,
        /// What was started again for `go_on`.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        went_on: Vec<WentOn>,
    },
    GoingOn {
        sessions: Vec<GoingOnView>,
    },
    Workspaces {
        workspaces: Vec<WorkspaceView>,
    },
    Saved,
    /// The layout is stored; `revision` is the one to name next time.
    LayoutSaved {
        revision: u64,
    },
    /// During an attach: the session's process ended.
    Ended {
        exit_code: Option<i32>,
        /// As in [`SessionView::continues`], now that it ended.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        continues: Option<Continues>,
    },
    Error {
        code: String,
    },
    /// A relay answer passed on as it came.
    Json {
        value: serde_json::Value,
    },
    Remote(Box<RemoteStatus>),
    Update(Box<UpdateView>),
    RemoteCode {
        code: PairCode,
        /// [`RemoteStatus::offer`] while the status is about this code.
        offer: u64,
        expires_in_secs: u32,
    },
    /// Remote access was turned off; every browser is cut.
    RemoteOff(RemoteCut),
    /// A browser was forgotten, and cut if it was connected.
    RemoteForgotten(RemoteCut),
    /// During an attach: a browser took the terminal's size, or gave it back. Views from
    /// before this message existed pass it over.
    Resized {
        cols: u16,
        rows: u16,
        by_browser: bool,
    },
    LoginStarted {
        /// Names it in [`Request::LoginWait`].
        login: String,
        /// The person enters this code at that address.
        user_code: String,
        verification_uri: String,
    },
    /// Not confirmed yet: ask again after this time.
    LoginWaiting {
        again_in_ms: u64,
    },
    LoggedIn {
        account: Box<Account>,
    },
    LoginRefused {
        /// The relay's word for it.
        reason: String,
    },
    /// This computer is in local use now. `relay`: why the relay could not be told.
    LoggedOut {
        relay: Option<RelayError>,
    },
    /// The relay was asked and did not do it, or did not answer.
    RelayRefused {
        error: RelayError,
    },
    Teams {
        /// As the relay lists them.
        teams: Vec<serde_json::Value>,
        /// The id of the one commands act on when none is named.
        active: Option<String>,
    },
    TeamFound {
        team: serde_json::Value,
        /// There if one was asked for.
        member: Option<serde_json::Value>,
    },
    TeamInvited {
        invite: serde_json::Value,
        link: String,
    },
    Shares {
        shares: Vec<Held>,
    },
    Stages {
        stages: Vec<StageView>,
    },
    Work {
        work: weavr_types::Work,
    },
    Questions {
        questions: Vec<QuestionView>,
    },
    Agents {
        agents: Vec<AgentView>,
    },
    AgentFeatures {
        agent: Box<AgentView>,
        features: Vec<FeatureView>,
    },
    Answered(Box<AgentAnswer>),
    /// The agent was not asked (`read_only_unverified`, `conversation_ambiguous`), or did not
    /// answer (`not_installed`, `timed_out`, `provider_error`, `unreadable_output`).
    AgentRefused {
        code: String,
        /// The provider's own words, or how long it was waited for.
        detail: String,
        agent: Box<AgentView>,
    },
    AgentTools {
        /// The tools that take questions.
        answering: Vec<Provider>,
        /// Names of tools followed through a file the person added.
        added: Vec<String>,
        /// Such files that cannot be read.
        broken: Vec<String>,
        /// The stable names of those that [`Request::StartAgent`] takes. Empty from a service
        /// that does not say.
        #[serde(default)]
        starting: Vec<String>,
        /// Those of them that have no adapter and are on this computer.
        #[serde(default)]
        others: Vec<OtherTool>,
    },
}

/// A tool that Weavr knows from a template only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OtherTool {
    /// What [`Request::StartAgent`] takes.
    pub id: String,
    pub name: String,
    pub program: String,
}

/// Why the relay did not do what it was asked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "detail", rename_all = "snake_case")]
pub enum RelayError {
    /// The credential is not (or no longer) valid: the device was removed or logged out.
    Unauthorized,
    Unreachable(String),
    /// The HTTP status and the relay's stable code.
    Failed(u16, String),
}

/// What cutting browsers off did.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteCut {
    /// If not, it may be undone after a restart of the service.
    pub saved: bool,
    /// Whether such a browser was here at all since remote access was turned on.
    pub used: bool,
    /// Names of the running sessions in which it had typed.
    pub typed_in: Vec<String>,
}

/// Newer versions of Weavr as the surfaces show them. A build is `<version>+<commit>`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateView {
    pub automatic: bool,
    /// The build of the running service.
    pub running: String,
    /// An installed one that is used once the service starts again.
    pub installed: Option<String>,
    /// One that could be installed; only known after a look.
    pub available: Option<String>,
    /// Milliseconds since the Unix epoch; 0: never.
    pub checked_at_ms: i64,
    /// Why the last look or installation came to nothing: a code.
    pub problem: Option<String>,
    /// A newer build of the desktop app that could be installed; only known after a look.
    #[serde(default)]
    pub app_available: Option<String>,
    /// The build of the desktop app that this request installed.
    #[serde(default)]
    pub app: Option<String>,
}

/// Remote access as this computer's surfaces show it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteStatus {
    pub on: bool,
    /// The longest connected first.
    pub connected: Vec<RemoteConnected>,
    pub browsers: Vec<RemoteBrowser>,
    /// The number of the last code, and what came of it.
    pub offer: u64,
    pub pairing: PairState,
    /// Another number than before says that a browser came, 0 that none did yet: the surfaces
    /// ring then.
    #[serde(default)]
    pub last_arrival: i64,
}

/// A browser that is connected now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteConnected {
    pub browser_id: String,
    pub label: String,
    pub since_ms: i64,
}

/// A code as it is shown: `7K3M-Q2XV-9TBD-H4NE`. It never gets into a log or an error text.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PairCode(pub String);

impl fmt::Debug for PairCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PairCode(..)")
    }
}

/// What came of the last code, for the surface that shows it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum PairState {
    /// No code was asked for yet.
    #[default]
    None,
    Waiting {
        expires_in_secs: u32,
    },
    Paired {
        browser_id: String,
        label: String,
    },
    Expired,
    /// Wrong codes used up its attempts.
    UsedUp,
    /// Remote access was turned off, or this computer left its account.
    Withdrawn,
    /// The browser knew the code, but could not be saved.
    NotSaved,
}

/// A paired browser, without its key. Times are milliseconds since the Unix epoch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteBrowser {
    pub id: String,
    pub label: String,
    pub paired_at_ms: i64,
    pub last_used_at_ms: i64,
}

/// What a grant is asked for (`policy-2` P-1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShareWhat {
    /// A running session, by name or id.
    Session(String),
    /// Every session in the workspace's folder.
    Workspace(PathBuf),
    /// Every session on this computer.
    Device,
}

impl ShareWhat {
    /// As the relay names the scope.
    pub fn kind(&self) -> &'static str {
        match self {
            ShareWhat::Session(_) => "session",
            ShareWhat::Workspace(_) => "workspace",
            ShareWhat::Device => "device",
        }
    }
}

/// A stored workspace as listed to users and scripts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceView {
    pub path: PathBuf,
    /// The name its owner gave it, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub tabs: usize,
    pub sessions_running: usize,
    pub updated_at_ms: i64,
    /// Where its owner put it. Surfaces list these first and the others after them by name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<u32>,
}

/// The local service's link to the relay (`relay-1` §4, `weavr status`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum LinkState {
    /// Not logged in: no link, by design.
    Local,
    Connecting,
    Connected {
        since_ms: i64,
    },
    Disconnected {
        retry_in_secs: u64,
        detail: String,
    },
    /// The relay no longer accepts this device; local use goes on.
    Removed,
    /// Logged in, but the credential cannot be read from the secure store (for example after
    /// a reboot on some systems): not the same as removed.
    CredentialMissing,
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn what_the_relay_said_arrives_as_it_was() {
        for error in [
            RelayError::Unauthorized,
            RelayError::Unreachable("no route".into()),
            RelayError::Failed(409, "last_owner".into()),
        ] {
            let reply = Response::RelayRefused { error };
            let text = serde_json::to_string(&reply).unwrap();
            assert_eq!(serde_json::from_str::<Response>(&text).unwrap(), reply);
        }
    }

    #[test]
    fn a_field_added_later_may_be_missing() {
        let text = r#"{"type": "TeamFind"}"#;
        let expected = Request::TeamFind {
            team: None,
            member: None,
        };
        assert_eq!(serde_json::from_str::<Request>(text).unwrap(), expected);
        let text = r#"{"type": "LoginStart", "server": "s", "name": "n", "later": 1}"#;
        assert!(serde_json::from_str::<Request>(text).is_ok());
    }
}
