//! Environment variables by which Weavr's own programs know each other, and one by which a tool says where its files are.

use std::path::{Path, PathBuf};

/// Set on the local service by who starts it. Sessions never inherit it, so a `weavr` command
/// typed in a session behaves like one typed anywhere else.
pub const SERVICE_MARKER_ENV: &str = "WEAVR_SPAWNED_DAEMON";

/// Set in every session, and so in all it starts, even programs that outlive their parent.
/// Where the system has no better mark (Linux, macOS), the local service reads it to tell a
/// person from a program inside a session (OQ-19).
pub const SESSION_MARKER_ENV: &str = "WEAVR_IN_SESSION";

/// Set for the separate run that answers a question, so that it cannot put one to another
/// session itself (`adapter-3` K-8).
pub const ANSWERING_ENV: &str = "WEAVR_ANSWERING";

/// Where Claude Code keeps its files: `CLAUDE_CONFIG_DIR`, otherwise `~/.claude`.
pub fn claude_dir(home: &Path) -> PathBuf {
    std::env::var_os("CLAUDE_CONFIG_DIR").map_or_else(|| home.join(".claude"), PathBuf::from)
}
