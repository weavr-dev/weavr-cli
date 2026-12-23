//! The left column: every workspace with the terminals in it, each exactly once, the work agents
//! left running under them, and the team and the settings at the bottom.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use weavr_types::Child;
use weavr_types::{SessionId, workspace_key};

use std::path::PathBuf;

use super::app::{App, Effect, Notice, Workspace};
use super::hits::{Target, clip, width};
use super::overlay::{Action, Item, Overlay, Panel};
use super::view::stage_style;
use super::watch::Mark;

/// From this many columns on the column is wide and names the tools and the teammates' devices.
const WIDE_FROM: u16 = 110;
const WIDE: u16 = 28;
const NARROW: u16 = 22;
/// Narrower terminals have no column: the panes would get too little.
pub(super) const COLUMN_FROM: u16 = 72;
/// Fewer columns than this tell nothing of a tool's name.
const TOOL_LEAST: u16 = 4;

/// How wide the left column is on a terminal of `total` columns; 0 when there is none.
pub fn sidebar_width(total: u16) -> u16 {
    match total {
        WIDE_FROM.. => WIDE,
        COLUMN_FROM.. => NARROW,
        _ => 0,
    }
}

/// A terminal that runs, in whichever workspace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Terminal {
    pub id: SessionId,
    pub alias: String,
    /// What it is called on the screen.
    pub name: String,
    pub mark: Option<Mark>,
    /// Its tool, when an agent runs in it.
    pub agent: Option<String>,
    /// What the agent left running.
    pub children: Vec<Child>,
    pub folder: PathBuf,
    /// Its workspace by its place in the list, and what that is called.
    pub workspace: Option<usize>,
    pub place: String,
    /// The tab of the open workspace it is in.
    pub tab: Option<usize>,
    /// Its program ended; a pane still shows its last screen, or it has a sign.
    pub ended: bool,
}

/// The sign of a terminal whose program ended.
pub const ENDED: char = '–';

impl Terminal {
    /// How it stands, in one sign.
    pub fn sign(&self) -> char {
        match self.mark {
            Some(mark) => mark.symbol(),
            None if self.ended => ENDED,
            None => '·',
        }
    }
}

/// A running terminal of another workspace, as the service lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Elsewhere {
    pub id: SessionId,
    pub alias: String,
    pub folder: PathBuf,
}

/// The folders where something runs but that nobody opened as a workspace yet.
pub(super) fn unlisted(elsewhere: &[Elsewhere], listed: &[Workspace]) -> Vec<Workspace> {
    let known: Vec<String> = listed.iter().map(|w| workspace_key(&w.path)).collect();
    let mut more: Vec<(String, Workspace)> = Vec::new();
    for terminal in elsewhere {
        let key = workspace_key(&terminal.folder);
        if known.contains(&key) {
            continue;
        }
        match more.iter_mut().find(|(k, _)| *k == key) {
            Some((_, workspace)) => workspace.running += 1,
            None => {
                let workspace = Workspace {
                    path: terminal.folder.clone(),
                    title: None,
                    running: 1,
                };
                more.push((key, workspace));
            }
        }
    }
    more.into_iter().map(|(_, workspace)| workspace).collect()
}

/// What the layout of the column needs to know of a terminal.
#[derive(Debug, Clone, Copy, Default)]
struct Node {
    /// Its place in the list of terminals.
    index: usize,
    /// How much it left running.
    work: usize,
    agent: bool,
    marked: bool,
    /// It waits for its owner, or has the keyboard: it is always shown.
    pinned: bool,
}

/// A workspace and its terminals.
#[derive(Debug, Clone, Default)]
struct Group {
    index: usize,
    open: bool,
    nodes: Vec<Node>,
}

/// A row, and how much is folded into it.
type Row = (Target, usize);

/// What is left out so that the rest fits.
struct Fold {
    /// By group and node.
    work: Vec<Vec<bool>>,
    hidden: Vec<Vec<bool>>,
    gone: Vec<bool>,
}

