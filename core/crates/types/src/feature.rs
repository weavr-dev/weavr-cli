//! What an adapter can say about a tool: the features and how sure it is of them.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Feature {
    FindSession,
    AskInSession,
    MatchAnswer,
    WaitWhenBusy,
    ReadOnly,
    NoContextPollution,
    ResumeContext,
}

impl Feature {
    pub const ALL: [Feature; 7] = [
        Feature::FindSession,
        Feature::AskInSession,
        Feature::MatchAnswer,
        Feature::WaitWhenBusy,
        Feature::ReadOnly,
        Feature::NoContextPollution,
        Feature::ResumeContext,
    ];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Support {
    Yes,
    No,
    Unverified,
}

impl Support {
    pub fn usable(self) -> bool {
        self == Support::Yes
    }
}
