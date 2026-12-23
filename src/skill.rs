//! The skill that teaches an AI tool to use Weavr (`adapter-3`): one file, written into the
//! folders in which the installed tools look for skills. It describes commands and gives no
//! permission; what a tool may run is still asked by the tool, and what a question may reach is
//! still decided where it always is (WR-ARC-02).

use std::io;
use std::path::{Path, PathBuf};

use serde::Serialize;
use sha2::{Digest, Sha256};
use weavr_types::Provider;

use crate::SkillAction;
use crate::commands::{
    EXIT_REFUSED, EXIT_UNREACHABLE, Outcome, failure, print_json, printable, unexpected,
};
use crate::messages::Messages;

/// Read by agents, not by people, so it is not in the catalog.
const TEXT: &str = include_str!("../skill/SKILL.md");

/// The last line of a file Weavr wrote: the digest of everything before it. It tells an older
/// copy, which may be replaced, from one a person changed, which may not (K-3).
const MARK: &str = "<!-- weavr-skill ";
const MARK_END: &str = " -->\n";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Missing,
    Current,
    /// Written by another version of Weavr and not changed since.
    Outdated,
    Changed,
}

impl State {
    pub(crate) fn key(self) -> &'static str {
        match self {
            State::Missing => "skill.state.missing",
            State::Current => "skill.state.current",
            State::Outdated => "skill.state.outdated",
            State::Changed => "skill.state.changed",
        }
    }
}

/// A folder skills are read from, and the installed tools that read it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    pub file: PathBuf,
    pub tools: Vec<Provider>,
    pub state: State,
}

/// `--json` form of a place. Field names are a contract.
#[derive(Serialize)]
struct PlaceJson {
    path: String,
    tools: Vec<&'static str>,
    state: State,
}

fn digest(text: &str) -> String {
    let hash = Sha256::digest(text.as_bytes());
    hash.iter().map(|b| format!("{b:02x}")).collect()
}

/// The file as it is written. The source may have been checked out with other line ends.
fn content() -> String {
    let text = TEXT.replace("\r\n", "\n");
    format!("{text}{MARK}{}{MARK_END}", digest(&text))
}

/// What `found`, the text of a file in a skill's place, is.
fn judge(found: &str) -> State {
    let found = found.replace("\r\n", "\n");
    if found == content() {
        return State::Current;
    }
    let ours = found
        .strip_suffix(MARK_END)
        .and_then(|rest| rest.rsplit_once(MARK))
        .is_some_and(|(text, hash)| digest(text) == hash);
    if ours {
        State::Outdated
    } else {
        State::Changed
    }
}

fn state_of(file: &Path) -> io::Result<State> {
    match std::fs::read(file) {
        Ok(bytes) => Ok(String::from_utf8(bytes).map_or(State::Changed, |text| judge(&text))),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(State::Missing),
        Err(e) => Err(e),
    }
}

/// The places that matter for someone with the tools `installed`: those a tool reads, and those
/// that still hold a copy.
fn places_in(claude: &Path, home: &Path, installed: &[Provider]) -> io::Result<Vec<Place>> {
    let mut places = Vec::new();
    for (folder, readers) in [
        (claude.to_path_buf(), &[Provider::ClaudeCode][..]),
        (
            // The folder these tools share; no copy of its own for each.
            home.join(".agents"),
            &[Provider::Codex, Provider::Antigravity, Provider::OpenCode][..],
        ),
    ] {
        let file = folder.join("skills").join("weavr").join("SKILL.md");
        let state = state_of(&file)?;
        let tools: Vec<Provider> = readers
            .iter()
            .copied()
            .filter(|p| installed.contains(p))
            .collect();
        if !tools.is_empty() || state != State::Missing {
            places.push(Place { file, tools, state });
        }
    }
    Ok(places)
}

pub(crate) fn places() -> io::Result<Vec<Place>> {
    let home = weavr_client::user_home()
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no home folder"))?;
    let installed: Vec<Provider> = Provider::ALL
        .into_iter()
        .filter(|p| weavr_client::installed(*p))
        .collect();
    places_in(&weavr_types::claude_dir(&home), &home, &installed)
}