impl Fold {
    fn rows(&self, groups: &[Group]) -> Vec<Row> {
        let mut rows = Vec::new();
        for (g, group) in groups.iter().enumerate() {
            if self.gone[g] {
                continue;
            }
            let left_out = self.hidden[g].iter().filter(|h| **h).count();
            let shown_there = if group.open { 0 } else { left_out };
            rows.push((Target::Workspace(group.index), shown_there));
            for (n, node) in group.nodes.iter().enumerate() {
                if self.hidden[g][n] {
                    continue;
                }
                let folded = self.work[g][n];
                rows.push((
                    Target::Terminal(node.index),
                    if folded { node.work } else { 0 },
                ));
                if !folded {
                    rows.extend((0..node.work).map(|w| (Target::Work(node.index, w), 0)));
                }
            }
            if group.open && left_out > 0 {
                rows.push((Target::MoreTerminals, left_out));
            }
        }
        let gone = self.gone.iter().filter(|g| **g).count();
        if gone > 0 {
            rows.push((Target::AllWorkspaces, gone));
        }
        rows.push((Target::NewWorkspace, 0));
        rows
    }
}

/// Which rows a column of `room` rows has, and which of them stand at its bottom. Rows give way
/// in a fixed order, and each group that does says how many it hides: background work, plain
/// shells of other workspaces and then of this one, quiet agents of other workspaces, those workspaces, and what teammates share. The
/// open workspace, what waits for its owner and what has the keyboard stay to the last.
fn arrange(groups: &[Group], shared: usize, room: usize) -> (Vec<Row>, Vec<Row>) {
    let mut shares = Vec::new();
    if shared > 0 && room >= 9 {
        shares.push((Target::TeamShares, 0));
        let shown = shared.min(room / 4 - 1);
        shares.extend((0..shown).map(|i| (Target::TeamShare(i), 0)));
    }
    let mut foot = Vec::new();
    if room >= 6 {
        foot.extend([(Target::Team, 0), (Target::Settings, 0)]);
    }
    let blank = |g: &Group| vec![false; g.nodes.len()];
    let mut fold = Fold {
        work: groups.iter().map(blank).collect(),
        hidden: groups.iter().map(blank).collect(),
        gone: vec![false; groups.len()],
    };
    let bottom = shares.len() + foot.len();
    let fits = |fold: &Fold, bottom: usize| fold.rows(groups).len() + bottom <= room;

    let nodes = || {
        let each = groups.iter().enumerate();
        let each = each.flat_map(|(g, group)| (0..group.nodes.len()).map(move |n| (g, n)));
        each.collect::<Vec<_>>().into_iter().rev()
    };
    for (g, n) in nodes() {
        if groups[g].nodes[n].work > 0 && !fits(&fold, bottom) {
            fold.work[g][n] = true;
        }
    }
    let hide = |fold: &mut Fold, bottom: usize, may: &dyn Fn(&Group, &Node) -> bool| {
        for (g, group) in groups.iter().enumerate().rev() {
            let last = group.nodes.iter().enumerate().rev();
            let those =
                last.filter(|(n, node)| !node.pinned && !fold.hidden[g][*n] && may(group, node));
            let those: Vec<usize> = those.map(|(n, _)| n).collect();
            let none_yet = !fold.hidden[g].contains(&true);
            // The row that says how many are hidden takes the place of one.
            if group.open && none_yet && those.len() < 2 {
                continue;
            }
            for n in those {
                if !fits(fold, bottom) {
                    fold.hidden[g][n] = true;
                }
            }
        }
    };
    hide(&mut fold, bottom, &|g, n| !g.open && !n.agent && !n.marked);
    hide(&mut fold, bottom, &|g, n| g.open && !n.agent && !n.marked);
    hide(&mut fold, bottom, &|g, n| !g.open && !n.marked);
    // The furthest from the open one first.
    let open = groups.iter().position(|g| g.open).unwrap_or(0);
    let mut others: Vec<usize> = (0..groups.len())
        .filter(|g| !groups[*g].open && !groups[*g].nodes.iter().any(|n| n.pinned))
        .collect();
    others.sort_by_key(|g| std::cmp::Reverse((g.abs_diff(open), *g)));
    for g in others {
        if !fits(&fold, bottom) {
            fold.gone[g] = true;
        }
    }
    while !shares.is_empty() && !fits(&fold, shares.len() + foot.len()) {
        shares.pop();
    }
    if shares.len() == 1 {
        shares.clear();
    }
    let bottom = shares.len() + foot.len();
    hide(&mut fold, bottom, &|_, _| true);
    if !fits(&fold, bottom) {
        shares.clear();
        foot.clear();
    }
    let mut rows = fold.rows(groups);
    rows.truncate(room - shares.len() - foot.len());
    shares.extend(foot);
    (rows, shares)
}

