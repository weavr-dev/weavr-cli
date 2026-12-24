//! What someone may be allowed to do, and how that is said (`policy-1`). Which of it holds for
//! whom is `weavr-policy`'s decision.

use serde::{Deserialize, Serialize};

/// The longest grant that has an end: a year.
pub const LONGEST_SECS: i64 = 365 * 24 * 3600;

/// What someone may do in a session (§3.2). Capabilities never contain one another
/// (WR-SEC-03).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Capability {
    Discover,
    Status,
    Ask,
    Task,
    View,
    Control,
}

impl Capability {
    pub const ALL: [Capability; 6] = [
        Capability::Discover,
        Capability::Status,
        Capability::Ask,
        Capability::Task,
        Capability::View,
        Capability::Control,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Capability::Discover => "discover",
            Capability::Status => "status",
            Capability::Ask => "ask",
            Capability::Task => "task",
            Capability::View => "view",
            Capability::Control => "control",
        }
    }

    pub fn parse(text: &str) -> Option<Capability> {
        Capability::ALL.into_iter().find(|c| c.as_str() == text)
    }

    /// Open in this release (B4): discover, status and ask. The others are catalogued and
    /// refused with `capability_unavailable` until their step (§3.2 rule 4).
    pub fn is_open(self) -> bool {
        matches!(
            self,
            Capability::Discover | Capability::Status | Capability::Ask
        )
    }

    /// The longest grant with an end the catalog allows (§5, `policy-2` P-2).
    pub fn catalog_max_secs(self) -> i64 {
        match self {
            Capability::Discover | Capability::Status | Capability::Ask => LONGEST_SECS,
            Capability::Task => 8 * 3600,
            Capability::View | Capability::Control => 3600,
        }
    }

    /// Whether a grant for it may have no end (P-2): never what changes files or shows a
    /// terminal live.
    pub fn may_be_unlimited(self) -> bool {
        matches!(
            self,
            Capability::Discover | Capability::Status | Capability::Ask
        )
    }
}

/// Which of the two gates its owner holds (`policy-3`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ApprovalMode {
    /// The owner accepts each question; its answer goes by itself. A grant that names no mode is
    /// one of these.
    #[default]
    Manual,
    /// Questions are accepted by themselves; each answer waits.
    AutoIntake,
    Auto,
    /// The owner is asked at both, also for a name that is not known here.
    #[serde(other)]
    ManualBoth,
}

impl ApprovalMode {
    pub fn as_str(self) -> &'static str {
        match self {
            ApprovalMode::Manual => "manual",
            ApprovalMode::ManualBoth => "manual-both",
            ApprovalMode::AutoIntake => "auto-intake",
            ApprovalMode::Auto => "auto",
        }
    }

    /// Anything unknown asks the owner at both gates.
    pub fn parse(text: &str) -> ApprovalMode {
        match text {
            "manual" => ApprovalMode::Manual,
            "auto-intake" => ApprovalMode::AutoIntake,
            "auto" => ApprovalMode::Auto,
            _ => ApprovalMode::ManualBoth,
        }
    }
}

/// The catalog's bundles (§3.2 rule 2): shortcuts that list each capability they hold.
pub fn bundle(name: &str) -> Option<Vec<Capability>> {
    use Capability::*;
    match name {
        "ask" => Some(vec![Discover, Status, Ask]),
        "task" => Some(vec![Discover, Status, Ask, Task]),
        "view" => Some(vec![Discover, Status, View]),
        "control" => Some(vec![Discover, Status, View, Control]),
        _ => None,
    }
}

/// Sorted, without repeats, and with `view` beside `control` (rule 3: no control unseen).
pub fn normalize(capabilities: &[Capability]) -> Vec<Capability> {
    let mut out = capabilities.to_vec();
    if out.contains(&Capability::Control) {
        out.push(Capability::View);
    }
    out.sort();
    out.dedup();
    out
}

/// What a grant will and will not allow, both said before it is saved (AC-10, WR-UI-04).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Preview {
    pub can: Vec<Capability>,
    pub cannot: Vec<Capability>,
}

pub fn preview(capabilities: &[Capability]) -> Preview {
    let can = normalize(capabilities);
    let cannot = Capability::ALL
        .into_iter()
        .filter(|c| !can.contains(c))
        .collect();
    Preview { can, cannot }
}

/// What a grant reaches (`policy-2` P-1). The wide scopes also reach sessions opened later.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "id", rename_all = "snake_case")]
pub enum Scope {
    /// One session, by its process's id, not its name (WR-SEC-02).
    Session(String),
    /// Every session of a workspace on the owner's device.
    Workspace(String),
    /// Every session on the owner's device.
    Device,
}

impl Scope {
    /// Whether it reaches a session: `workspace` is the id its workspace is shared under, if
    /// any, and `here` says that it runs on the device that made the grant.
    pub fn reaches(&self, session: &str, workspace: Option<&str>, here: bool) -> bool {
        match self {
            Scope::Session(id) => id == session,
            Scope::Workspace(id) => here && workspace == Some(id.as_str()),
            Scope::Device => here,
        }
    }
}
