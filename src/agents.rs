//! Agents in sessions (`adapter-1`) as `weavr agents`, `weavr ask` and the MCP tools ask the
//! service for them. The service finds and asks them; nothing is decided here (WR-ARC-02).

use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde::Serialize;
use weavr_types::{AgentState, AnswerSource, Provider};

use crate::commands::{
    self, DEFAULT_SIZE, EXIT_REFUSED, EXIT_UNEXPECTED, EXIT_USAGE, Failure, bad_alias, failure,
    printable, start_failure, unexpected,
};
pub use crate::ipc::AgentView as Agent;
use crate::ipc::{AgentAnswer, Asker, Connection, FeatureView, Request, Response, SessionView};
use crate::messages::Messages;

/// `--json` and MCP form of an agent. Field names are a contract.
#[derive(Debug, Serialize)]
pub struct AgentJson {
    pub session_id: String,
    pub alias: String,
    /// What the session is for, in its owner's words (`session-5`).
    pub description: Option<String>,
    pub workspace: String,
    /// As commands take it (`Provider::id`).
    pub provider: &'static str,
    pub conversation: Option<String>,
    pub state: AgentState,
    /// The session this list was asked for from (`adapter-3` K-7).
    pub current: bool,
}

impl From<&Agent> for AgentJson {
    fn from(a: &Agent) -> AgentJson {
        AgentJson {
            session_id: a.session.id.clone(),
            alias: a.session.alias.clone(),
            description: a.session.description.clone(),
            workspace: a.session.workspace.to_string_lossy().into_owned(),
            provider: a.provider.id(),
            conversation: a.conversation.clone(),
            state: a.state,
            current: a.current,
        }
    }
}

/// `--json` and MCP form of an answer.
#[derive(Debug, Serialize)]
pub struct AnswerJson {
    pub session_id: String,
    pub alias: String,
    /// As in [`AgentJson`].
    pub provider: &'static str,
    pub answer: String,
    pub source: AnswerSource,
    pub conversation: Option<String>,
}

impl From<AgentAnswer> for AnswerJson {
    fn from(a: AgentAnswer) -> AnswerJson {
        AnswerJson {
            session_id: a.agent.session.id,
            alias: a.agent.session.alias,
            provider: a.agent.provider.id(),
            answer: a.text,
            source: a.source,
            conversation: a.conversation,
        }
    }
}

/// Why the service did not give its result. Surfaces turn these into their own messages
/// and codes; the reason codes are the same everywhere (AC-6).
#[derive(Debug)]
pub enum CoreError {
    NotFound,
    Ambiguous(Vec<SessionView>),
    NoAgent(Box<SessionView>),
    /// The caller answers a question itself now.
    Answering,
    /// The agent was not asked, or did not answer.
    Refused {
        code: String,
        detail: String,
        agent: Box<Agent>,
    },
    /// The running service is from before this request existed.
    OlderService,
    Unexpected(String),
}

impl CoreError {
    /// The stable reason code (`not_found`, `no_agent`, `read_only_unverified`, …).
    pub fn code(&self) -> &str {
        match self {
            CoreError::NotFound => "not_found",
            CoreError::Ambiguous(_) => "ambiguous",
            CoreError::NoAgent(_) => "no_agent",
            CoreError::Answering => "answering_question",
            CoreError::Refused { code, .. } => code,
            CoreError::OlderService => "older_service",
            CoreError::Unexpected(_) => "unexpected",
        }
    }
}

async fn call(conn: &mut Connection, request: Request) -> Result<Response, CoreError> {
    conn.call(request)
        .await
        .map_err(|e| CoreError::Unexpected(e.to_string()))
}

/// What a reply that is not the wanted one means; `session` is the one asked about.
fn refused(reply: Response, session: Option<&SessionView>) -> CoreError {
    match reply {
        Response::NotFound => CoreError::NotFound,
        Response::Ambiguous { candidates } => CoreError::Ambiguous(candidates),
        Response::AgentRefused {
            code,
            detail,
            agent,
        } => CoreError::Refused {
            code,
            detail,
            agent,
        },
        Response::Error { code } => match (code.as_str(), session) {
            ("no_agent", Some(session)) => CoreError::NoAgent(Box::new(session.clone())),
            ("answering_question", _) => CoreError::Answering,
            ("invalid_request" | "unsupported_request", _) => CoreError::OlderService,
            _ => CoreError::Unexpected(code),
        },
        other => CoreError::Unexpected(format!("{other:?}")),
    }
}

/// Agents running in this computer's sessions (`weavr agents`, MCP `list_agents`).
pub async fn list(conn: &mut Connection) -> Result<Vec<Agent>, CoreError> {
    match call(conn, Request::Agents).await? {
        Response::Agents { agents } => Ok(agents),
        other => Err(refused(other, None)),
    }
}