impl App {
    /// The terminals this view knows, in the order of the column: by workspace, those of the open
    /// one by tab, then by name. Of those that ended, the ones a pane shows and the ones that
    /// ended with an error nobody has seen.
    pub(super) fn terminals(&self) -> Vec<Terminal> {
        let open = self.open_workspace();
        let keys: Vec<String> = self
            .workspaces()
            .iter()
            .map(|w| workspace_key(&w.path))
            .collect();
        let ended = |id: &SessionId| self.sessions.get(id).is_some_and(|s| s.ended.is_some());
        let mut all: Vec<Terminal> = Vec::new();
        let mut add = |id: SessionId, alias: &str, folder: &PathBuf, workspace: Option<usize>| {
            let tab = self.pane_of(&id).map(|(tab, _)| tab);
            let failed = self.endings.has_failed(&id);
            let ended = failed || ended(&id);
            if (ended && tab.is_none() && !failed) || all.iter().any(|t| t.id == id) {
                return;
            }
            let seen = self.agents.of(id.as_str()).filter(|_| !ended);
            let own_name = || folder.file_name().map(|n| n.to_string_lossy().into_owned());
            let place = workspace.map(|w| self.workspace_name(w));
            let name = self.agent_names.get(&id).map_or(alias, String::as_str);
            all.push(Terminal {
                name: name.to_owned(),
                alias: alias.to_owned(),
                mark: seen.and_then(|s| s.mark).or(failed.then_some(Mark::Failed)),
                agent: seen.map(|s| s.agent.clone()),
                children: seen.map(|s| s.children.clone()).unwrap_or_default(),
                folder: folder.clone(),
                workspace,
                place: place.or_else(own_name).unwrap_or_default(),
                tab,
                ended,
                id,
            });
        };
        let attached = self.sessions.keys().cloned().chain(self.hidden_sessions());
        for id in attached {
            let alias = self.alias_of(&id).unwrap_or_default().to_owned();
            add(id, &alias, &self.workspace, Some(open));
        }
        for agent in self.agents.agents() {
            if let Ok(id) = SessionId::parse(&agent.session) {
                let place = keys.iter().position(|k| *k == agent.workspace);
                add(id, &agent.alias, &agent.folder, place);
            }
        }
        for t in &self.elsewhere {
            let key = workspace_key(&t.folder);
            let place = keys.iter().position(|k| *k == key);
            // What was open a moment ago may still be on the service's last list.
            if place != Some(open) {
                add(t.id.clone(), &t.alias, &t.folder, place);
            }
        }
        for failed in self.endings.failed() {
            let key = workspace_key(&failed.folder);
            let place = keys.iter().position(|k| *k == key);
            if place.is_some() {
                add(failed.id.clone(), &failed.alias, &failed.folder, place);
            }
        }
        all.sort_by_cached_key(|t| {
            let place = t.workspace.unwrap_or(usize::MAX);
            let tab = t.tab.unwrap_or(usize::MAX);
            (place, tab, t.alias.clone(), t.id.to_string())
        });
        all
    }

    /// The terminal with the keyboard.
    pub(super) fn terminal_in_focus(&self) -> Option<&SessionId> {
        self.session_in(self.focused_pane()?)
    }

    /// The rows of the left column at `column`, from the second line of the terminal to the one
    /// above the status bar, each with how much is folded into it.
    pub(super) fn column_rows(&self, column: Rect, terminals: &[Terminal]) -> Vec<(Rect, Row)> {
        let open = self.open_workspace();
        let focus = self.terminal_in_focus();
        let group = |index: usize| Group {
            index,
            open: index == open,
            nodes: terminals
                .iter()
                .enumerate()
                .filter(|(_, t)| t.workspace == Some(index))
                .map(|(place, t)| Node {
                    index: place,
                    work: t.children.len(),
                    agent: t.agent.is_some(),
                    marked: t.mark.is_some(),
                    pinned: t.mark == Some(Mark::Waiting) || focus == Some(&t.id),
                })
                .collect(),
        };
        let groups: Vec<Group> = (0..self.workspaces().len()).map(group).collect();
        let room = usize::from(column.height.saturating_sub(2));
        let (top, bottom) = arrange(&groups, self.team_shares.len(), room);
        let from = room - bottom.len();
        let placed = top.into_iter().enumerate().chain((from..).zip(bottom));
        placed
            .map(|(i, row)| {
                let y = column.y + 1 + u16::try_from(i).unwrap_or(u16::MAX);
                (
                    Rect::new(column.x, y, column.width.saturating_sub(1), 1),
                    row,
                )
            })
            .collect()
    }

