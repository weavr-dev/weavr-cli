//! The AI tools Weavr knows (OQ-03: all known ones).

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Provider {
    ClaudeCode,
    Antigravity,
    /// Written as `open-code` between a service and its views, of whatever version.
    #[serde(alias = "opencode")]
    OpenCode,
    Codex,
}

impl Provider {
    pub const ALL: [Provider; 4] = [
        Provider::ClaudeCode,
        Provider::Antigravity,
        Provider::OpenCode,
        Provider::Codex,
    ];

    /// Stable name in output and in `--json` (a contract).
    pub fn id(self) -> &'static str {
        match self {
            Provider::ClaudeCode => "claude-code",
            Provider::Antigravity => "antigravity",
            Provider::OpenCode => "opencode",
            Provider::Codex => "codex",
        }
    }

    /// The product's own name, for people.
    pub fn name(self) -> &'static str {
        match self {
            Provider::ClaudeCode => "Claude Code",
            Provider::Antigravity => "Antigravity",
            Provider::OpenCode => "OpenCode",
            Provider::Codex => "Codex",
        }
    }

    /// The program the provider runs as.
    pub fn program(self) -> &'static str {
        match self {
            Provider::ClaudeCode => "claude",
            Provider::Antigravity => "agy",
            Provider::OpenCode => "opencode",
            Provider::Codex => "codex",
        }
    }

    /// The provider whose program is `name` (`claude.exe`, `agy`, …).
    pub fn from_program(name: &str) -> Option<Provider> {
        let lower = name.to_ascii_lowercase();
        let stem = lower.strip_suffix(".exe").unwrap_or(&lower);
        Provider::ALL.into_iter().find(|p| p.program() == stem)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use super::*;

    #[test]
    fn providers_are_recognised_by_program_name() {
        assert_eq!(
            Provider::from_program("claude.exe"),
            Some(Provider::ClaudeCode)
        );
        assert_eq!(Provider::from_program("CLAUDE"), Some(Provider::ClaudeCode));
        assert_eq!(
            Provider::from_program("agy.exe"),
            Some(Provider::Antigravity)
        );
        assert_eq!(Provider::from_program("opencode"), Some(Provider::OpenCode));
        assert_eq!(Provider::from_program("codex.exe"), Some(Provider::Codex));
        assert_eq!(Provider::from_program("cmd.exe"), None);
        assert_eq!(Provider::from_program("claude-helper.exe"), None);
    }

    #[test]
    fn ids_and_programs_are_stable() {
        let ids: Vec<_> = Provider::ALL.iter().map(|p| p.id()).collect();
        assert_eq!(ids, ["claude-code", "antigravity", "opencode", "codex"]);
        let programs: Vec<_> = Provider::ALL.iter().map(|p| p.program()).collect();
        assert_eq!(programs, ["claude", "agy", "opencode", "codex"]);
    }

    /// Services and views of different versions talk to each other: the written form stays, and
    /// the name people see is understood too.
    #[test]
    fn both_written_forms_are_read() {
        let read = |text: &str| serde_json::from_str::<Provider>(text).ok();
        for provider in Provider::ALL {
            assert_eq!(read(&format!("\"{}\"", provider.id())), Some(provider));
        }
        assert_eq!(read("\"open-code\""), Some(Provider::OpenCode));
        let written = serde_json::to_string(&Provider::OpenCode).unwrap();
        assert_eq!(written, "\"open-code\"");
    }
}
