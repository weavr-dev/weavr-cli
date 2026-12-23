//! What each session's agent is doing, over time (`adapter-2` A-4–A-6): from one stage per
//! second to "it finished" and "it needs you", each said once.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use weavr_types::{Child, Stage};

/// Samples in a row that must agree before the owner is told: a screen being redrawn can look
/// idle for a moment.
const SURE: u8 = 2;

/// One agent's stage as the service saw it; `None` when its screen was empty.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Sample {
    pub session: String,
    /// The workspace's key, and its folder: it may be one that was never opened.
    pub workspace: String,
    pub folder: PathBuf,
    /// The terminal's name, and the tool's.
    pub alias: String,
    pub agent: String,
    pub stage: Option<Stage>,
    /// Its work in the background; `None` when the screen did not tell.
    pub background: Option<Vec<Child>>,
}

/// What the interface shows next to a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Mark {
    /// Its turn is over, but shells or subagents it started still run.
    Background,
    Working,
    Tool,
    Thinking,
    /// Finished, and its owner has not looked yet.
    Done,
    /// Its program ended with an error, and nobody has looked yet.
    Failed,
    Waiting,
}

impl Mark {
    pub fn symbol(self) -> char {
        match self {
            Mark::Background => '&',
            Mark::Working | Mark::Tool | Mark::Thinking => '…',
            Mark::Done => '✓',
            Mark::Failed => '✗',
            Mark::Waiting => '!',
        }
    }