    pub(super) fn render_column(&self, frame: &mut Frame<'_>, area: Rect) {
        let Some(column) = self.sidebar_area(area) else {
            return;
        };
        let head = Rect {
            height: 1,
            width: column.width.saturating_sub(1),
            ..column
        };
        let style = self.theme.accent().add_modifier(Modifier::BOLD);
        let name = clip(&self.labels.weavr, head.width);
        frame.render_widget(Paragraph::new(name).style(style), head);
        let terminals = self.terminals();
        let rows = self.column_rows(column, &terminals);
        let shown = |t: &Target| match t {
            Target::Terminal(index) => terminals.get(*index),
            _ => None,
        };
        let names = rows.iter().filter_map(|(_, (t, _))| shown(t));
        let longest = names.map(|t| self.name_width(t)).max().unwrap_or(0);
        for (rect, (target, folded)) in rows {
            let line = match target {
                Target::Terminal(index) => {
                    let Some(terminal) = terminals.get(index) else {
                        continue;
                    };
                    if self.terminal_in_focus() == Some(&terminal.id) {
                        frame.buffer_mut().set_style(rect, self.theme.here());
                    }
                    self.terminal_row(terminal, folded, rect.width, longest)
                }
                Target::Work(index, work) => {
                    let children = terminals.get(index).map(|t| &t.children[..]);
                    self.work_row(children.unwrap_or_default(), work, rect.width)
                }
                target => self.other_row(target, folded, rect.width),
            };
            frame.render_widget(Paragraph::new(line), rect);
        }
    }

    fn is_shared(&self, terminal: &Terminal) -> bool {
        self.shares.shared(terminal.id.as_str())
    }

    fn name_width(&self, terminal: &Terminal) -> u16 {
        width(&terminal.name) + if self.is_shared(terminal) { 2 } else { 0 }
    }

