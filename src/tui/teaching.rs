//! Offers the Weavr skill for an agent that runs here and does not have it, or has the one of
//! another version (`adapter-12`): one line, that nobody has to answer. A copy that a person
//! changed is left alone, and is no reason to ask.

use weavr_types::Provider;

use super::app::{App, Effect};
use super::going_on::{CROSS, Part};
use super::overlay::Action;
use crate::skill::{self, State};

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Teaching {
    /// No agent has been seen, so nobody looked for the skill.
    #[default]
    Unasked,
    Looked,
    /// Not now: until Weavr is opened again.
    Later,
}

impl App {
    fn running_tools(&self) -> Vec<Provider> {
        let running = self.agents.agents();
        let runs = |tool: &Provider| running.iter().any(|seen| seen.agent == tool.name());
        Provider::ALL.into_iter().filter(runs).collect()
    }

    /// Whether the places of the skill should be read now: once, when the first agent runs.
    pub(super) fn looks_for_skill(&mut self) -> bool {
        let first = self.teaching == Teaching::Unasked
            && !self.settings.no_skill_offer
            && !self.running_tools().is_empty();
        if first {
            self.teaching = Teaching::Looked;
        }
        first
    }

    /// The first agent that runs and would learn something from this version's skill.
    fn untaught(&self) -> Option<(Provider, State)> {
        if self.teaching != Teaching::Looked || self.settings.no_skill_offer {
            return None;
        }
        self.running_tools().into_iter().find_map(|tool| {
            let place = self.skill.iter().find(|p| p.tools.contains(&tool))?;
            matches!(place.state, State::Missing | State::Outdated).then_some((tool, place.state))
        })
    }

    /// The parts of the line that offers it; the longest way to say it comes first.
    pub(super) fn teaching_line(&self) -> Option<Vec<Vec<Part>>> {
        let (tool, state) = self.untaught()?;
        let (words, button) = match state {
            State::Outdated => ("tui.teach.outdated", "tui.teach.update"),
            _ => ("tui.teach.missing", "tui.teach.install"),
        };
        let said = self.texts.fmt(words, &[("tool", tool.name())]);
        let say = || (format!(" {said} "), None);
        let space = || (" ".to_owned(), None);
        let teach = || {
            let action = Action::Skill { install: true };
            (self.texts.get(button), Some(action))
        };
        let never = (
            self.texts.get("tui.teach.never"),
            Some(Action::ToggleSkillOffer),
        );
        let cross = || (CROSS.to_owned(), Some(Action::TeachLater));
        Some(vec![
            vec![say(), teach(), space(), never, cross()],
            vec![say(), teach(), cross()],
            vec![space(), teach(), cross()],
        ])
    }

    /// Says that it is there, and what an agent that is open needs to notice it.
    pub(super) fn tell_taught(&mut self) {
        let running = self.running_tools();
        let mut read = self.skill.clone();
        for place in &mut read {
            place.tools.retain(|tool| running.contains(tool));
        }
        read.retain(|p| p.state == State::Current && !p.tools.is_empty());
        let mut said = vec![self.texts.get("skill.installed")];
        said.extend(skill::reload_hints(&read, &self.texts));
        self.tell(said.join(" "));
    }

