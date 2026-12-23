//! The grants this device made, as its service keeps them (`policy-1` D-8). A surface asks for
//! them with [`Request::SharesHere`](crate::Request::SharesHere).

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use weavr_types::{ApprovalMode, Capability, Scope};

use crate::paths::StatePaths;

/// Where the service keeps them.
pub fn grants_file(paths: &StatePaths) -> PathBuf {
    paths.root.join("grants.json")
}

/// A grant this device made, as its owner confirmed it. The relay's reply adds only the ids
/// and the team's name: a relay that answered with a wider scope, a later end or another mode
/// changes nothing here (`policy-2` P-7).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Held {
    pub id: String,
    #[serde(default)]
    pub team_id: String,
    /// The team's name, for people.
    #[serde(default)]
    pub team: String,
    /// Login; `None`: everyone on the team.
    #[serde(default)]
    pub grantee: Option<String>,
    /// Missing in copies from before `policy-2`, which name a session.
    #[serde(default)]
    pub scope: Option<Scope>,
    #[serde(default)]
    pub session_id: Option<String>,
    /// The session's or workspace's name.
    #[serde(default)]
    pub session_alias: String,
    /// Which workspace, by its key here. Never sent (P-6).
    #[serde(default)]
    pub workspace: Option<String>,
    pub capabilities: Vec<Capability>,
    #[serde(default)]
    pub approval_mode: ApprovalMode,
    #[serde(default)]
    pub expires_at: Option<String>,
    /// No end; said on its own so that a missing end never means one.
    #[serde(default)]
    pub unlimited: bool,
}

impl Held {
    pub fn scope(&self) -> Option<Scope> {
        let session = || self.session_id.clone().map(Scope::Session);
        self.scope.clone().or_else(session)
    }

    /// Whether it has not run out at `now`, an ISO 8601 UTC time.
    pub fn holds(&self, now: &str) -> bool {
        self.unlimited || self.expires_at.as_deref().is_some_and(|end| end > now)
    }

    pub fn allows(&self, capability: Capability) -> bool {
        self.capabilities.contains(&capability)
    }

    /// Whether it reaches a session of this device, by the rule the relay uses too.
    pub fn reaches(&self, session: &str, workspace_key: &str) -> bool {
        let Some(scope) = self.scope() else {
            return false;
        };
        let here = self.workspace.as_deref() == Some(workspace_key);
        match &scope {
            // It is one of this device's, so only the folder is left to compare.
            Scope::Workspace(id) => scope.reaches(session, here.then_some(id.as_str()), true),
            _ => scope.reaches(session, None, true),
        }
    }
}

/// The device's copy of the grants it made (D-8). An entry it cannot read grants nothing.
pub fn held_grants(paths: &StatePaths) -> Vec<Held> {
    let entries: Vec<Value> = std::fs::read(grants_file(paths))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    entries
        .into_iter()
        .filter_map(|e| serde_json::from_value(e).ok())
        .collect()
}