    /// `› ! api ●   Claude Code +2  1`: where the keyboard is, its stage, its name, shared or
    /// not, the tool on a wide column, folded work, and the number of its tab.
    fn terminal_row(
        &self,
        terminal: &Terminal,
        folded: usize,
        room: u16,
        longest: u16,
    ) -> Line<'static> {
        let here = self.terminal_in_focus() == Some(&terminal.id);
        let shared = if self.is_shared(terminal) { " ●" } else { "" };
        let mut aside = match folded {
            0 => String::new(),
            n => format!(" +{n}"),
        };
        if terminal.workspace == Some(self.open_workspace()) {
            let tab = terminal.tab.map(|t| (t + 1).to_string());
            aside.push_str(&format!(" {}", tab.as_deref().unwrap_or("-")));
        }
        let room = room.saturating_sub(4 + width(&aside));
        // The tools stand below each other, right of the longest name that leaves them room.
        let tool = terminal
            .agent
            .as_deref()
            .filter(|_| room >= WIDE - NARROW + 8);
        let tool = tool.filter(|_| room + 1 + 4 + width(&aside) >= WIDE);
        let names = longest.min(room.saturating_sub(12).max(room / 2));
        let name_room = if tool.is_some() { names } else { room };
        let name = clip(&terminal.name, name_room.saturating_sub(width(shared)));
        let taken = width(shared) + width(&name);
        let gap = name_room.saturating_sub(taken);
        let left = room.saturating_sub(name_room + 1);
        let tool = tool.filter(|_| left >= TOOL_LEAST).map(|t| clip(t, left));
        let tool = tool.map(|t| format!(" {t}")).unwrap_or_default();
        let rest = room.saturating_sub(taken + gap + width(&tool));
        let blank = |n: u16| " ".repeat(usize::from(n));
        let sign = terminal.sign().to_string();
        let name_style = match terminal.ended && !here {
            true => self.theme.muted(),
            false => Style::default(),
        };
        let line = Line::from(vec![
            if here { "› " } else { "  " }.into(),
            Span::styled(sign, stage_style(terminal.mark, &self.theme)),
            " ".into(),
            Span::styled(name, name_style),
            Span::styled(shared, self.theme.shared()),
            blank(gap).into(),
            Span::styled(tool, self.theme.muted()),
            format!("{}{aside}", blank(rest)).into(),
        ]);
        match here {
            true => line.style(self.theme.here()),
            false => line,
        }
    }

    fn work_row(&self, children: &[Child], index: usize, room: u16) -> Line<'static> {
        let label = children.get(index).map(|c| self.child_label(c));
        let branch = super::agent_list::branch(index, children.len());
        let label = clip(&label.unwrap_or_default(), room.saturating_sub(7));
        Line::from(vec![
            Span::styled(format!("    {branch} "), self.theme.muted()),
            label.into(),
        ])
    }

    fn other_row(&self, target: Target, folded: usize, room: u16) -> Line<'static> {
        let theme = &self.theme;
        match target {
            Target::Workspace(index) => self.workspace_row(index, folded, room),
            Target::MoreTerminals => Line::styled(format!("  … +{folded}"), theme.muted()),
            Target::AllWorkspaces => {
                let label = format!("{} (+{folded})", self.labels.all_workspaces);
                Line::styled(clip(&label, room), theme.muted())
            }
            Target::NewWorkspace => {
                Line::styled(clip(&self.labels.new_workspace, room), theme.accent())
            }
            Target::TeamShares => {
                let count = format!(" {}", self.team_shares.len());
                let name = clip(&self.labels.team_shares, room - width(&count));
                let gap = room.saturating_sub(width(&name) + width(&count));
                let gap = " ".repeat(usize::from(gap));
                Line::styled(format!("{name}{gap}{count}"), theme.muted())
            }
            Target::TeamShare(index) => {
                let Some(share) = self.team_shares.get(index) else {
                    return Line::default();
                };
                let label = self.share_row_in(share, room);
                let left = room.saturating_sub(width(&label) + 1);
                if room + 1 < WIDE || left < TOOL_LEAST || self.has_namesake(share) {
                    return label.into();
                }
                let device = clip(&share.device, left);
                let gap = " ".repeat(usize::from(left - width(&device) + 1));
                Line::from(vec![
                    format!("{label}{gap}").into(),
                    Span::styled(device, theme.muted()),
                ])
            }
            Target::Team => Line::styled(clip(&self.team_label(), room), theme.accent()),
            _ => Line::styled(clip(&self.labels.settings, room), theme.accent()),
        }
    }

    /// `► shop-api  ● ! 4`: open or not, its name, shared, the most pressing stage in it, and
    /// how many terminals run there.
    fn workspace_row(&self, index: usize, folded: usize, room: u16) -> Line<'static> {
        let open = index == self.open_workspace();
        let count = match self.workspace_running(index) {
            0 => String::new(),
            n => format!(" {n}"),
        };
        let more = match folded {
            0 => String::new(),
            n => format!(" +{n}"),
        };
        let stage = self.workspace_mark(index);
        let symbol = stage.map_or_else(String::new, |s| format!(" {}", s.symbol()));
        let shared = match self.workspace_shared(index) {
            true => " ●",
            false => "",
        };
        let taken = [&count, &more, &symbol]
            .map(|t| width(t))
            .iter()
            .sum::<u16>()
            + width(shared);
        let room = room.saturating_sub(2 + taken);
        let name = clip(&self.workspace_name(index), room);
        let gap = usize::from(room.saturating_sub(width(&name)));
        let mark = if open { '►' } else { ' ' };
        let line = Line::from(vec![
            format!("{mark} {name}").into(),
            Span::styled(more, self.theme.muted()),
            " ".repeat(gap).into(),
            Span::styled(shared, self.theme.shared()),
            Span::styled(symbol, stage_style(stage, &self.theme)),
            count.into(),
        ]);
        match open {
            true => line.style(self.theme.accent().add_modifier(Modifier::BOLD)),
            false => line,
        }
    }

    /// Goes to the terminal `id`, in whichever workspace, or says that it is gone.
    pub(super) fn go_to(&mut self, id: &SessionId, effects: &mut Vec<Effect>) {
        let found = self.terminals().into_iter().find(|t| t.id == *id);
        let Some(terminal) = found else {
            self.notice = Some(Notice::Text(self.texts.get("tui.status.gone")));
            return;
        };
        if self.show_here(id, effects) || self.is_open(&terminal.folder) {
            return;
        }
        self.going_to = Some(id.clone());
        effects.push(Effect::OpenWorkspace {
            path: terminal.folder,
        });
    }

    /// Does what a click on a terminal, or on work under it, asks for.
    pub(super) fn go_to_nth(&mut self, index: usize, effects: &mut Vec<Effect>) {
        if let Some(terminal) = self.terminals().into_iter().nth(index) {
            self.go_to(&terminal.id, effects);
        }
    }

    pub(super) fn terminal_menu(&self, index: usize, at: (u16, u16)) -> Option<Overlay> {
        let terminal = self.terminals().into_iter().nth(index)?;
        let id = terminal.id;
        if let Some((_, pane)) = self.pane_of(&id) {
            return Some(self.pane_menu(pane, at));
        }
        if self.hidden_sessions().contains(&id) {
            return Some(self.hidden_menu(id, at));
        }
        if terminal.ended {
            let show = self.item("tui.menu.go_there", Action::GoTo(id));
            return Some(App::menu(at, terminal.alias, vec![show]));
        }
        let mut items = vec![self.item("tui.menu.go_there", Action::GoTo(id.clone()))];
        items.extend(self.stop_sharing(self.shares.of_session(id.as_str())));
        let title = self.full_name(&id, &terminal.alias);
        Some(App::menu(at, title, items))
    }

    /// The terminals of the open workspace in a window, for a column too low for them.
    pub(super) fn terminal_list(&self) -> Overlay {
        let open = Some(self.open_workspace());
        let here = self.terminals().into_iter().filter(|t| t.workspace == open);
        let items = here.map(|t| {
            let mut about = vec![self.full_name(&t.id, &t.alias)];
            about.extend(t.mark.map(|m| self.texts.get(m.key())));
            about.extend(t.agent.clone());
            let sign = t.sign();
            let here = self.terminal_in_focus() == Some(&t.id);
            let label = format!("{sign} {}", about.join(" · "));
            Item::new(label, Action::GoTo(t.id)).marked(here)
        });
        Overlay::Panel(Panel {
            title: self.workspace_name(self.open_workspace()),
            items: items.collect(),
            ..Panel::default()
        })
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use super::*;

    fn node(index: usize, work: usize, agent: bool, marked: bool, pinned: bool) -> Node {
        Node {
            index,
            work,
            agent,
            marked,
            pinned,
        }
    }

    /// The open workspace with `shells` plain terminals, `agents` of which each left `work`
    /// running, one with the keyboard and `waiting` that wait; `others` more workspaces, each
    /// with a quiet agent and a working one, the last with one that waits.
    fn groups(
        shells: usize,
        agents: usize,
        work: usize,
        waiting: usize,
        others: usize,
    ) -> Vec<Group> {
        let mut next = 0;
        let mut add = |nodes: &mut Vec<Node>, count, work, agent, marked, pinned| {
            for _ in 0..count {
                nodes.push(node(next, work, agent, marked, pinned));
                next += 1;
            }
        };
        let mut all = Vec::new();
        for index in 0..=others {
            let open = index == others / 2;
            let mut nodes = Vec::new();
            if open {
                add(&mut nodes, 1, 0, false, false, true);
                add(&mut nodes, waiting, 0, true, true, true);
                add(&mut nodes, agents, work, true, true, false);
                add(&mut nodes, shells, 0, false, false, false);
            } else {
                add(&mut nodes, 1, work, true, false, false);
                add(&mut nodes, 1, 0, true, true, false);
                add(
                    &mut nodes,
                    usize::from(index == others),
                    0,
                    true,
                    true,
                    true,
                );
            }
            all.push(Group { index, open, nodes });
        }
        all
    }

    fn has(rows: &[Row], target: Target) -> bool {
        rows.iter().any(|(t, _)| *t == target)
    }

    #[test]
    fn what_matters_is_never_hidden_and_what_is_hidden_is_counted() {
        for height in 6..=60_usize {
            let room = height - 2;
            for (shells, agents, work, waiting) in [
                (0, 0, 0, 0),
                (1, 1, 1, 0),
                (9, 0, 0, 1),
                (3, 4, 3, 1),
                (30, 30, 9, 1),
            ] {
                for others in [0, 1, 2, 9, 40] {
                    for shared in [0, 1, 40] {
                        let groups = groups(shells, agents, work, waiting, others);
                        let (top, foot) = arrange(&groups, shared, room);
                        let case = format!(
                            "{height}: {shells} {agents} {work} {waiting} {others} {shared}\n{top:?}"
                        );
                        assert!(top.len() + foot.len() <= room, "{case}");
                        let rows = [&top[..], &foot[..]].concat();
                        for (i, (t, _)) in rows.iter().enumerate() {
                            assert!(!has(&rows[..i], *t), "{t:?} twice: {case}");
                        }
                        if height >= 12 {
                            let open = groups.iter().find(|g| g.open).unwrap();
                            assert!(has(&rows, Target::Workspace(open.index)), "{case}");
                            for t in [Target::NewWorkspace, Target::Team, Target::Settings] {
                                assert!(has(&rows, t), "no {t:?}: {case}");
                            }
                            let pinned = groups.iter().flat_map(|g| &g.nodes);
                            for n in pinned.filter(|n| n.pinned) {
                                assert!(has(&rows, Target::Terminal(n.index)), "{n:?}: {case}");
                            }
                            // Everything is there or counted.
                            let sum = |wanted: fn(&Target) -> bool| -> usize {
                                let of = rows.iter().filter(|(t, _)| wanted(t));
                                of.map(|(_, n)| n).sum()
                            };
                            let count = |wanted: fn(&Target) -> bool| {
                                rows.iter().filter(|(t, _)| wanted(t)).count()
                            };
                            let spaces = count(|t| matches!(t, Target::Workspace(_)))
                                + sum(|t| matches!(t, Target::AllWorkspaces));
                            assert_eq!(spaces, others + 1, "{case}");
                            let shown = |g: &&Group| has(&rows, Target::Workspace(g.index));
                            let there: usize =
                                groups.iter().filter(shown).map(|g| g.nodes.len()).sum();
                            let terminals = count(|t| matches!(t, Target::Terminal(_)))
                                + sum(|t| {
                                    matches!(t, Target::MoreTerminals | Target::Workspace(_))
                                });
                            assert_eq!(terminals, there, "{case}");
                            for n in groups.iter().flat_map(|g| &g.nodes) {
                                let row = rows.iter().find(|r| r.0 == Target::Terminal(n.index));
                                let Some((_, folded)) = row else { continue };
                                let work = rows.iter().filter(
                                    |(t, _)| matches!(t, Target::Work(i, _) if *i == n.index),
                                );
                                assert_eq!(work.count() + folded, n.work, "{case}");
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn rows_give_way_in_the_agreed_order() {
        let groups = groups(4, 1, 2, 0, 2);
        let needs = |room| arrange(&groups, 0, room).0;
        let folds = |rows: &[Row], t: fn(&Target) -> bool| {
            rows.iter().any(|(target, n)| t(target) && *n > 0)
        };
        let work = |r: &[Row]| folds(r, |t| matches!(t, Target::Terminal(_)));
        let shells = |r: &[Row]| folds(r, |t| *t == Target::MoreTerminals);
        let quiet = |r: &[Row]| folds(r, |t| matches!(t, Target::Workspace(_)));
        let spaces = |r: &[Row]| folds(r, |t| *t == Target::AllWorkspaces);
        let mut before = [false; 4];
        let mut seen = Vec::new();
        for room in (6..40).rev() {
            let rows = needs(room);
            let now = [work(&rows), shells(&rows), quiet(&rows), spaces(&rows)];
            for step in 0..4 {
                if now[step] && !before[step] {
                    seen.push(step);
                }
            }
            before = now;
        }
        assert_eq!(seen, [0, 1, 2, 3], "work, shells, quiet agents, workspaces");
    }

    #[test]
    fn what_teammates_share_takes_a_quarter_at_most() {
        let shared = |height: usize, count| -> usize {
            let foot = arrange(&groups(1, 0, 0, 0, 0), count, height - 2).1;
            let of = |t: &Target| matches!(t, Target::TeamShares | Target::TeamShare(_));
            foot.iter().filter(|(t, _)| of(t)).count()
        };
        assert_eq!(shared(32, 40), 7, "a heading and six");
        assert_eq!(shared(32, 2), 3);
        assert_eq!(shared(11, 40), 2);
        assert_eq!(shared(10, 40), 0, "no room");
        assert_eq!(shared(32, 0), 0);
    }

    #[test]
    fn the_column_is_wide_only_beside_wide_panes() {
        let widths = [71, 72, 109, 110, 200].map(sidebar_width);
        assert_eq!(widths, [0, 22, 22, 28, 28]);
    }

    fn sid(c: char) -> SessionId {
        SessionId::parse(&format!("ses_{}", c.to_string().repeat(32))).unwrap()
    }

    fn elsewhere(c: char, alias: &str, folder: &str) -> Elsewhere {
        Elsewhere {
            id: sid(c),
            alias: alias.into(),
            folder: folder.into(),
        }
    }

    /// `api` in the open tab, `web` in another, `old` in none, and two in another folder.
    fn app() -> App {
        let layout = weavr_types::Layout::new(Some(sid('a')));
        let mut app = App::new("C:/code/shop-api".into(), layout, Vec::new());
        app.add_session(sid('a'), "api".into(), 70, 20);
        let pane = app.layout.new_tab("2");
        app.assign(pane, sid('b'), "web".into(), 70, 20);
        app.layout.active_tab = 0;
        app.add_unattached(sid('c'), "old".into());
        app.elsewhere = vec![
            elsewhere('d', "dev", "C:/code/shop-web"),
            elsewhere('e', "log", "C:/code/shop-web"),
            // The service's last list may still have one that is open here by now.
            elsewhere('b', "web", "C:/code/shop-api"),
        ];
        let listed = unlisted(&app.elsewhere, &[]);
        app.set_workspaces(listed);
        app
    }

    #[test]
    fn every_terminal_of_the_open_workspace_has_exactly_one_row() {
        let app = app();
        let column = Rect::new(0, 0, WIDE, 30);
        let terminals = app.terminals();
        let rows = app.column_rows(column, &terminals);
        let names = rows.iter().filter_map(|(_, (t, _))| match t {
            Target::Terminal(i) => Some((terminals[*i].alias.as_str(), terminals[*i].tab)),
            _ => None,
        });
        let names: Vec<_> = names.collect();
        let here = [("api", Some(0)), ("web", Some(1)), ("old", None)];
        assert_eq!(names, [&here[..], &[("dev", None), ("log", None)]].concat());
        // Where there is little room, those of the other workspace are only counted there.
        let rows = app.column_rows(Rect::new(0, 0, WIDE, 11), &terminals);
        let there = rows.iter().filter(|(_, (t, _))| match t {
            Target::Terminal(i) => terminals[*i].workspace != Some(app.open_workspace()),
            _ => false,
        });
        assert!(there.count() < 2);
    }

    #[test]
    fn a_folder_nobody_opened_is_listed_when_something_runs_there() {
        let app = app();
        let web = app
            .workspaces()
            .iter()
            .find(|w| w.path.ends_with("shop-web"));
        assert_eq!(web.unwrap().running, 2);
        assert_eq!(app.workspaces().len(), 2, "each folder once");
        assert!(unlisted(&app.elsewhere, app.workspaces()).is_empty());
    }

    #[test]
    fn a_plain_terminal_of_another_workspace_is_reached_there() {
        let mut app = app();
        let mut effects = Vec::new();
        app.go_to(&sid('e'), &mut effects);
        let path = PathBuf::from("C:/code/shop-web");
        assert_eq!(effects, [Effect::OpenWorkspace { path }]);
        assert_eq!(app.going_to, Some(sid('e')));
    }

    #[test]
    fn the_list_behind_the_counter_has_every_terminal_of_the_workspace() {
        let mut app = app();
        app.overlay = Some(app.terminal_list());
        let Some(Overlay::Panel(panel)) = &app.overlay else {
            panic!("no window")
        };
        let labels: Vec<&str> = panel.items.iter().map(|i| i.label.as_str()).collect();
        assert_eq!(labels, ["· api", "· web", "· old"]);
        assert!(panel.items[0].marked);
    }
}