    pub(super) fn toggle_skill_offer(&mut self, effects: &mut Vec<Effect>) {
        self.settings.no_skill_offer = !self.settings.no_skill_offer;
        effects.push(Effect::SaveSettings);
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use std::time::Instant;

    use ratatui::layout::Rect;
    use weavr_types::{Layout, workspace_key};

    use super::super::keys::{MouseButton, MouseEvent, MouseKind};
    use super::super::testing::{rows as screen, sid};
    use super::super::watch::Sample;
    use super::*;
    use crate::messages::Messages;
    use crate::skill::Place;

    const AREA: Rect = Rect::new(0, 0, 120, 24);

    fn place(tool: Provider, state: State) -> Place {
        Place {
            file: "SKILL.md".into(),
            tools: vec![tool],
            state,
        }
    }

    /// One terminal in which `agent` runs, and what the look for the skill found.
    fn app(agent: &str, found: Vec<Place>) -> App {
        let mut app = App::new(
            "C:/code/shop-api".into(),
            Layout::new(Some(sid('a'))),
            vec![],
        );
        app.speak(Messages::for_language("en"));
        app.settings.welcomed = true;
        app.add_session(sid('a'), "api".into(), 80, 24);
        let sample = Sample {
            session: sid('a').to_string(),
            workspace: workspace_key(&app.workspace),
            folder: app.workspace.clone(),
            alias: "api".into(),
            agent: agent.into(),
            stage: Some(weavr_types::Stage::Idle),
            background: None,
        };
        app.agents_seen(vec![sample], Instant::now());
        if app.looks_for_skill() {
            app.skill = found;
        }
        app
    }

    fn line(app: &App) -> String {
        screen(app, (AREA.width, AREA.height))[2].clone()
    }

    fn click(app: &mut App, text: &str) -> Vec<Effect> {
        let row = line(app);
        let col = row[..row.find(text).unwrap()].chars().count();
        let event = MouseEvent {
            kind: MouseKind::Press(MouseButton::Left),
            col: u16::try_from(col).unwrap() + 1,
            row: 2,
            mods: 0,
        };
        app.on_mouse_at(event, AREA, Instant::now())
    }

    const MISSING: &str =
        " Claude Code does not have the Weavr skill. [Install it] [Don't ask again] × ";

    #[test]
    fn an_agent_without_the_skill_is_offered_it() {
        let mut one = app(
            "Claude Code",
            vec![place(Provider::ClaudeCode, State::Missing)],
        );
        assert!(line(&one).contains(MISSING), "{}", line(&one));
        assert_eq!(
            click(&mut one, "[Install it]"),
            [Effect::Skill { install: true }]
        );
        // Installed, there is nothing to offer, and it says what an open agent needs.
        one.skill = vec![place(Provider::ClaudeCode, State::Current)];
        one.tell_taught();
        assert!(!line(&one).contains("[Install it]"));
        let shown = screen(&one, (AREA.width, AREA.height)).concat();
        assert!(shown.contains("Your agents can now"), "{shown}");
        let older = app("Codex", vec![place(Provider::Codex, State::Outdated)]);
        let said = " Codex has the Weavr skill of another version. [Bring it up to date] ";
        assert!(line(&older).contains(said), "{}", line(&older));
    }

    #[test]
    fn nobody_is_asked_who_has_it_or_changed_it_or_runs_no_such_agent() {
        let of = |state| vec![place(Provider::ClaudeCode, state)];
        for quiet in [
            app("Claude Code", of(State::Current)),
            app("Claude Code", of(State::Changed)),
            app("Codex", of(State::Missing)),
            app("my-own-tool", of(State::Missing)),
        ] {
            assert!(!line(&quiet).contains("Weavr skill"), "{}", line(&quiet));
        }
    }

    #[test]
    fn not_now_is_for_this_time_and_never_is_kept() {
        let missing = || vec![place(Provider::ClaudeCode, State::Missing)];
        let mut later = app("Claude Code", missing());
        assert_eq!(click(&mut later, " × "), [], "nothing is saved");
        assert!(!line(&later).contains("Weavr skill"));
        assert!(!later.looks_for_skill());
        let mut never = app("Claude Code", missing());
        assert_eq!(
            click(&mut never, "[Don't ask again]"),
            [Effect::SaveSettings]
        );
        assert!(never.settings.no_skill_offer && !line(&never).contains("Weavr skill"));
        // The next time nobody even looks.
        never.teaching = Teaching::Unasked;
        assert!(!never.looks_for_skill());
    }

    /// Whoever has little room still finds the button and the way to put the line away.
    #[test]
    fn it_fits_into_a_narrow_window() {
        let app = app(
            "Claude Code",
            vec![place(Provider::ClaudeCode, State::Missing)],
        );
        for wide in [60, 80, 100, 160] {
            let shown = screen(&app, (wide, 24)).concat();
            assert!(shown.contains("[Install it]"), "{wide}: {shown}");
        }
    }
}