/// Finds one running session by alias or id, without asking (for MCP).
pub async fn resolve(conn: &mut Connection, target: &str) -> Result<SessionView, CoreError> {
    let target = target.to_owned();
    match call(conn, Request::Resolve { target }).await? {
        Response::Session { session } => Ok(*session),
        other => Err(refused(other, None)),
    }
}

/// The agent in `session`.
pub async fn agent_in(conn: &mut Connection, session: &SessionView) -> Result<Agent, CoreError> {
    list(conn)
        .await?
        .into_iter()
        .find(|a| a.session.id == session.id)
        .ok_or_else(|| CoreError::NoAgent(Box::new(session.clone())))
}

/// The agent in `session` and its feature table (`weavr agents features`).
pub async fn features(
    conn: &mut Connection,
    session: &SessionView,
) -> Result<(Agent, Vec<FeatureView>), CoreError> {
    let target = session.id.clone();
    match call(conn, Request::AgentFeatures { target }).await? {
        Response::AgentFeatures { agent, features } => Ok((*agent, features)),
        other => Err(refused(other, Some(session))),
    }
}

/// Whether this process may put a question to another session: not from a run or a session that
/// answers one itself (`adapter-3` K-8). Asked before every question, here or to a teammate.
pub async fn may_ask(conn: &mut Connection) -> Result<(), CoreError> {
    if std::env::var_os(weavr_types::ANSWERING_ENV).is_some() {
        return Err(CoreError::Answering);
    }
    match call(conn, Request::MayAsk).await? {
        Response::Error { code } if code == "answering_question" => Err(CoreError::Answering),
        // Also from a service that is older than this question.
        _ => Ok(()),
    }
}

/// Asks the agent in `session` read-only (`weavr ask`, MCP `ask_agent`).
pub async fn ask(
    conn: &mut Connection,
    session: &SessionView,
    question: &str,
    asker: Asker,
    timeout_secs: u64,
) -> Result<AgentAnswer, CoreError> {
    let request = Request::AskAgent {
        target: session.id.clone(),
        question: question.to_owned(),
        asker,
        timeout_secs,
    };
    match call(conn, request).await? {
        Response::Answered(answer) => Ok(*answer),
        other => Err(refused(other, Some(session))),
    }
}

/// An agent to be started (`adapter-8`).
pub(crate) struct New {
    pub tool: String,
    pub task: Option<String>,
    pub model: Option<String>,
    pub name: Option<String>,
    /// This folder without one.
    pub cwd: Option<PathBuf>,
}

/// Why none was started: the stable reason code, and what is said about it.
pub(crate) struct NotStarted {
    pub code: String,
    pub failure: Failure,
}

impl From<Failure> for NotStarted {
    fn from(failure: Failure) -> NotStarted {
        let code = "unexpected".into();
        NotStarted { code, failure }
    }
}

/// The stable names of the tools that can be started.
pub(crate) async fn startable(conn: &mut Connection) -> Vec<String> {
    match call(conn, Request::AgentTools).await {
        Ok(Response::AgentTools { starting, .. }) if !starting.is_empty() => starting,
        _ => Provider::ALL.map(|p| p.id().to_owned()).to_vec(),
    }
}

/// What the tool in `session` does, as its screen shows it. Asked again and again, so it is the
/// question that costs the service least.
async fn state_in(conn: &mut Connection, session: &SessionView) -> Result<AgentState, CoreError> {
    let stages = match call(conn, Request::Stages).await? {
        Response::Stages { stages } => stages,
        other => return Err(refused(other, Some(session))),
    };
    let found = stages.into_iter().find(|s| s.session_id == session.id);
    let missing = || CoreError::NoAgent(Box::new(session.clone()));
    let stage = found.ok_or_else(missing)?.stage;
    Ok(stage.map_or(AgentState::Unknown, AgentState::from))
}

/// Starts an agent in a terminal of its own (`weavr agents start`, MCP `start_agent`).
pub(crate) async fn start(
    conn: &mut Connection,
    m: &Messages,
    new: New,
) -> Result<SessionView, NotStarted> {
    let refused = |code: &str, failure| NotStarted {
        code: code.to_owned(),
        failure,
    };
    let answering = || {
        let why = failure(EXIT_REFUSED, m.get("error.answering_only"));
        refused("answering_question", why)
    };
    // The separate run for a question carries a mark, wherever it asks from.
    if std::env::var_os(weavr_types::ANSWERING_ENV).is_some() {
        return Err(answering());
    }
    let cwd = match new.cwd {
        Some(dir) => std::path::absolute(dir),
        None => std::env::current_dir(),
    };
    let cwd = cwd.map_err(|e| unexpected(m, e))?;
    let request = Request::StartAgent {
        tool: new.tool.clone(),
        model: new.model,
        task: new.task,
        alias: new.name.clone(),
        cwd: cwd.clone(),
        cols: DEFAULT_SIZE.0,
        rows: DEFAULT_SIZE.1,
    };
    match conn.call(request).await.map_err(|e| unexpected(m, e))? {
        Response::Session { session } => Ok(*session),
        Response::Error { code } if code == "answering_question" => Err(answering()),
        Response::Error { code } if commands::unknown_to_service(&code) => {
            let why = failure(EXIT_UNEXPECTED, m.get("error.older_service"));
            Err(refused("older_service", why))
        }
        Response::Error { code } if code == "invalid_alias" => {
            let name = new.name.as_deref().unwrap_or_default();
            Err(refused(&code, bad_alias(m, name)))
        }
        Response::Error { code } if code == "unknown_tool" => {
            let tools = startable(conn).await.join(", ");
            let values = [("tool", &*printable(&new.tool)), ("tools", &*tools)];
            let why = failure(EXIT_USAGE, m.fmt("error.cannot_start", &values));
            Err(refused(&code, why))
        }
        Response::Error { code } => Err(refused(&code, start_failure(m, &code, &new.tool, &cwd))),
        other => Err(unexpected(m, format!("{other:?}")).into()),
    }
}

