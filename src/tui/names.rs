//! What a terminal is called on the screen. While nobody chose a name, an agent in it says more
//! than the shell it was typed into: `claude`, not `cmd-3`. Commands and teammates keep using
//! the terminal's own name, so that stands beside it wherever there is room.

use std::collections::HashSet;

use weavr_types::{Alias, Provider, SessionId, default_name};

use super::app::App;

/// The short name of the tool called `tool`: as its command, or made from its name.
fn short(tool: &str) -> Option<Alias> {
    let known = Provider::ALL.into_iter().find(|p| p.name() == tool);
    match known {
        Some(provider) => Alias::from_text(provider.program()),
        None => Alias::from_text(&tool.to_lowercase()),
    }
}

/// Whether the service gave this name because nobody else did.
fn given(alias: &str) -> bool {
    Alias::new(alias).is_ok_and(|a| a.is_numbered(&default_name()))
}

impl App {
    /// Names the terminals after the agents in them. A name stays with its terminal for as long
    /// as the agent does, whatever starts or ends beside it.
    pub(super) fn name_agents(&mut self) {
        let terminals = self.terminals();
        let named = |id: &SessionId| {
            let terminal = terminals.iter().find(|t| t.id == *id);
            terminal.is_some_and(|t| t.agent.is_some() && given(&t.alias))
        };
        let mut names = std::mem::take(&mut self.agent_names);
        names.retain(|id, _| named(id));
        // Never the name of another terminal: a command would reach that one.
        let aliases = terminals.iter().map(|t| t.alias.clone());
        names.retain(|_, name| !terminals.iter().any(|t| t.alias == *name));
        let mut taken: HashSet<String> = aliases.chain(names.values().cloned()).collect();
        for terminal in &terminals {
            if names.contains_key(&terminal.id) || !named(&terminal.id) {
                continue;
            }
            if let Some(tool) = terminal.agent.as_deref().and_then(short) {
                let name = tool.free(|n| taken.contains(n)).to_string();
                taken.insert(name.clone());
                names.insert(terminal.id.clone(), name);
            }
        }
        self.agent_names = names;
    }

    /// What the terminal is called on the screen.
    pub(super) fn name_of(&self, id: &SessionId) -> Option<&str> {
        let name = self.agent_names.get(id).map(String::as_str);
        name.or_else(|| self.alias_of(id))
    }

