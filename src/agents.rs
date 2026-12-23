//! Agents in sessions (`adapter-1`) as `weavr agents`, `weavr ask` and the MCP tools ask the
//! service for them. The service finds and asks them; nothing is decided here (WR-ARC-02).

use serde::Serialize;
use weavr_types::{AgentState, AnswerSource};

pub use crate::ipc::AgentView as Agent;
use crate::ipc::{AgentAnswer, Asker, Connection, FeatureView, Request, Response, SessionView};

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
