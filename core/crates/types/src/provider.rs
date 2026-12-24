//! The AI tools Weavr knows (OQ-03: all known ones).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Gives an AI tool Weavr's own tools (`adapter-1`), as the interface shows it for an example.
pub const ADD_MCP_TOOLS: &str = "claude mcp add weavr -- weavr mcp";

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

struct Facts {
    id: &'static str,
    name: &'static str,
    program: &'static str,
    /// Folders below the person's own that its installer uses and that no `PATH` names.
    folders: &'static [&'static str],
    skills: Skills,
}

/// Where a tool looks for skills.
enum Skills {
    /// In a folder of its own.
    Own(fn(&Path) -> PathBuf),
    /// In the folder that several tools read.
    Shared,
}

impl Provider {
    pub const ALL: [Provider; 4] = [
        Provider::ClaudeCode,
        Provider::Antigravity,
        Provider::OpenCode,
        Provider::Codex,
    ];

    /// All there is to say about a tool in one place. What its adapter does is in
    /// `weavr-adapter`, one file for each tool.
    const fn facts(self) -> Facts {
        match self {
            Provider::ClaudeCode => Facts {
                id: "claude-code",
                name: "Claude Code",
                program: "claude",
                folders: &[".claude/local"],
                skills: Skills::Own(crate::claude_dir),
            },
            Provider::Antigravity => Facts {
                id: "antigravity",
                name: "Antigravity",
                program: "agy",
                folders: &[],
                skills: Skills::Shared,
            },
            Provider::OpenCode => Facts {
                id: "opencode",
                name: "OpenCode",
                program: "opencode",
                folders: &[".opencode/bin"],
                skills: Skills::Shared,
            },
            Provider::Codex => Facts {
                id: "codex",
                name: "Codex",
                program: "codex",
                folders: &[],
                skills: Skills::Shared,
            },
        }
    }

    /// Stable name in output and in `--json` (a contract).
    pub fn id(self) -> &'static str {
        self.facts().id
    }

    /// The product's own name, for people.
    pub fn name(self) -> &'static str {
        self.facts().name
    }

    /// The program the provider runs as.
    pub fn program(self) -> &'static str {
        self.facts().program
    }

    /// Where its installer may have put it although the `PATH` does not say so.
    pub fn folders_in(self, home: &Path) -> Vec<PathBuf> {
        self.facts().folders.iter().map(|f| home.join(f)).collect()
    }

    /// The folder of a person whose `skills` it reads.
    pub fn skills_in(self, home: &Path) -> PathBuf {
        match self.facts().skills {
            Skills::Own(folder) => folder(home),
            Skills::Shared => home.join(".agents"),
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
