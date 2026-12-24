//! Every command of the interface with its key after the prefix, in one table. The key parser,
//! the command list and every place that shows a shortcut read it.

use weavr_types::Direction;

use super::keys::TuiCommand;

/// What a command is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Group {
    Terminals,
    Panes,
    Tabs,
    Go,
    Team,
    Weavr,
}

impl Group {
    /// The catalog key of its name.
    pub fn key(self) -> &'static str {
        match self {
            Terminals => "tui.group.terminals",
            Panes => "tui.group.panes",
            Tabs => "tui.group.tabs",
            Go => "tui.group.go",
            Team => "tui.group.team",
            Weavr => "tui.group.weavr",
        }
    }
}

/// What must be there for a command to do anything.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Needs {
    Nothing,
    Pane,
    /// A program that still runs in the focused pane.
    Running,
    Question,
}

#[derive(Debug, Clone, Copy)]
pub struct Command {
    pub id: TuiCommand,
    /// What the key sends.
    pub bytes: &'static [u8],
    /// What is written on it.
    pub key: &'static str,
    /// Its text is `tui.cmd.<name>` in the catalogs.
    pub name: &'static str,
    pub group: Group,
    pub needs: Needs,
}

const fn command(
    id: TuiCommand,
    (bytes, key): (&'static [u8], &'static str),
    name: &'static str,
    group: Group,
    needs: Needs,
) -> Command {
    Command {
        id,
        bytes,
        key,
        name,
        group,
        needs,
    }
}

use Direction::{Down, Left, Right, Up};
use Group::{Go, Panes, Tabs, Team, Terminals, Weavr};
use Needs::{Nothing, Pane, Question, Running};
use TuiCommand as Do;

/// In the order in which the command list offers them.
pub const COMMANDS: &[Command] = &[
    command(
        Do::NewTerminal,
        (b"C", "C"),
        "new_terminal",
        Terminals,
        Nothing,
    ),
    command(Do::SplitSideBySide, (b"%", "%"), "split_side", Panes, Pane),
    command(
        Do::SplitStacked,
        (b"\"", "\""),
        "split_stacked",
        Panes,
        Pane,
    ),
    command(
        Do::RenameTerminal,
        (b"r", "r"),
        "rename",
        Terminals,
        Running,
    ),
    command(Do::Find, (b"f", "f"), "find", Terminals, Pane),
    command(Do::ShareTerminal, (b"S", "S"), "share", Team, Running),
    command(Do::NewWorkspace, (b"N", "N"), "new_workspace", Go, Nothing),
    command(Do::NewTab, (b"c", "c"), "new_tab", Terminals, Nothing),
    command(Do::Attention, (b"g", "g"), "attention", Go, Nothing),
    command(Do::Agents, (b"a", "a"), "agents", Go, Nothing),
    command(Do::Workspaces, (b"w", "w"), "workspaces", Go, Nothing),
    command(Do::ClosePane, (b"x", "x"), "close_pane", Terminals, Pane),
    command(
        Do::TerminatePane,
        (b"X", "X"),
        "terminate",
        Terminals,
        Running,
    ),
    command(
        Do::Background,
        (b"B", "B"),
        "background",
        Terminals,
        Running,
    ),
    command(Do::TakeBack, (b"u", "u"), "take_back", Terminals, Nothing),
    command(Do::Menu, (b"m", "m"), "menu", Panes, Pane),
    command(Do::Alone, (b"z", "z"), "alone", Panes, Pane),
    command(Do::Column, (b"b", "b"), "column", Weavr, Nothing),
    command(Do::NextTab, (b"n", "n"), "next_tab", Tabs, Nothing),
    command(Do::PreviousTab, (b"p", "p"), "previous_tab", Tabs, Nothing),
    command(Do::RenameTab, (b",", ","), "rename_tab", Tabs, Pane),
    command(Do::CloseTab, (b"&", "&"), "close_tab", Tabs, Pane),
    command(Do::MoveTabLeft, (b"<", "<"), "move_tab_left", Tabs, Pane),
    command(Do::MoveTabRight, (b">", ">"), "move_tab_right", Tabs, Pane),
    command(
        Do::MoveWorkspaceUp,
        (b"{", "{"),
        "move_workspace_up",
        Go,
        Nothing,
    ),
    command(
        Do::MoveWorkspaceDown,
        (b"}", "}"),
        "move_workspace_down",
        Go,
        Nothing,
    ),
    command(Do::Focus(Left), (b"\x1b[D", "←"), "focus_left", Panes, Pane),
    command(
        Do::Focus(Right),
        (b"\x1b[C", "→"),
        "focus_right",
        Panes,
        Pane,
    ),
    command(Do::Focus(Up), (b"\x1b[A", "↑"), "focus_up", Panes, Pane),
    command(Do::Focus(Down), (b"\x1b[B", "↓"), "focus_down", Panes, Pane),
    command(
        Do::Grow(Left),
        (b"\x1b[1;5D", "Ctrl+←"),
        "grow_left",
        Panes,
        Pane,
    ),
    command(
        Do::Grow(Right),
        (b"\x1b[1;5C", "Ctrl+→"),
        "grow_right",
        Panes,
        Pane,
    ),
    command(
        Do::Grow(Up),
        (b"\x1b[1;5A", "Ctrl+↑"),
        "grow_up",
        Panes,
        Pane,
    ),
    command(
        Do::Grow(Down),
        (b"\x1b[1;5B", "Ctrl+↓"),
        "grow_down",
        Panes,
        Pane,
    ),
    command(Do::CutBrowsers, (b"k", "k"), "cut", Team, Nothing),
    command(Do::Detach, (b"d", "d"), "leave", Weavr, Nothing),
    command(Do::Settings, (b"s", "s"), "settings", Team, Nothing),
    command(Do::Team, (b"t", "t"), "team", Team, Nothing),
    command(Do::Help, (b"?", "?"), "help", Weavr, Nothing),
    command(Do::Question, (b"q", "q"), "question", Team, Question),
    command(Do::Commands, (b" ", "Space"), "commands", Weavr, Nothing),
];