/// Writes the skill for every installed tool. Copies a person changed stay as they are unless
/// `force`; they come back.
pub(crate) fn install(places: &[Place], force: bool) -> io::Result<Vec<&Place>> {
    let mut kept = Vec::new();
    for place in places.iter().filter(|p| !p.tools.is_empty()) {
        match place.state {
            State::Current => {}
            State::Changed if !force => kept.push(place),
            _ => {
                if let Some(folder) = place.file.parent() {
                    std::fs::create_dir_all(folder)?;
                }
                std::fs::write(&place.file, content())?;
            }
        }
    }
    Ok(kept)
}

/// Takes the skill away again, with its folder unless something else lies in it.
pub(crate) fn remove(places: &[Place], force: bool) -> io::Result<Vec<&Place>> {
    let mut kept = Vec::new();
    for place in places {
        match place.state {
            State::Missing => {}
            State::Changed if !force => kept.push(place),
            _ => {
                match std::fs::remove_file(&place.file) {
                    // Both places can be one folder, linked.
                    Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
                    _ => {}
                }
                if let Some(folder) = place.file.parent() {
                    let _ = std::fs::remove_dir(folder);
                }
            }
        }
    }
    Ok(kept)
}

/// One line for each place: the file, who reads it, and its state.
pub(crate) fn lines(places: &[Place], m: &Messages) -> Vec<String> {
    places
        .iter()
        .map(|p| {
            let tools: Vec<&str> = p.tools.iter().map(|t| t.name()).collect();
            let tools = match tools.is_empty() {
                true => m.get("skill.no_reader"),
                false => tools.join(", "),
            };
            format!("{tools}: {}", m.get(p.state.key()))
        })
        .collect()
}

/// What an open tool needs before it knows the skill (K-4), for the tools that read `places`.
pub(crate) fn reload_hints(places: &[Place], m: &Messages) -> Vec<String> {
    let tools = || places.iter().flat_map(|p| p.tools.iter().copied());
    let mut hints = Vec::new();
    if tools().any(|t| t == Provider::Antigravity) {
        hints.push(m.get("skill.reload.antigravity"));
    }
    if tools().any(|t| t == Provider::OpenCode) {
        hints.push(m.get("skill.reload.opencode"));
    }
    if tools().any(|t| matches!(t, Provider::ClaudeCode | Provider::Codex)) {
        hints.push(m.get("skill.reload.others"));
    }
    hints
}

