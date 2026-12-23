//! Which of this device's sessions and workspaces teammates may reach now (`conversation-2`
//! C-6, `policy-2` P-5), from the device's own copy of its grants: no network, and a grant past
//! its end no longer counts. What reaches a session is decided where questions are too
//! ([`Held::reaches`]), so nothing is shared without its mark.

use weavr_types::Scope;

use weavr_client::Held;

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Shares {
    held: Vec<Held>,
    /// The running sessions: id and workspace key.
    sessions: Vec<(String, String)>,
}

impl Shares {
    /// `sessions` are the running ones as (id, workspace key); `now` is an ISO 8601 UTC time.
    pub fn new(grants: &[Held], sessions: &[(String, String)], now: &str) -> Shares {
        Shares {
            held: grants.iter().filter(|g| g.holds(now)).cloned().collect(),
            sessions: sessions.to_vec(),
        }
    }

    /// Every grant in force.
    pub fn all(&self) -> &[Held] {
        &self.held
    }

    /// The grants that reach a running session.
    pub fn of_session(&self, session: &str) -> Vec<&Held> {
        let Some((id, key)) = self.sessions.iter().find(|(id, _)| id == session) else {
            return Vec::new();
        };
        self.held.iter().filter(|g| g.reaches(id, key)).collect()
    }

    pub fn shared(&self, session: &str) -> bool {
        !self.of_session(session).is_empty()
    }

    /// The grants for a workspace as a whole, whether anything runs in it or not.
    pub fn of_workspace(&self, key: &str) -> Vec<&Held> {
        let whole = |g: &&Held| match g.scope() {
            Some(Scope::Device) => true,
            Some(Scope::Workspace(_)) => g.workspace.as_deref() == Some(key),
            _ => false,
        };
        self.held.iter().filter(whole).collect()
    }

    /// Whether the workspace, or a session running in it, is shared.
    pub fn in_workspace(&self, key: &str) -> bool {
        let mut here = self.sessions.iter().filter(|(_, k)| k == key);
        !self.of_workspace(key).is_empty() || here.any(|(id, _)| self.shared(id))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use serde_json::{Value, json};

    use super::*;

    const NOW: &str = "2026-12-22T14:00:00Z";

    fn shares(grants: Vec<Value>) -> Shares {
        let grants: Vec<Held> = grants
            .into_iter()
            .map(|g| serde_json::from_value(g).unwrap())
            .collect();
        let sessions = [
            ("ses_1".into(), "api".into()),
            ("ses_2".into(), "web".into()),
        ];
        Shares::new(&grants, &sessions, NOW)
    }

    #[test]
    fn running_sessions_with_a_grant_that_still_holds_are_shared() {
        let grant = |session: &str, who: &str, end: &str| {
            json!({"id": "grt_1", "session_id": session, "grantee": who, "expires_at": end,
                "capabilities": ["ask"]})
        };
        let shares = shares(vec![
            grant("ses_1", "elif", "2026-12-22T15:00:00Z"),
            grant("ses_1", "can", "2026-12-22T16:00:00Z"),
            grant("ses_2", "elif", "2026-12-22T13:59:59Z"),
            grant("ses_3", "elif", "2026-12-22T15:00:00Z"),
        ]);
        let who = |id: &str| -> Vec<_> {
            let of = shares.of_session(id);
            of.iter().map(|g| g.grantee.clone().unwrap()).collect()
        };
        assert_eq!(who("ses_1"), ["elif", "can"]);
        assert!(!shares.shared("ses_2"), "past its end");
        assert!(!shares.shared("ses_3"), "no longer running");
        assert!(shares.in_workspace("api") && !shares.in_workspace("web"));
    }

    /// Nothing about a grant may hide the mark: no person, no end, no session named.
    #[test]
    fn wide_and_lasting_grants_are_marked_too() {
        let wide = |scope: Value, workspace: Value| {
            json!({"id": "grt_1", "scope": scope, "workspace": workspace, "grantee": null,
                "expires_at": null, "unlimited": true, "capabilities": ["discover"]})
        };
        let one = shares(vec![wide(
            json!({"kind": "session", "id": "ses_1"}),
            Value::Null,
        )]);
        assert!(one.shared("ses_1") && !one.shared("ses_2"));
        assert!(one.in_workspace("api") && one.of_workspace("api").is_empty());
        let site = shares(vec![wide(
            json!({"kind": "workspace", "id": "wsp_1"}),
            json!("api"),
        )]);
        assert!(site.shared("ses_1") && !site.shared("ses_2"));
        assert!(site.in_workspace("api") && !site.in_workspace("web"));
        let all = shares(vec![wide(json!({"kind": "device"}), Value::Null)]);
        assert!(all.shared("ses_1") && all.shared("ses_2"));
        assert!(all.in_workspace("nothing-runs-here"));
    }
}