/// A row of the key sheet and of the help: one command, or a few that belong together.
#[derive(Debug, Clone, Copy)]
pub struct Row {
    pub group: Group,
    pub commands: &'static [TuiCommand],
    /// A key that is no command, but good to know.
    pub fixed: Option<&'static str>,
    /// Its text is `tui.sheet.<name>` in the catalogs.
    pub name: &'static str,
}

const fn row(group: Group, commands: &'static [TuiCommand], name: &'static str) -> Row {
    Row {
        group,
        commands,
        fixed: None,
        name,
    }
}

const fn fixed(group: Group, key: &'static str, name: &'static str) -> Row {
    Row {
        group,
        commands: &[],
        fixed: Some(key),
        name,
    }
}

pub const ROWS: &[Row] = &[
    row(Terminals, &[Do::NewTab], "new_shell"),
    row(Terminals, &[Do::NewTerminal], "new_terminal"),
    row(Terminals, &[Do::RenameTerminal], "rename"),
    row(Terminals, &[Do::Find], "find"),
    row(Terminals, &[Do::ClosePane], "close_pane"),
    row(Terminals, &[Do::TakeBack], "take_back"),
    row(Terminals, &[Do::Background], "background"),
    row(Terminals, &[Do::TerminatePane], "terminate"),
    row(Panes, &[Do::SplitSideBySide, Do::SplitStacked], "split"),
    row(
        Panes,
        &[
            Do::Focus(Left),
            Do::Focus(Up),
            Do::Focus(Down),
            Do::Focus(Right),
        ],
        "move",
    ),
    row(
        Panes,
        &[
            Do::Grow(Left),
            Do::Grow(Up),
            Do::Grow(Down),
            Do::Grow(Right),
        ],
        "resize",
    ),
    row(Panes, &[Do::Alone], "alone"),
    row(Panes, &[Do::Menu], "menu"),
    fixed(Tabs, "1-9", "to_tab"),
    row(Tabs, &[Do::NextTab, Do::PreviousTab], "switch"),
    row(Tabs, &[Do::MoveTabLeft, Do::MoveTabRight], "move_tab"),
    row(Tabs, &[Do::RenameTab], "rename_tab"),
    row(Tabs, &[Do::CloseTab], "close_tab"),
    row(Go, &[Do::Attention], "attention"),
    row(Go, &[Do::Agents], "agents"),
    row(Go, &[Do::Workspaces], "workspaces"),
    row(Go, &[Do::NewWorkspace], "new_workspace"),
    row(
        Go,
        &[Do::MoveWorkspaceUp, Do::MoveWorkspaceDown],
        "move_workspace",
    ),
    row(Go, &[Do::Column], "column"),
    row(Team, &[Do::Question], "question"),
    row(Team, &[Do::ShareTerminal], "share"),
    row(Team, &[Do::Team], "team"),
    row(Team, &[Do::Settings], "settings"),
    row(Team, &[Do::CutBrowsers], "cut"),
    row(Weavr, &[Do::Commands], "commands"),
    row(Weavr, &[Do::Help], "help"),
    row(Weavr, &[Do::Detach], "leave"),
    fixed(Weavr, "Ctrl+B", "prefix"),
    fixed(Weavr, "Esc", "cancel"),
];

