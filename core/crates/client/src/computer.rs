//! What a surface asks this computer itself: the time and the person's folder.

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

/// Milliseconds since the Unix epoch.
pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_millis()).ok())
        .unwrap_or(0)
}

/// The person's own folder; `WEAVR_USER_HOME` names another, so that tests leave it alone.
pub fn user_home() -> Option<PathBuf> {
    if let Some(other) = std::env::var_os("WEAVR_USER_HOME").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(other));
    }
    directories::BaseDirs::new().map(|d| d.home_dir().to_path_buf())
}
