//! `weavr skill` (`adapter-3`): the instructions that teach an AI tool to use Weavr, written into
//! the folders the installed tools read. A test's `WEAVR_USER_HOME` stands for the person's
//! folder; their own is never touched.
#![cfg(windows)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod support;

use std::path::{Path, PathBuf};
use std::process::Output;

use support::*;

struct Person {
    home: TestHome,
    folder: tempfile::TempDir,
    bin: tempfile::TempDir,
}

impl Person {
    /// Someone with these programs on their PATH.
    fn with(programs: &[&str]) -> Person {
        let bin = tempfile::tempdir().unwrap();
        for program in programs {
            std::fs::write(bin.path().join(program), "").unwrap();
        }
        Person {
            home: TestHome::new(),
            folder: tempfile::tempdir().unwrap(),
            bin,
        }
    }

    fn weavr(&self, args: &[&str]) -> Output {
        self.home
            .command(args)
            .env("PATH", self.bin.path())
            .env("WEAVR_USER_HOME", self.folder.path())
            .env_remove("CLAUDE_CONFIG_DIR")
            .output()
            .unwrap()
    }

    fn file(&self, folder: &str) -> PathBuf {
        self.folder
            .path()
            .join(folder)
            .join("skills/weavr/SKILL.md")
    }

    fn states(&self) -> Vec<(String, String)> {
        let out = self.weavr(&["skill", "--json"]);
        assert!(out.status.success(), "{}", text(&out.stderr));
        let list: Vec<serde_json::Value> = serde_json::from_slice(&out.stdout).unwrap();
        list.iter()
            .map(|p| {
                let of = |k: &str| p[k].to_string().replace('"', "");
                assert!(Path::new(p["path"].as_str().unwrap()).starts_with(self.folder.path()));
                (of("tools"), of("state"))
            })
            .collect()
    }
}

fn said(out: &Output) -> String {
    text(&out.stdout) + &text(&out.stderr)
}

fn state(tools: &str, state: &str) -> (String, String) {
    (tools.into(), state.into())
}

#[test]
fn the_skill_is_written_where_the_installed_tools_read_it_and_taken_back() {
    let p = Person::with(&["claude.exe", "agy.exe", "opencode.cmd"]);
    let shared = "[antigravity,opencode]";
    assert_eq!(
        p.states(),
        [state("[claude-code]", "missing"), state(shared, "missing")]
    );
    let out = p.weavr(&["skill", "install"]);
    assert!(out.status.success(), "{}", said(&out));
    assert!(said(&out).contains("/skills reload"), "{}", said(&out));
    for folder in [".claude", ".agents"] {
        let written = std::fs::read_to_string(p.file(folder)).unwrap();
        assert!(written.starts_with("---\nname: weavr\n"), "{written}");
    }
    assert_eq!(
        p.states(),
        [state("[claude-code]", "current"), state(shared, "current")]
    );
    assert!(p.weavr(&["skill", "install"]).status.success(), "again");
    // No local service was needed for any of it.
    assert!(!p.home.path().join("daemon.json").exists());

    assert!(p.weavr(&["skill", "remove"]).status.success());
    assert!(!p.file(".claude").parent().unwrap().exists());
    assert!(!p.file(".agents").parent().unwrap().exists());
    assert!(
        p.folder.path().join(".agents/skills").exists(),
        "others' folder stays"
    );
    assert_eq!(p.states()[0], state("[claude-code]", "missing"));
}

#[test]
fn only_folders_of_installed_tools_are_written() {
    let p = Person::with(&["codex.exe"]);
    assert!(p.weavr(&["skill", "install"]).status.success());
    assert!(p.file(".agents").exists() && !p.file(".claude").exists());
    assert_eq!(p.states(), [state("[codex]", "current")]);

    let nobody = Person::with(&[]);
    let out = nobody.weavr(&["skill", "install"]);
    assert_eq!(out.status.code(), Some(4), "{}", said(&out));
    assert!(!nobody.file(".agents").exists() && !nobody.file(".claude").exists());
}

#[test]
fn a_file_the_person_changed_is_left_alone_unless_told() {
    let p = Person::with(&["claude.exe"]);
    assert!(p.weavr(&["skill", "install"]).status.success());
    let file = p.file(".claude");
    let mine = std::fs::read_to_string(&file)
        .unwrap()
        .replace("# Weavr", "# Bizim Weavr");
    std::fs::write(&file, &mine).unwrap();
    assert_eq!(p.states(), [state("[claude-code]", "changed")]);
    for action in ["install", "remove"] {
        let out = p.weavr(&["skill", action]);
        assert_eq!(out.status.code(), Some(3), "{}", said(&out));
        assert!(said(&out).contains("--force"), "{}", said(&out));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), mine);
    }
    assert!(p.weavr(&["skill", "install", "--force"]).status.success());
    assert_eq!(p.states(), [state("[claude-code]", "current")]);
}
