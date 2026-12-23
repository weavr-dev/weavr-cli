//! What an agent is doing, and what it still runs in the background.

use serde::{Deserialize, Serialize};

/// What the screen says the agent is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    Thinking,
    /// Running a tool: a command, a file read, an edit.
    Tool,
    /// A permission or another question for its owner.
    Waiting,
    /// No rule matched. Never means "safe to type into".
    Idle,
    /// Busy with something the screen does not name, usually writing its answer. Also what a
    /// surface makes of a stage it was built too early to know.
    #[serde(other)]
    Working,
}

impl Stage {
    pub fn busy(self) -> bool {
        matches!(self, Stage::Thinking | Stage::Tool | Stage::Working)
    }
}

/// What a piece of background work is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Shell,
    Monitor,
    Subagent,
    /// The screen counts it but does not say what it is, or a later service does.
    #[serde(other)]
    Task,
}

/// One piece of background work.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Child {
    pub kind: Kind,
    /// What it was started for, or its command; `None` when only its number is known.
    pub name: Option<String>,
}

/// What an agent is doing, as lists and teammates see it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentState {
    Busy,
    /// Waiting for its owner: a permission or confirmation prompt on its screen.
    Blocked,
    Idle,
    Unknown,
}

impl From<Stage> for AgentState {
    fn from(stage: Stage) -> AgentState {
        match stage {
            Stage::Waiting => AgentState::Blocked,
            Stage::Idle => AgentState::Idle,
            Stage::Thinking | Stage::Tool | Stage::Working => AgentState::Busy,
        }
    }
}

/// How an answer was produced.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnswerSource {
    /// With the session's own conversation as context (a fork of it).
    LiveSession,
    /// A separate call in the session's folder, without the conversation.
    SeparateCall,
}