/// `weavr skill …`: needs neither an account nor the local service (K-6).
pub(crate) fn run(m: &Messages, action: Option<SkillAction>, json: bool) -> Outcome {
    let found = places().map_err(|e| unexpected(m, e))?;
    let show = |places: &[Place]| {
        for (line, place) in lines(places, m).iter().zip(places) {
            println!("{line}\t{}", printable(&place.file.display().to_string()));
        }
    };
    let (kept, done) = match action {
        None if json => {
            let list: Vec<PlaceJson> = found
                .iter()
                .map(|p| PlaceJson {
                    path: p.file.display().to_string(),
                    tools: p.tools.iter().map(|t| t.id()).collect(),
                    state: p.state,
                })
                .collect();
            return print_json(&list, m);
        }
        None if found.is_empty() => {
            println!("{}", m.get("skill.no_tools"));
            return Ok(());
        }
        None => {
            show(&found);
            if found.iter().any(|p| p.state != State::Current) {
                eprintln!("{}", m.get("skill.how"));
            }
            return Ok(());
        }
        Some(SkillAction::Install { force }) => {
            if found.iter().all(|p| p.tools.is_empty()) {
                return Err(failure(EXIT_UNREACHABLE, m.get("skill.no_tools")));
            }
            (install(&found, force), "skill.installed")
        }
        Some(SkillAction::Remove { force }) => (remove(&found, force), "skill.removed"),
    };
    let kept = kept.map_err(|e| unexpected(m, e))?;
    let now = places().map_err(|e| unexpected(m, e))?;
    show(&now);
    if let Some(place) = kept.first() {
        let file = printable(&place.file.display().to_string());
        return Err(failure(
            EXIT_REFUSED,
            m.fmt("skill.kept", &[("file", &file)]),
        ));
    }
    println!("{}", m.get(done));
    if done == "skill.installed" {
        for hint in reload_hints(&now, m) {
            println!("{hint}");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use super::*;
    use clap::Parser;

    fn frontmatter(key: &str) -> String {
        let text = TEXT.replace("\r\n", "\n");
        let head = text.strip_prefix("---\n").unwrap();
        let head = head.split_once("\n---\n").unwrap().0;
        let line = head.lines().find_map(|l| l.strip_prefix(key)).unwrap();
        line.trim_start_matches(':').trim().to_owned()
    }

    /// The limits of the open standard; every tool reads a file within them (AC-6).
    #[test]
    fn the_skill_keeps_to_the_open_standard() {
        assert_eq!(frontmatter("name"), "weavr", "the folder's name");
        let description = frontmatter("description");
        assert!(description.starts_with("Use when") && description.chars().count() <= 1024);
        // A plain YAML value: these would end it or start a comment.
        assert!(!description.contains(": ") && !description.contains(" #"));
        assert!(content().len() < 24_000);
        assert!(!TEXT.contains("allowed-tools"), "it gives no permission");
    }

    /// The words of a command line; `"…"` is one.
    fn words(line: &str) -> Vec<String> {
        line.split('"')
            .enumerate()
            .flat_map(|(i, part)| match i % 2 {
                0 => part.split_whitespace().map(str::to_owned).collect(),
                _ => vec![part.to_owned()],
            })
            .collect()
    }

    /// Every command the skill shows is one this program takes (AC-2).
    #[test]
    fn every_command_in_the_skill_exists() {
        let quoted = TEXT.split('`').skip(1).step_by(2);
        let shown = TEXT.lines().map(str::trim).chain(quoted);
        let commands: Vec<Vec<String>> = shown
            .filter(|l| l.starts_with("weavr "))
            .map(|l| words(l.split("   #").next().unwrap()))
            .collect();
        assert!(commands.len() >= 8, "{commands:?}");
        for command in commands {
            match crate::Cli::try_parse_from(&command) {
                Ok(_) => {}
                // Named in the text without its arguments, or its help.
                Err(e) => assert!(
                    matches!(
                        e.kind(),
                        clap::error::ErrorKind::MissingRequiredArgument
                            | clap::error::ErrorKind::DisplayHelp
                    ),
                    "{command:?}: {e}"
                ),
            }
        }
    }

    #[test]
    fn an_older_copy_is_told_from_one_a_person_changed() {
        assert_eq!(judge(&content()), State::Current);
        assert_eq!(judge(&content().replace('\n', "\r\n")), State::Current);
        let old = "---\nname: weavr\n---\nEski.\n";
        let old = format!("{old}{MARK}{}{MARK_END}", digest(old));
        assert_eq!(judge(&old), State::Outdated);
        assert_eq!(judge(&old.replace("Eski", "Benim")), State::Changed);
        assert_eq!(judge("---\nname: weavr\n---\nBaşkası.\n"), State::Changed);
        assert_eq!(judge(""), State::Changed);
    }

    #[test]
    fn an_older_copy_is_brought_up_to_date() {
        let dir = tempfile::tempdir().unwrap();
        let at = || {
            places_in(
                &dir.path().join(".claude"),
                dir.path(),
                &[Provider::ClaudeCode],
            )
        };
        install(&at().unwrap(), false).unwrap();
        let file = at().unwrap()[0].file.clone();
        let old = "Eski.\n";
        std::fs::write(&file, format!("{old}{MARK}{}{MARK_END}", digest(old))).unwrap();
        assert_eq!(at().unwrap()[0].state, State::Outdated);
        assert!(install(&at().unwrap(), false).unwrap().is_empty());
        assert_eq!(at().unwrap()[0].state, State::Current);
    }

    /// A tool that was uninstalled leaves a copy behind: it is shown and can be removed, but not
    /// written again.
    #[test]
    fn a_copy_nobody_reads_can_still_be_removed() {
        let dir = tempfile::tempdir().unwrap();
        let at = |tools: &[Provider]| places_in(&dir.path().join("c"), dir.path(), tools).unwrap();
        install(&at(&[Provider::Codex]), false).unwrap();
        let left = at(&[]);
        assert_eq!((left.len(), left[0].tools.len()), (1, 0));
        std::fs::write(left[0].file.with_file_name("not.txt"), "kendi notum").unwrap();
        assert!(remove(&left, false).unwrap().is_empty());
        assert!(at(&[]).is_empty());
        assert!(left[0].file.with_file_name("not.txt").exists());
    }
}
