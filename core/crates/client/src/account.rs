//! This computer's account as every surface may read it (`identity-1`): who is logged in, on
//! which relay, as which device. Only the service writes it, and the credential that belongs to
//! it never leaves the service.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::paths::StatePaths;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Account {
    pub server: String,
    pub account_id: String,
    pub login: String,
    pub device_id: String,
    pub device_name: String,
    /// The team commands act on when none is named (`weavr team use`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team: Option<String>,
}

/// Where the service keeps it.
pub fn account_file(paths: &StatePaths) -> PathBuf {
    paths.root.join("account.json")
}

/// `None`: local use; nothing then touches the network (WR-PRD-01).
pub fn load_account(paths: &StatePaths) -> Option<Account> {
    let text = std::fs::read(account_file(paths)).ok()?;
    serde_json::from_slice(&text).ok()
}

/// Whether what is sent to `url` cannot be read on the way: `https://`, or `http://` on this
/// computer.
pub fn is_safe_address(url: &str) -> bool {
    let local = ["http://127.0.0.1", "http://localhost", "http://[::1]"]
        .iter()
        .any(|prefix| {
            url.strip_prefix(prefix).is_some_and(|rest| {
                rest.is_empty()
                    || rest.starts_with('/')
                    // Before an `@` it is a name, and the address is what follows.
                    || (rest.starts_with(':') && !rest.contains('@'))
            })
        });
    !url.chars().any(char::is_control) && (url.starts_with("https://") || local)
}