/// What is written on the key of `command`.
pub fn key_of(command: TuiCommand) -> &'static str {
    let found = COMMANDS.iter().find(|c| c.id == command);
    found.map_or("", |c| c.key)
}

/// The command whose key sends exactly `bytes` after the prefix.
pub fn command_for(bytes: &[u8]) -> Option<TuiCommand> {
    // Ten rows for them would say what one does.
    if let [digit @ b'1'..=b'9'] = bytes {
        return Some(Do::Tab(digit - b'0'));
    }
    let found = COMMANDS.iter().find(|c| c.bytes == bytes);
    found.map(|c| c.id)
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::super::keys::{KeyInput, KeyParser};
    use super::*;
    use crate::attach::prefix::PREFIX;

    #[test]
    fn every_key_in_the_table_gives_its_command_and_no_other() {
        let mut keys = HashSet::new();
        let mut names = HashSet::new();
        for (index, c) in COMMANDS.iter().enumerate() {
            let same = COMMANDS.iter().filter(|other| other.id == c.id).count();
            assert_eq!(same, 1, "{:?} is there once", c.id);
            assert!(keys.insert(c.key) && names.insert(c.name), "{}", c.key);
            // What is written on a key is what it sends.
            if let [byte @ 0x21..=0x7e] = c.bytes {
                assert_eq!(c.key, char::from(*byte).to_string());
            }
            // Also when its bytes come one by one.
            let all = [&[PREFIX], c.bytes].concat();
            for cut in 1..=all.len() {
                let mut parser = KeyParser::default();
                let mut got = parser.feed(&all[..cut]);
                got.extend(parser.feed(&all[cut..]));
                assert_eq!(got, [KeyInput::Command(c.id)], "{index}: {}", c.key);
                assert!(!parser.armed());
            }
        }
    }

    /// The compiler names the place to add a new command to the table.
    #[test]
    fn every_command_is_in_the_table() {
        let count = |id: TuiCommand| match id {
            Do::Focus(_) | Do::Grow(_) => 4,
            // The digits, which `command_for` knows.
            Do::Tab(_) => 0,
            Do::Detach
            | Do::SplitSideBySide
            | Do::SplitStacked
            | Do::NewTab
            | Do::NewTerminal
            | Do::NextTab
            | Do::PreviousTab
            | Do::ClosePane
            | Do::TerminatePane
            | Do::Background
            | Do::TakeBack
            | Do::Help
            | Do::Workspaces
            | Do::Agents
            | Do::Alone
            | Do::Find
            | Do::Column
            | Do::Attention
            | Do::Menu
            | Do::RenameTab
            | Do::CloseTab
            | Do::MoveTabLeft
            | Do::MoveTabRight
            | Do::MoveWorkspaceUp
            | Do::MoveWorkspaceDown
            | Do::Team
            | Do::Settings
            | Do::Question
            | Do::CutBrowsers
            | Do::Commands
            | Do::RenameTerminal
            | Do::ShareTerminal
            | Do::NewWorkspace => 1,
        };
        let kinds = 33 + 2;
        let found: HashSet<_> = COMMANDS
            .iter()
            .map(|c| std::mem::discriminant(&c.id))
            .collect();
        assert_eq!(found.len(), kinds);
        for c in COMMANDS {
            let kind = std::mem::discriminant(&c.id);
            let same = COMMANDS.iter().map(|o| std::mem::discriminant(&o.id));
            assert_eq!(
                same.filter(|k| *k == kind).count(),
                count(c.id),
                "{:?}",
                c.id
            );
        }
    }
}