    /// The same in one word, where there is little room.
    pub fn short(self) -> &'static str {
        match self {
            Mark::Background => "tui.short.background",
            Mark::Working | Mark::Tool | Mark::Thinking => "tui.short.working",
            Mark::Done => "tui.short.done",
            Mark::Failed => "tui.short.failed",
            Mark::Waiting => "tui.short.waiting",
        }
    }

    /// Its words in the message catalog.
    pub fn key(self) -> &'static str {
        match self {
            Mark::Background => "tui.stage.background",
            Mark::Working => "tui.stage.working",
            Mark::Tool => "tui.stage.tool",
            Mark::Thinking => "tui.stage.thinking",
            Mark::Done => "tui.stage.done",
            Mark::Failed => "tui.stage.failed",
            Mark::Waiting => "tui.stage.waiting",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum News {
    Finished,
    NeedsYou,
}

#[derive(Debug, Default)]
pub struct Watch {
    seen: HashMap<String, Seen>,
    /// The sessions with an agent, also where its screen does not tell what it does; `None`
    /// before the service said it once.
    open: Option<HashSet<String>>,
}

/// An open agent.
#[derive(Debug)]
pub struct Seen {
    pub session: String,
    /// The workspace's key, and its folder.
    pub workspace: String,
    pub folder: PathBuf,
    pub alias: String,
    pub agent: String,
    /// Its work in the background, as last told.
    pub children: Vec<Child>,
    pub mark: Option<Mark>,
    /// It worked since the last news, so becoming idle means it finished.
    worked: bool,
    /// Samples in a row with the same quiet stage (idle or waiting).
    same: u8,
    /// The last stage, and whether anything ran in the background then.
    last: (Stage, bool),
}

impl Seen {
    /// The first sample is how things already were, not news.
    fn first(sample: Sample, stage: Stage) -> Seen {
        let mut seen = Seen {
            session: sample.session,
            workspace: sample.workspace,
            folder: sample.folder,
            alias: sample.alias,
            agent: sample.agent,
            children: sample.background.unwrap_or_default(),
            mark: None,
            worked: false,
            same: SURE,
            last: (stage, false),
        };
        seen.last.1 = !seen.children.is_empty();
        match stage {
            Stage::Waiting => seen.mark = Some(Mark::Waiting),
            Stage::Idle if seen.last.1 => seen.goes_on(),
            _ => {
                seen.next(stage);
            }
        }
        seen
    }

    /// Idle, with work in the background: it finishes when that ends.
    fn goes_on(&mut self) {
        self.mark = Some(Mark::Background);
        self.worked = true;
    }

    fn next(&mut self, stage: Stage) -> Option<News> {
        let now = (stage, !self.children.is_empty());
        self.same = if now == self.last {
            self.same.saturating_add(1)
        } else {
            1
        };
        self.last = now;
        match stage {
            Stage::Thinking => self.mark = Some(Mark::Thinking),
            Stage::Tool => self.mark = Some(Mark::Tool),
            Stage::Working => self.mark = Some(Mark::Working),
            Stage::Waiting | Stage::Idle if self.same != SURE => return None,
            Stage::Waiting => {
                self.mark = Some(Mark::Waiting);
                self.worked = false;
                return Some(News::NeedsYou);
            }
            Stage::Idle if now.1 => {
                self.goes_on();
                return None;
            }
            Stage::Idle => {
                let finished = std::mem::take(&mut self.worked);
                self.mark = finished.then_some(Mark::Done);
                return finished.then_some(News::Finished);
            }
        }
        self.worked = true;
        None
    }
}

impl Watch {
    /// Takes the latest samples of all agents; returns what the owner should hear about.
    pub fn observe(&mut self, samples: Vec<Sample>) -> Vec<(String, News)> {
        self.open = Some(samples.iter().map(|s| s.session.clone()).collect());
        let present = |id: &String| samples.iter().any(|s| s.session == *id);
        self.seen.retain(|id, _| present(id));
        let mut news = Vec::new();
        for sample in samples {
            let Some(stage) = sample.stage else { continue };
            match self.seen.get_mut(&sample.session) {
                Some(seen) => {
                    seen.alias = sample.alias;
                    // Untold, as while a menu covers the screen, it is as it was.
                    if let Some(children) = sample.background {
                        seen.children = children;
                    }
                    if let Some(told) = seen.next(stage) {
                        news.push((sample.session, told));
                    }
                }
                None => {
                    let session = sample.session.clone();
                    self.seen.insert(session, Seen::first(sample, stage));
                }
            }
        }
        news
    }

    /// The agent in the session.
    pub fn of(&self, session: &str) -> Option<&Seen> {
        self.seen.get(session)
    }

    /// Whether the service said that no agent is open in the session.
    pub fn none_in(&self, session: &str) -> bool {
        let open = self.open.as_ref();
        open.is_some_and(|open| !open.contains(session))
    }

    /// Whether a known agent runs in the session.
    pub fn follows(&self, session: &str) -> bool {
        self.seen.contains_key(session)
    }

    /// The open agents by workspace and name; without those a service of an earlier version
    /// sent no names for.
    pub fn agents(&self) -> Vec<&Seen> {
        let named = self.seen.values().filter(|s| !s.alias.is_empty());
        let mut all: Vec<&Seen> = named.collect();
        all.sort_by_key(|s| (&s.workspace, &s.alias, &s.session));
        all
    }

    pub fn mark(&self, session: &str) -> Option<Mark> {
        self.seen.get(session)?.mark
    }

    /// The most pressing mark among a workspace's sessions.
    pub fn workspace_mark(&self, workspace: &str) -> Option<Mark> {
        let here = self.seen.values().filter(|s| s.workspace == workspace);
        here.filter_map(|s| s.mark).max()
    }

    /// The owner typed into or clicked the session: "finished" has been seen.
    pub fn looked_at(&mut self, session: &str) {
        if let Some(seen) = self.seen.get_mut(session)
            && seen.mark == Some(Mark::Done)
        {
            seen.mark = None;
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn sample(session: &str, stage: Stage) -> Sample {
        Sample {
            session: session.into(),
            workspace: "proje".into(),
            alias: session.into(),
            stage: Some(stage),
            background: Some(Vec::new()),
            ..Sample::default()
        }
    }

    /// An idle agent with `number` shells, or one whose screen does not tell.
    fn idle(number: Option<usize>) -> Sample {
        let shell = Child {
            kind: weavr_types::Kind::Shell,
            name: None,
        };
        Sample {
            background: number.map(|n| vec![shell; n]),
            ..sample("a", Stage::Idle)
        }
    }

    fn told(watch: &mut Watch, samples: &[Sample]) -> Vec<News> {
        let news = samples.iter().flat_map(|s| watch.observe(vec![s.clone()]));
        news.map(|(_, news)| news).collect()
    }

    #[test]
    fn an_agent_has_not_finished_while_its_background_work_runs() {
        let mut watch = Watch::default();
        let start = [
            sample("a", Stage::Tool),
            idle(Some(2)),
            idle(Some(2)),
            idle(Some(1)),
        ];
        assert_eq!(told(&mut watch, &start), []);
        assert_eq!(watch.mark("a"), Some(Mark::Background));
        assert_eq!(told(&mut watch, &[idle(Some(1)), idle(Some(0))]), []);
        assert_eq!(
            watch.mark("a"),
            Some(Mark::Background),
            "one look is not enough"
        );
        let end = [idle(Some(0)), idle(Some(0)), idle(Some(0))];
        assert_eq!(told(&mut watch, &end), [News::Finished], "once");
        assert_eq!(watch.mark("a"), Some(Mark::Done));
    }

    #[test]
    fn a_turn_that_the_background_work_wakes_finishes_once() {
        let mut watch = Watch::default();
        let all = [
            sample("a", Stage::Working),
            idle(Some(1)),
            idle(Some(1)),
            idle(Some(0)),
            sample("a", Stage::Thinking),
            idle(Some(0)),
            idle(Some(0)),
        ];
        assert_eq!(told(&mut watch, &all), [News::Finished]);
    }

    #[test]
    fn a_menu_over_the_screen_does_not_end_the_background_work() {
        let mut watch = Watch::default();
        let seen = [sample("a", Stage::Tool), idle(Some(1)), idle(Some(1))];
        assert_eq!(told(&mut watch, &seen), []);
        assert_eq!(told(&mut watch, &[idle(None), idle(None), idle(None)]), []);
        assert_eq!(watch.mark("a"), Some(Mark::Background));
        assert_eq!(watch.agents()[0].children.len(), 1);
        // A tool that never tells finishes as it always did.
        let mut watch = Watch::default();
        let never = [sample("a", Stage::Tool), idle(None), idle(None)];
        assert_eq!(told(&mut watch, &never), [News::Finished]);
    }

    #[test]
    fn background_work_that_ran_before_the_interface_opened_is_followed_to_its_end() {
        let mut watch = Watch::default();
        assert_eq!(told(&mut watch, &[idle(Some(1))]), []);
        assert_eq!(watch.mark("a"), Some(Mark::Background));
        let end = [idle(Some(0)), idle(Some(0))];
        assert_eq!(told(&mut watch, &end), [News::Finished]);
    }

    #[test]
    fn open_agents_are_listed_by_workspace_and_name() {
        let mut watch = Watch::default();
        let named = |session: &str, workspace: &str, alias: &str| Sample {
            workspace: workspace.into(),
            alias: alias.into(),
            ..sample(session, Stage::Idle)
        };
        let all = [
            named("1", "b", "x"),
            named("2", "a", "web"),
            named("3", "a", "api"),
        ];
        watch.observe(all.to_vec());
        let listed: Vec<&str> = watch.agents().iter().map(|a| a.alias.as_str()).collect();
        assert_eq!(listed, ["api", "web", "x"]);
        // A renamed terminal keeps its place in the count and shows its new name.
        watch.observe(vec![named("3", "a", "yeni")]);
        assert_eq!(watch.agents()[0].alias, "yeni");
        // A service of an earlier version sends no names; an empty row would say nothing.
        watch.observe(vec![named("3", "a", "")]);
        assert_eq!(watch.agents().len(), 0);
    }

    /// Feeds one session's stages; returns the news of each step.
    fn feed(watch: &mut Watch, stages: &[Stage]) -> Vec<Option<News>> {
        stages
            .iter()
            .map(|s| watch.observe(vec![sample("a", *s)]).first().map(|n| n.1))
            .collect()
    }

    #[test]
    fn finishing_is_told_once_and_a_blink_is_not_finishing() {
        let mut watch = Watch::default();
        let news = feed(
            &mut watch,
            &[Stage::Thinking, Stage::Idle, Stage::Tool, Stage::Idle],
        );
        assert_eq!(news, [None; 4]);
        assert_eq!(watch.mark("a"), Some(Mark::Tool), "still shown as working");
        let news = feed(&mut watch, &[Stage::Idle, Stage::Idle, Stage::Idle]);
        assert_eq!(news, [Some(News::Finished), None, None]);
        assert_eq!(watch.mark("a"), Some(Mark::Done));
        watch.looked_at("a");
        assert_eq!(watch.mark("a"), None);
    }

    #[test]
    fn a_prompt_for_the_owner_is_told_once_and_answering_no_is_not_finishing() {
        let mut watch = Watch::default();
        let news = feed(
            &mut watch,
            &[
                Stage::Tool,
                Stage::Waiting,
                Stage::Waiting,
                Stage::Waiting,
                Stage::Idle,
                Stage::Idle,
            ],
        );
        let mut wanted = [None; 6];
        wanted[2] = Some(News::NeedsYou);
        assert_eq!(news, wanted);
        assert_eq!(watch.mark("a"), None);
    }

    #[test]
    fn what_was_already_so_when_the_interface_opened_is_not_news() {
        let mut watch = Watch::default();
        assert_eq!(feed(&mut watch, &[Stage::Waiting; 4]), [None; 4]);
        assert_eq!(watch.mark("a"), Some(Mark::Waiting));
        let mut watch = Watch::default();
        assert_eq!(feed(&mut watch, &[Stage::Idle; 4]), [None; 4]);
        assert_eq!(watch.mark("a"), None);
    }

    #[test]
    fn a_workspace_shows_its_most_pressing_session_and_gone_ones_leave() {
        let mut watch = Watch::default();
        watch.observe(vec![
            sample("a", Stage::Thinking),
            sample("b", Stage::Waiting),
        ]);
        assert_eq!(watch.workspace_mark("proje"), Some(Mark::Waiting));
        assert_eq!(watch.workspace_mark("başka"), None);
        watch.observe(vec![sample("a", Stage::Thinking)]);
        assert_eq!(watch.mark("b"), None);
        assert_eq!(watch.workspace_mark("proje"), Some(Mark::Thinking));
        // An empty screen says nothing new.
        let empty = Sample {
            stage: None,
            ..sample("a", Stage::Idle)
        };
        watch.observe(vec![empty.clone()]);
        assert!(watch.observe(vec![empty]).is_empty());
        assert_eq!(watch.mark("a"), Some(Mark::Thinking));
    }
}
