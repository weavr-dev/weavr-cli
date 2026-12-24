//! The left column: every workspace with the terminals in it, each exactly once, the work agents
//! left running under them, and what teammates share at the bottom.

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
/// Columns of a name that go before the word for how its terminal stands.
const NAME_LEAST: u16 = 8;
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

/// Further down the rows of helpers are not moved any more.
const DEEPEST: usize = 3;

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
    /// Where it runs, and the workspace that lists it.
    pub folder: PathBuf,
    pub home: PathBuf,
    /// So many starters stand above it.
    pub depth: usize,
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

/// Where a session is listed (`session-10`, 2.3), and where it runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listed {
    pub starter: Option<SessionId>,
    pub home: PathBuf,
    pub folder: PathBuf,
}

/// Each helper behind its starter, where both are in the same workspace; the others stay in
/// their order.
fn below_starters(
    mut all: Vec<Terminal>,
    starter: impl Fn(&SessionId) -> Option<SessionId>,
) -> Vec<Terminal> {
    let place = |t: &Terminal| (t.id.clone(), t.workspace);
    let known: Vec<_> = all.iter().map(place).collect();
    let above: Vec<Option<usize>> = known
        .iter()
        .map(|(id, workspace)| {
            let starter = starter(id)?;
            let there = |(id, w): &(SessionId, Option<usize>)| *id == starter && w == workspace;
            known.iter().position(there)
        })
        .collect();
    let mut order = Vec::new();
    // From the last to the first: the first one is taken from the stack next.
    let mut next: Vec<(usize, usize)> = (0..all.len())
        .rev()
        .filter(|i| above[*i].is_none())
        .map(|i| (i, 0))
        .collect();
    while let Some((i, depth)) = next.pop() {
        order.push(i);
        all[i].depth = depth;
        let helpers = (0..all.len()).rev().filter(|h| above[*h] == Some(i));
        next.extend(helpers.map(|h| (h, depth + 1)));
    }
    let mut all: Vec<Option<Terminal>> = all.into_iter().map(Some).collect();
    order.into_iter().filter_map(|i| all[i].take()).collect()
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
        if !more.iter().any(|(k, _)| *k == key) {
            let workspace = Workspace {
                path: terminal.folder.clone(),
                title: None,
                place: None,
            };
            more.push((key, workspace));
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
    let blank = |g: &Group| vec![false; g.nodes.len()];
    let mut fold = Fold {
        work: groups.iter().map(blank).collect(),
        hidden: groups.iter().map(blank).collect(),
        gone: vec![false; groups.len()],
    };
    let bottom = shares.len();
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
    while !shares.is_empty() && !fits(&fold, shares.len()) {
        shares.pop();
    }
    if shares.len() == 1 {
        shares.clear();
    }
    let bottom = shares.len();
    hide(&mut fold, bottom, &|_, _| true);
    if !fits(&fold, bottom) {
        shares.clear();
    }
    let mut rows = fold.rows(groups);
    rows.truncate(room - shares.len());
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
        let mut add = |id: SessionId, alias: &str, home: &PathBuf, workspace: Option<usize>| {
            let listed = self.places.get(&id);
            let folder = listed.map_or(home, |l| &l.folder);
            let home = listed.map_or(home, |l| &l.home);
            let tab = self.pane_of(&id).map(|(tab, _)| tab);
            let failed = self.endings.has_failed(&id);
            let ended = failed || ended(&id);
            let gone = (ended && tab.is_none() && !failed) || self.closings.has(&id);
            if gone || all.iter().any(|t| t.id == id) {
                return;
            }
            let seen = self.agents.of(id.as_str()).filter(|_| !ended);
            let own_name = || home.file_name().map(|n| n.to_string_lossy().into_owned());
            let place = workspace.map(|w| self.workspace_name(w));
            let name = self.agent_names.get(&id).map_or(alias, String::as_str);
            all.push(Terminal {
                name: name.to_owned(),
                alias: alias.to_owned(),
                mark: seen.and_then(|s| s.mark).or(failed.then_some(Mark::Failed)),
                agent: seen.map(|s| s.agent.clone()),
                children: seen.map(|s| s.children.clone()).unwrap_or_default(),
                folder: folder.clone(),
                home: home.clone(),
                depth: 0,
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
                let home = self.places.get(&id).map(|l| workspace_key(&l.home));
                let home = home.as_ref().unwrap_or(&agent.workspace);
                let place = keys.iter().position(|k| k == home);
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
        below_starters(all, |id| self.places.get(id)?.starter.clone())
    }

    /// The folder a session runs in: that is what a share reaches, wherever it is listed.
    pub(super) fn folder_of(&self, id: &SessionId) -> PathBuf {
        let listed = self.places.get(id).map(|l| &l.folder);
        listed.unwrap_or(&self.workspace).clone()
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
        // Air before each workspace, or nowhere: rows must not stand together by chance.
        let begins = |(i, (target, _)): (usize, &Row)| {
            // The first one too: the name above it is Weavr's, not a workspace.
            let apart = matches!(
                target,
                Target::Workspace(_) | Target::AllWorkspaces | Target::NewWorkspace
            );
            i == 0 || apart
        };
        let gaps = top.iter().enumerate().filter(|row| begins(*row)).count();
        let airy = top.len() + gaps <= from;
        let mut y = 0;
        let mut placed = Vec::new();
        for (i, row) in top.into_iter().enumerate() {
            y += usize::from(airy && begins((i, &row)));
            placed.push((y, row));
            y += 1;
        }
        let placed = placed.into_iter().chain((from..).zip(bottom));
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
        // A bar of its own, like the last row: the program's name is no workspace.
        frame.buffer_mut().set_style(head, self.theme.bar());
        let style = self.theme.accent().add_modifier(Modifier::BOLD);
        let name = clip(&self.labels.weavr, head.width);
        frame.render_widget(Paragraph::new(Span::styled(name, style)), head);
        let terminals = self.terminals();
        let rows = self.column_rows(column, &terminals);
        let listed = |index: usize| {
            let mut rows = rows.iter();
            rows.any(|(_, (target, _))| *target == Target::Terminal(index))
        };
        // Where the list leaves room, a line under the name parts the two without colours too.
        let below = Rect::new(head.x, head.y + 1, head.width, 1);
        if rows.first().is_some_and(|(first, _)| first.y > below.y) {
            let line = "─".repeat(usize::from(below.width));
            frame.render_widget(Paragraph::new(line).style(self.theme.border()), below);
        }
        // The most pressing sign of those that have no row, by workspace.
        let hidden = |workspace: usize| {
            let all = terminals.iter().enumerate();
            let there = all.filter(|(i, t)| t.workspace == Some(workspace) && !listed(*i));
            there.filter_map(|(_, t)| t.mark).max()
        };
        let hidden: Vec<Option<Mark>> = (0..self.workspaces().len()).map(hidden).collect();
        let told = |target: Target| rows.iter().any(|(_, (t, _))| *t == target);
        let open = hidden.get(self.open_workspace()).copied().flatten();
        let more_below = told(Target::MoreTerminals);
        let gone = (0..hidden.len()).filter(|w| !told(Target::Workspace(*w)));
        let gone = gone.filter_map(|w| hidden[w]).max();
        let mut rows = rows.into_iter().peekable();
        while let Some((rect, (target, folded))) = rows.next() {
            let line = match target {
                Target::Workspace(index) => {
                    if self.held_workspace() == Some(index) {
                        frame.buffer_mut().set_style(rect, self.theme.selected());
                    }
                    let below = rows.peek().map(|(_, (target, _))| *target);
                    let listed = matches!(below, Some(Target::Terminal(_)));
                    // The row below the terminals of the open one says it.
                    let told_below = more_below && index == self.open_workspace();
                    let mark = hidden.get(index).copied().flatten();
                    let mark = mark.filter(|_| !told_below);
                    self.workspace_row(index, (listed, mark), folded, rect.width)
                }
                Target::Terminal(index) => {
                    let Some(terminal) = terminals.get(index) else {
                        continue;
                    };
                    if self.terminal_in_focus() == Some(&terminal.id) {
                        frame.buffer_mut().set_style(rect, self.theme.here());
                    }
                    self.terminal_row(terminal, folded, rect.width)
                }
                Target::Work(index, work) => {
                    let children = terminals.get(index).map(|t| &t.children[..]);
                    self.work_row(children.unwrap_or_default(), work, rect.width)
                }
                target => {
                    let mark = match target {
                        Target::MoreTerminals => open,
                        Target::AllWorkspaces => gone,
                        _ => None,
                    };
                    let mut line = self.other_row(target, folded, rect.width);
                    if let Some(mark) = mark {
                        let sign = format!(" {}", mark.symbol());
                        let style = stage_style(Some(mark), &self.theme);
                        line.push_span(Span::styled(sign, style));
                    }
                    line
                }
            };
            frame.render_widget(Paragraph::new(line), rect);
        }
    }

    fn is_shared(&self, terminal: &Terminal) -> bool {
        self.shares.shared(terminal.id.as_str())
    }

    /// `  › api ●     working`: where the keyboard is, its name, shared or not, folded work, and
    /// how it stands in a word; its tool on a wide column while there is nothing to say.
    fn terminal_row(&self, terminal: &Terminal, folded: usize, room: u16) -> Line<'static> {
        let here = self.terminal_in_focus() == Some(&terminal.id);
        let shared = if self.is_shared(terminal) { " ●" } else { "" };
        let more = match folded {
            0 => String::new(),
            n => format!(" +{n}"),
        };
        let below = match terminal.depth.min(DEEPEST) {
            0 => String::new(),
            depth => format!("{}└ ", "  ".repeat(depth - 1)),
        };
        let room = room.saturating_sub(4 + width(shared) + width(&more) + width(&below));
        let name = width(&terminal.name);
        let elsewhere = match workspace_key(&terminal.folder) == workspace_key(&terminal.home) {
            true => None,
            false => terminal.folder.file_name(),
        };
        // Where it runs matters more than its tool, which its name often says.
        let aside = elsewhere.map(|n| n.to_string_lossy().into_owned());
        let aside = aside.or_else(|| terminal.agent.clone());
        let state = terminal.mark.map(Mark::short);
        let state = state.or(terminal.ended.then_some("tui.short.ended"));
        let (aside, style) = match (state, &aside) {
            (Some(key), _) => {
                let word = self.texts.get(key);
                // The name comes before the word, which has a sign to stand for it.
                let word = match name.min(NAME_LEAST) + 1 + width(&word) <= room {
                    true => word,
                    false => terminal.sign().to_string(),
                };
                let style = match terminal.mark {
                    Some(_) => stage_style(terminal.mark, &self.theme),
                    None => self.theme.muted(),
                };
                (word, style)
            }
            (None, Some(tool)) => {
                let left = room.saturating_sub(name + 2);
                let wide = room + 5 + width(shared) + width(&more) + width(&below) >= WIDE;
                let tool = match wide && left >= TOOL_LEAST {
                    true => clip(tool, left),
                    false => String::new(),
                };
                (tool, self.theme.muted())
            }
            (None, None) => (String::new(), Style::default()),
        };
        let taken = if aside.is_empty() {
            0
        } else {
            width(&aside) + 1
        };
        let name = clip(&terminal.name, room.saturating_sub(taken));
        let gap = room.saturating_sub(width(&name) + width(&aside));
        let name_style = match terminal.ended && !here {
            true => self.theme.muted(),
            false => Style::default(),
        };
        let line = Line::from(vec![
            if here { "  › " } else { "    " }.into(),
            Span::styled(below, self.theme.muted()),
            Span::styled(name, name_style),
            Span::styled(shared, self.theme.shared()),
            Span::styled(more, self.theme.muted()),
            " ".repeat(usize::from(gap)).into(),
            Span::styled(aside, style),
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
            Target::MoreTerminals => Line::styled(format!("    … +{folded}"), theme.muted()),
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
                let rule = match gap {
                    0 | 1 => " ".repeat(usize::from(gap)),
                    _ => format!(" {}", "─".repeat(usize::from(gap - 1))),
                };
                Line::from(vec![
                    Span::styled(name, theme.muted()),
                    Span::styled(rule, theme.border()),
                    Span::styled(count, theme.muted()),
                ])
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
            _ => Line::default(),
        }
    }

    /// `▼ shop-api  ●`: whether its terminals are listed below it, its name, shared, and of those
    /// that are not listed how many there are and the most pressing sign.
    fn workspace_row(
        &self,
        index: usize,
        (listed, stage): (bool, Option<Mark>),
        folded: usize,
        room: u16,
    ) -> Line<'static> {
        let open = index == self.open_workspace();
        let more = match folded {
            0 => String::new(),
            n => format!(" +{n}"),
        };
        let symbol = stage.map_or_else(String::new, |s| format!(" {}", s.symbol()));
        let shared = match self.workspace_shared(index) {
            true => " ●",
            false => "",
        };
        let taken = width(&more) + width(&symbol) + width(shared);
        let room = room.saturating_sub(2 + taken);
        let name = clip(&self.workspace_name(index), room);
        let gap = usize::from(room.saturating_sub(width(&name)));
        let mark = if listed { '▼' } else { '►' };
        let line = Line::from(vec![
            format!("{mark} {name}").into(),
            Span::styled(shared, self.theme.shared()),
            " ".repeat(gap).into(),
            Span::styled(more, self.theme.muted()),
            Span::styled(symbol, stage_style(stage, &self.theme)),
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
        if self.show_here(id, effects) || self.is_open(&terminal.home) {
            return;
        }
        self.going_to = Some(id.clone());
        effects.push(Effect::OpenWorkspace {
            path: terminal.home,
        });
    }

    /// Does what a click on work under a terminal asks for.
    pub(super) fn look_at_nth(&mut self, index: usize, work: usize, effects: &mut Vec<Effect>) {
        let Some(terminal) = self.terminals().into_iter().nth(index) else {
            return;
        };
        let child = terminal.children.get(work);
        if !child.is_some_and(|child| self.look_at(&terminal.id, child, effects)) {
            self.go_to(&terminal.id, effects);
        }
    }

    /// Does what a click on a terminal asks for.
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
    use crate::tui::testing::rows;
    use crate::tui::testing::sid;
    use crate::tui::watch::Sample;
    use std::path::Path;
    use weavr_types::Layout;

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
                            assert!(has(&rows, Target::NewWorkspace), "{case}");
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
        let rows = app.column_rows(Rect::new(0, 0, WIDE, 9), &terminals);
        let there = rows.iter().filter(|(_, (t, _))| match t {
            Target::Terminal(i) => terminals[*i].workspace != Some(app.open_workspace()),
            _ => false,
        });
        assert!(there.count() < 2);
    }

    #[test]
    fn a_folder_nobody_opened_is_listed_when_something_runs_there() {
        let app = app();
        let mut folders = app.workspaces().iter();
        assert!(folders.any(|w| w.path.ends_with("shop-web")));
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

    #[test]
    fn a_helper_stands_below_its_starter_and_says_where_it_runs() {
        let mut app = app();
        let api = PathBuf::from("C:/code/shop-api");
        let listed = |starter: char, folder: &str| Listed {
            starter: Some(sid(starter)),
            home: api.clone(),
            folder: folder.into(),
        };
        // `f` was started from `a` in another folder, `1` from `f`; `d` from one that is
        // gone.
        app.add_session(sid('f'), "review".into(), 80, 24);
        app.add_session(sid('1'), "tests".into(), 80, 24);
        app.places.insert(sid('f'), listed('a', "C:/code/docs"));
        app.places.insert(sid('1'), listed('f', "C:/code/shop-api"));
        app.places.insert(sid('d'), listed('9', "C:/code/shop-web"));
        app.agents.observe(vec![Sample {
            session: sid('f').to_string(),
            workspace: workspace_key(Path::new("C:/code/docs")),
            folder: "C:/code/docs".into(),
            alias: "review".into(),
            agent: "Codex".into(),
            ..Sample::default()
        }]);
        let all = app.terminals();
        let names: Vec<_> = all.iter().map(|t| (t.name.as_str(), t.depth)).collect();
        assert_eq!(
            names[..4],
            [("api", 0), ("review", 1), ("tests", 2), ("web", 0)]
        );
        let shown = rows(&app, (120, 30));
        let row = |name: &str| {
            let found = shown.iter().find(|r| r.contains(name));
            let row: String = found.unwrap().chars().take(usize::from(WIDE)).collect();
            row
        };
        assert!(row("review").contains("    └ review"), "{shown:#?}");
        assert!(
            row("review")
                .trim_end_matches('│')
                .trim_end()
                .ends_with("docs")
        );
        assert!(row("tests").contains("      └ tests"), "{shown:#?}");
        // What a share of the terminal offers beside it is its own folder.
        assert_eq!(app.folder_of(&sid('f')), PathBuf::from("C:/code/docs"));
        // From elsewhere the workspace that lists it is opened, not its folder.
        app.switch("C:/code/shop-web".into(), Layout::new(None));
        app.elsewhere = vec![elsewhere('f', "review", "C:/code/shop-api")];
        let mut effects = Vec::new();
        app.go_to(&sid('f'), &mut effects);
        assert_eq!(effects, [Effect::OpenWorkspace { path: api }]);
    }
}