    /// `claude (cmd-3)`: with the name commands use, where that is another one.
    pub(super) fn full_name(&self, id: &SessionId, alias: &str) -> String {
        match self.agent_names.get(id) {
            Some(name) => format!("{name} ({alias})"),
            None => alias.to_owned(),
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::layout::Rect;
    use weavr_types::{Layout, Stage, workspace_key};

    use super::super::app::Effect;
    use super::super::overlay::Overlay;
    use super::super::watch::Sample;
    use super::*;

    const AREA: Rect = Rect::new(0, 0, 120, 35);

    fn sid(c: char) -> SessionId {
        SessionId::parse(&format!("ses_{}", c.to_string().repeat(32))).unwrap()
    }

    fn numbered(n: u32) -> String {
        match n {
            1 => default_name().to_string(),
            n => format!("{}-{n}", default_name()),
        }
    }

    /// Three terminals nobody named, each in its tab.
    fn app() -> App {
        let layout = Layout::new(Some(sid('a')));
        let mut app = App::new("C:/code/shop-api".into(), layout, Vec::new());
        app.add_session(sid('a'), numbered(1), 88, 30);
        for (n, c) in [(2, 'b'), (3, 'c')] {
            let pane = app.layout.new_tab(&n.to_string());
            app.assign(pane, sid(c), numbered(n), 88, 30);
        }
        app.set_workspaces(Vec::new());
        app
    }

    fn agent(app: &App, session: char, tool: &str) -> Sample {
        Sample {
            session: sid(session).to_string(),
            workspace: workspace_key(&app.workspace),
            folder: app.workspace.clone(),
            alias: app.alias_of(&sid(session)).unwrap().to_owned(),
            agent: tool.into(),
            stage: Some(Stage::Tool),
            background: Some(Vec::new()),
        }
    }

    fn seen(app: &mut App, agents: &[(char, &str)]) {
        let samples = agents.iter().map(|(c, tool)| agent(app, *c, tool));
        let samples = samples.collect();
        app.agents_seen(samples, std::time::Instant::now());
    }

    fn text(app: &App) -> String {
        let mut terminal = Terminal::new(TestBackend::new(120, 35)).unwrap();
        terminal
            .draw(|f| super::super::view::render(app, f))
            .unwrap();
        let cells = terminal.backend().buffer().content().to_vec();
        let row = |r: &[ratatui::buffer::Cell]| r.iter().map(|c| c.symbol()).collect::<String>();
        cells.chunks(120).map(row).collect::<Vec<_>>().join("\n")
    }

    #[test]
    fn a_terminal_nobody_named_is_called_after_its_agent() {
        let mut app = app();
        seen(&mut app, &[('b', "Claude Code"), ('c', "Claude Code")]);
        let screen = text(&app);
        assert!(screen.contains("claude          working"), "{screen}");
        assert!(screen.contains("claude-2        working"), "{screen}");
        assert_eq!(app.tab_label(1), "claude");
        // What to type in a command is in the title of the pane's menu.
        app.on_keys(b"\x02m", AREA);
        let title = format!(" claude-2 ({}) ", numbered(3));
        assert!(text(&app).contains(&title), "{}", text(&app));
        app.overlay = None;
        // A shell without an agent keeps its name.
        assert_eq!(app.tab_label(0), numbered(1));
    }

    #[test]
    fn a_name_stays_while_others_come_and_go() {
        let mut app = app();
        seen(&mut app, &[('b', "Claude Code"), ('c', "Claude Code")]);
        seen(&mut app, &[('c', "Claude Code")]);
        assert_eq!(app.name_of(&sid('c')), Some("claude-2"));
        assert_eq!(app.name_of(&sid('b')), Some(numbered(2).as_str()));
        seen(&mut app, &[('a', "Own Tool"), ('c', "Claude Code")]);
        assert_eq!(app.name_of(&sid('a')), Some("own-tool"));
        assert_eq!(app.name_of(&sid('c')), Some("claude-2"));
    }

    #[test]
    fn a_chosen_name_wins_and_is_never_taken_by_another() {
        let mut app = app();
        app.sync_running(vec![
            (sid('a'), "claude".into()),
            (sid('b'), numbered(2)),
            (sid('c'), "web".into()),
        ]);
        let all = [
            ('a', "Claude Code"),
            ('b', "Claude Code"),
            ('c', "Claude Code"),
        ];
        seen(&mut app, &all);
        let names = ['a', 'b', 'c'].map(|c| app.name_of(&sid(c)).unwrap().to_owned());
        assert_eq!(names, ["claude", "claude-2", "web"]);
        // Someone gives that name to another terminal: it is that one's from now on.
        app.sync_running(vec![
            (sid('a'), "claude".into()),
            (sid('b'), numbered(2)),
            (sid('c'), "claude-2".into()),
        ]);
        seen(&mut app, &all);
        assert_eq!(app.name_of(&sid('b')), Some("claude-3"));
    }

    #[test]
    fn the_shown_name_is_offered_as_the_real_one() {
        let mut app = app();
        seen(&mut app, &[('c', "Claude Code")]);
        app.on_keys(b"\x02r", AREA);
        let Some(Overlay::Input(input)) = &app.overlay else {
            panic!("no field")
        };
        assert_eq!(input.value(), "claude");
        let effects = app.on_keys(b"\r", AREA);
        let renamed = Effect::RenameSession {
            session: sid('c'),
            alias: "claude".into(),
        };
        assert!(effects.contains(&renamed), "{effects:?}");
    }

    #[test]
    fn the_command_list_finds_it_by_both_names() {
        let mut app = app();
        seen(&mut app, &[('b', "Claude Code")]);
        app.layout.active_tab = 0;
        for typed in ["claude", &numbered(2)] {
            app.on_keys(b"\x02 ", AREA);
            app.on_keys(typed.as_bytes(), AREA);
            app.on_keys(b"\r", AREA);
            assert_eq!(app.layout.active_tab, 1, "{typed}");
            app.layout.active_tab = 0;
        }
    }

    #[test]
    fn a_tab_without_a_terminal_shows_its_number_once() {
        let mut app = app();
        app.layout.new_tab("4");
        assert_eq!(app.tab_label(3), "4");
        app.layout.tabs[3].title = Some("web".into());
        assert_eq!(app.tab_label(3), "web");
    }

    #[test]
    fn a_new_name_replaces_the_old_one_when_typed() {
        let old = numbered(3);
        let (after, before) = (format!("{old}-2"), format!("web-{old}"));
        for (keys, wanted) in [
            // Typing or pasting replaces it, an arrow keeps it.
            ("payments", "payments"),
            ("\x1b[200~payments\x1b[201~", "payments"),
            ("\x1b[C-2", after.as_str()),
            ("\x1b[Dweb-", &before),
            ("\x1b[Hweb-", &before),
            // Backspace takes all of it, Ctrl+U whatever is there.
            ("\x7fx", "x"),
            ("\x1b[C-2\x15web", "web"),
        ] {
            let mut app = app();
            app.on_keys(b"\x02r", AREA);
            app.on_keys(keys.as_bytes(), AREA);
            let Some(Overlay::Input(input)) = &app.overlay else {
                panic!("no field");
            };
            assert_eq!(input.value(), wanted, "{keys:?}");
        }
    }
}