/// How waiting for an agent ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Waited {
    Idle,
    /// It asks its owner something.
    Blocked,
    /// It ended, or its terminal did.
    Gone,
    /// Still at work when the time was over.
    Busy,
    /// When the time was over, its screen did not tell.
    Unknown,
}

/// `--json` and MCP form.
#[derive(Debug, Serialize)]
pub struct WaitedJson {
    pub session_id: String,
    pub alias: String,
    pub state: Waited,
}

impl WaitedJson {
    pub fn new(session: &SessionView, state: Waited) -> WaitedJson {
        WaitedJson {
            session_id: session.id.clone(),
            alias: session.alias.clone(),
            state,
        }
    }
}

const LOOK: Duration = Duration::from_secs(1);
/// Between two steps an agent looks idle for a moment.
const QUIET: Duration = Duration::from_secs(3);
/// One that was not seen at work may not have begun yet, above all right after its start.
const QUIET_UNSEEN: Duration = Duration::from_secs(6);
const STARTING: Duration = Duration::from_secs(15);

/// Whether an agent that looks the same for `quiet` is done. `age`: of its terminal.
fn is_done(state: AgentState, quiet: Duration, seen_busy: bool, age: Duration) -> Option<Waited> {
    match state {
        AgentState::Blocked if quiet >= QUIET => Some(Waited::Blocked),
        AgentState::Idle if seen_busy && quiet >= QUIET => Some(Waited::Idle),
        AgentState::Idle if quiet >= QUIET_UNSEEN && age >= STARTING => Some(Waited::Idle),
        _ => None,
    }
}

/// Waits until the agent in `session` stops working (`weavr agents wait`, MCP `wait_for_agent`).
pub async fn wait(
    conn: &mut Connection,
    session: &SessionView,
    timeout: Duration,
) -> Result<Waited, CoreError> {
    let began = Instant::now();
    let (mut last, mut since) = (AgentState::Unknown, began);
    let (mut seen, mut seen_busy) = (false, false);
    loop {
        let age = crate::output::now_ms().saturating_sub(session.started_at_ms);
        let age = Duration::from_millis(u64::try_from(age).unwrap_or_default());
        match state_in(conn, session).await {
            Ok(state) => {
                seen = true;
                if state != last {
                    (last, since) = (state, Instant::now());
                }
                seen_busy |= last == AgentState::Busy;
                if let Some(done) = is_done(last, since.elapsed(), seen_busy, age) {
                    return Ok(done);
                }
            }
            // A program that has just been started is not an agent yet.
            Err(CoreError::NoAgent(_)) if age < STARTING => {}
            Err(CoreError::NoAgent(_)) => return Ok(Waited::Gone),
            Err(e) => return Err(e),
        }
        if began.elapsed() + LOOK > timeout {
            return Ok(match last {
                AgentState::Unknown if seen => Waited::Unknown,
                _ => Waited::Busy,
            });
        }
        tokio::time::sleep(LOOK).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `adapter-8` AC-5.
    #[test]
    fn waiting_ends_only_when_the_work_did() {
        let secs = Duration::from_secs;
        let (old, new) = (secs(600), secs(4));
        // Right after the start nothing was seen yet, and that is not the end.
        assert_eq!(is_done(AgentState::Idle, secs(4), false, new), None);
        assert_eq!(is_done(AgentState::Idle, secs(10), false, secs(10)), None);
        assert_eq!(is_done(AgentState::Idle, secs(1), true, old), None);
        for state in [AgentState::Busy, AgentState::Unknown] {
            assert_eq!(is_done(state, secs(500), true, old), None);
        }
        let idle = Some(Waited::Idle);
        assert_eq!(is_done(AgentState::Idle, secs(3), true, new), idle);
        assert_eq!(is_done(AgentState::Idle, secs(6), false, old), idle);
        let blocked = Some(Waited::Blocked);
        assert_eq!(is_done(AgentState::Blocked, secs(3), false, new), blocked);
    }
}
