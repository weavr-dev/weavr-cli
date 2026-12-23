//! What a surface asks this computer itself: the time, the person's folder, and which AI tools
//! their own `PATH` finds.

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use weavr_types::Provider;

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

/// Whether `provider`'s program is on the PATH.
pub fn installed(provider: Provider) -> bool {
    let endings: &[&str] = if cfg!(windows) {
        &[".exe", ".cmd", ".bat"]
    } else {
        &[""]
    };
    std::env::var_os("PATH").is_some_and(|path| {
        std::env::split_paths(&path).any(|dir| {
            endings
                .iter()
                .any(|end| dir.join(format!("{}{end}", provider.program())).is_file())
        })
    })
}
