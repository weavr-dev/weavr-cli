//! Tabs and panes of a workspace (§3.3). Pure data: no terminal, no process.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::SessionId;

/// Identity of a pane within one workspace layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct PaneId(pub u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SplitDir {
    /// First pane left, second right.
    SideBySide,
    /// First pane on top, second below.
    Stacked,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum PaneNode {
    /// `session: None` is an empty pane (for example after a restart, D-5).
    Leaf {
        pane: PaneId,
        session: Option<SessionId>,
    },
    /// `ratio_permille` is the first child's share, kept within 100–900.
    Split {
        dir: SplitDir,
        ratio_permille: u16,
        first: Box<PaneNode>,
        second: Box<PaneNode>,
    },
}

impl PaneNode {
    /// The panes with what they show, the first half of a split before the second.
    pub fn leaves(&self) -> Vec<(PaneId, Option<&SessionId>)> {
        match self {
            PaneNode::Leaf { pane, session } => vec![(*pane, session.as_ref())],
            PaneNode::Split { first, second, .. } => [first.leaves(), second.leaves()].concat(),
        }
    }

    /// The sessions its panes show.
    pub fn sessions(&self) -> Vec<&SessionId> {
        self.leaves().into_iter().filter_map(|(_, s)| s).collect()
    }

    /// What `pane` shows; `None` when it is not here.
    pub fn leaf(&self, pane: PaneId) -> Option<Option<&SessionId>> {
        let mut leaves = self.leaves().into_iter();
        leaves.find_map(|(p, session)| (p == pane).then_some(session))
    }

    pub fn pane_of(&self, session: &SessionId) -> Option<PaneId> {
        let mut leaves = self.leaves().into_iter();
        leaves.find_map(|(pane, s)| (s == Some(session)).then_some(pane))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tab {
    pub name: String,
    /// The name its owner gave it; without one it is shown by its session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub root: PaneNode,
    pub focus: PaneId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Layout {
    /// The workspace's name, when its owner gave it one other than the folder's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub tabs: Vec<Tab>,
    pub active_tab: usize,
    next_pane: u32,
    /// Sessions whose pane was closed while they ran on. One that is neither here nor in a
    /// pane was started elsewhere and has not been shown yet.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    background: Vec<SessionId>,
}

/// A rectangle in character cells.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x: u16,
    pub y: u16,
    pub width: u16,
    pub height: u16,
}

pub const MIN_RATIO: u16 = 100;
pub const MAX_RATIO: u16 = 900;

fn first_leaf(node: &PaneNode) -> PaneId {
    match node {
        PaneNode::Leaf { pane, .. } => *pane,
        PaneNode::Split { first, .. } => first_leaf(first),
    }
}

fn contains(node: &PaneNode, target: PaneId) -> bool {
    match node {
        PaneNode::Leaf { pane, .. } => *pane == target,
        PaneNode::Split { first, second, .. } => {
            contains(first, target) || contains(second, target)
        }
    }
}

fn for_each_leaf(node: &mut PaneNode, f: &mut impl FnMut(PaneId, &mut Option<SessionId>)) {
    match node {
        PaneNode::Leaf { pane, session } => f(*pane, session),
        PaneNode::Split { first, second, .. } => {
            for_each_leaf(first, f);
            for_each_leaf(second, f);
        }
    }
}

/// Replaces the leaf `target` by `make(leaf)`; returns whether it was found.
fn replace_leaf(
    node: &mut PaneNode,
    target: PaneId,
    make: &mut impl FnMut(PaneNode) -> PaneNode,
) -> bool {
    match node {
        PaneNode::Leaf { pane, .. } if *pane == target => {
            let leaf = std::mem::replace(
                node,
                PaneNode::Leaf {
                    pane: target,
                    session: None,
                },
            );
            *node = make(leaf);
            true
        }
        PaneNode::Leaf { .. } => false,
        PaneNode::Split { first, second, .. } => {
            replace_leaf(first, target, make) || replace_leaf(second, target, make)
        }
    }
}

/// Removes the leaf `target` from below a split; the sibling takes the split's place.
fn remove_leaf(node: &mut PaneNode, target: PaneId) -> bool {
    let PaneNode::Split { first, second, .. } = node else {
        return false;
    };
    let survivor = if matches!(**first, PaneNode::Leaf { pane, .. } if pane == target) {
        Some(std::mem::replace(
            &mut **second,
            PaneNode::Leaf {
                pane: target,
                session: None,
            },
        ))
    } else if matches!(**second, PaneNode::Leaf { pane, .. } if pane == target) {
        Some(std::mem::replace(
            &mut **first,
            PaneNode::Leaf {
                pane: target,
                session: None,
            },
        ))
    } else {
        None
    };
    match survivor {
        Some(survivor) => {
            *node = survivor;
            true
        }
        None => remove_leaf(first, target) || remove_leaf(second, target),
    }
}

enum Resized {
    NotFound,
    FoundLeaf,
    Applied,
}

fn clamp_ratio(value: i32) -> u16 {
    u16::try_from(value.clamp(i32::from(MIN_RATIO), i32::from(MAX_RATIO))).unwrap_or(MIN_RATIO)
}

fn resize_in(node: &mut PaneNode, target: PaneId, delta: i32) -> Resized {
    match node {
        PaneNode::Leaf { pane, .. } => {
            if *pane == target {
                Resized::FoundLeaf
            } else {
                Resized::NotFound
            }
        }
        PaneNode::Split {
            ratio_permille,
            first,
            second,
            ..
        } => match resize_in(first, target, delta) {
            Resized::Applied => Resized::Applied,
            Resized::FoundLeaf => {
                *ratio_permille = clamp_ratio(i32::from(*ratio_permille) + delta);
                Resized::Applied
            }
            Resized::NotFound => match resize_in(second, target, delta) {
                Resized::Applied => Resized::Applied,
                Resized::FoundLeaf => {
                    *ratio_permille = clamp_ratio(i32::from(*ratio_permille) - delta);
                    Resized::Applied
                }
                Resized::NotFound => Resized::NotFound,
            },
        },
    }
}

fn share(total: u16, ratio_permille: u16) -> u16 {
    u16::try_from(u32::from(total) * u32::from(ratio_permille) / 1000).unwrap_or(total)
}

fn collect_rects(node: &PaneNode, area: Rect, out: &mut Vec<(PaneId, Rect)>) {
    match node {
        PaneNode::Leaf { pane, .. } => out.push((*pane, area)),
        PaneNode::Split {
            dir,
            ratio_permille,
            first,
            second,
        } => {
            let (a, b) = child_areas(*dir, *ratio_permille, area);
            collect_rects(first, a, out);
            collect_rects(second, b, out);
        }
    }
}

fn overlap(a_start: u16, a_len: u16, b_start: u16, b_len: u16) -> u16 {
    let start = a_start.max(b_start);
    let end = (a_start + a_len).min(b_start + b_len);
    end.saturating_sub(start)
}

impl Layout {
    /// One tab with one pane.
    pub fn new(session: Option<SessionId>) -> Layout {
        let pane = PaneId(0);
        Layout {
            title: None,
            tabs: vec![Tab {
                name: "1".to_owned(),
                title: None,
                root: PaneNode::Leaf { pane, session },
                focus: pane,
            }],
            active_tab: 0,
            next_pane: 1,
            background: Vec::new(),
        }
    }

    pub fn active(&self) -> Option<&Tab> {
        self.tabs.get(self.active_tab)
    }

    fn fresh_pane(&mut self) -> PaneId {
        let pane = PaneId(self.next_pane);
        self.next_pane += 1;
        pane
    }

    /// Splits `pane`; the new pane is empty, takes half the space and gets the focus.
    pub fn split(&mut self, pane: PaneId, dir: SplitDir) -> Option<PaneId> {
        let index = self.tabs.iter().position(|t| contains(&t.root, pane))?;
        let fresh = self.fresh_pane();
        let tab = &mut self.tabs[index];
        replace_leaf(&mut tab.root, pane, &mut |leaf| PaneNode::Split {
            dir,
            ratio_permille: 500,
            first: Box::new(leaf),
            second: Box::new(PaneNode::Leaf {
                pane: fresh,
                session: None,
            }),
        });
        tab.focus = fresh;
        Some(fresh)
    }

    /// Removes `pane`; its sibling takes the space. A tab without panes is removed.
    pub fn close(&mut self, pane: PaneId) {
        let Some(index) = self.tabs.iter().position(|t| contains(&t.root, pane)) else {
            return;
        };
        let tab = &mut self.tabs[index];
        if matches!(tab.root, PaneNode::Leaf { .. }) {
            self.close_tab(index);
            return;
        }
        let background = &mut self.background;
        for_each_leaf(&mut tab.root, &mut |id, session| {
            if id == pane {
                background.extend(session.take());
            }
        });
        remove_leaf(&mut tab.root, pane);
        if tab.focus == pane {
            tab.focus = first_leaf(&tab.root);
        }
    }

    /// Removes the tab at `index`; the sessions its panes show keep running.
    pub fn close_tab(&mut self, index: usize) {
        if index >= self.tabs.len() {
            return;
        }
        let mut tab = self.tabs.remove(index);
        let background = &mut self.background;
        for_each_leaf(&mut tab.root, &mut |_, session| {
            background.extend(session.take());
        });
        if index < self.active_tab || self.active_tab >= self.tabs.len() {
            self.active_tab = self.active_tab.saturating_sub(1);
        }
    }

    /// Puts back a tab as it was before it, or a pane of it, was closed: to its place, in front.
    /// Where its other panes were changed meanwhile, what was closed gets a tab of its own.
    pub fn put_back(&mut self, index: usize, tab: Tab) {
        let of = |tab: &Tab| -> Vec<PaneId> { tab.root.leaves().iter().map(|l| l.0).collect() };
        let panes = of(&tab);
        let rest = |other: &Tab| of(other).iter().any(|pane| panes.contains(pane));
        let missing: Vec<SessionId> = {
            let shown = self.sessions();
            let all = tab.root.sessions().into_iter();
            all.filter(|s| !shown.contains(s)).cloned().collect()
        };
        match self.tabs.iter().position(rest) {
            Some(at) if of(&self.tabs[at]).iter().all(|pane| panes.contains(pane)) => {
                self.tabs[at] = tab;
                self.active_tab = at;
            }
            Some(_) => {
                for session in &missing {
                    let name = (self.tabs.len() + 1).to_string();
                    let pane = self.new_tab(&name);
                    self.assign(pane, session.clone());
                }
            }
            None => {
                let at = index.min(self.tabs.len());
                self.tabs.insert(at, tab);
                self.active_tab = at;
            }
        }
        self.background.retain(|s| !missing.contains(s));
    }

    /// Moves the tab at `from` to the place `to`; the tab in front stays in front.
    pub fn move_tab(&mut self, from: usize, to: usize) {
        if from >= self.tabs.len() || to >= self.tabs.len() || from == to {
            return;
        }
        let tab = self.tabs.remove(from);
        self.tabs.insert(to, tab);
        let front = self.active_tab;
        self.active_tab = match front {
            at if at == from => to,
            at if from < at && at <= to => at - 1,
            at if to <= at && at < from => at + 1,
            at => at,
        };
    }

    /// Grows `pane` by `delta_permille` of its split (negative shrinks), within 10–90 %.
    pub fn resize(&mut self, pane: PaneId, delta_permille: i16) {
        for tab in &mut self.tabs {
            if let Resized::Applied = resize_in(&mut tab.root, pane, i32::from(delta_permille)) {
                return;
            }
        }
    }

    /// Moves the split of `handle` (in the active tab) so its first child ends at `col` (side by
    /// side) or `row` (stacked), within 10–90 % (session-3 F-6).
    pub fn drag_split(&mut self, handle: &SplitHandle, col: u16, row: u16) {
        let Some(tab) = self.tabs.get_mut(self.active_tab) else {
            return;
        };
        let mut node = &mut tab.root;
        for &second in &handle.path {
            let PaneNode::Split {
                first,
                second: other,
                ..
            } = node
            else {
                return;
            };
            node = if second { other } else { first };
        }
        let PaneNode::Split { ratio_permille, .. } = node else {
            return;
        };
        let (start, at, total) = match handle.dir {
            SplitDir::SideBySide => (handle.area.x, col, handle.area.width),
            SplitDir::Stacked => (handle.area.y, row, handle.area.height),
        };
        if total == 0 {
            return;
        }
        let wanted = u32::from(at.saturating_sub(start)) + 1;
        let total = u32::from(total);
        *ratio_permille =
            clamp_ratio(i32::try_from((wanted * 1000).div_ceil(total)).unwrap_or(i32::MAX));
    }

    /// Opens a new tab with one empty pane and makes it active.
    pub fn new_tab(&mut self, name: &str) -> PaneId {
        let pane = self.fresh_pane();
        self.tabs.push(Tab {
            name: name.to_owned(),
            title: None,
            root: PaneNode::Leaf {
                pane,
                session: None,
            },
            focus: pane,
        });
        self.active_tab = self.tabs.len() - 1;
        pane
    }

    /// Whether a pane shows the session, or its pane was closed while it went on.
    pub fn has(&self, session: &SessionId) -> bool {
        self.is_background(session)
            || self
                .tabs
                .iter()
                .any(|tab| tab.root.pane_of(session).is_some())
    }

    /// Whether `session` runs on without a pane because its pane was closed.
    pub fn is_background(&self, session: &SessionId) -> bool {
        self.background.contains(session)
    }

    pub fn assign(&mut self, pane: PaneId, session: SessionId) {
        self.background.retain(|s| *s != session);
        let mut session = Some(session);
        for tab in &mut self.tabs {
            for_each_leaf(&mut tab.root, &mut |id, slot| {
                if id == pane {
                    *slot = session.take();
                }
            });
        }
    }

    /// The sessions in the panes, tab by tab.
    pub fn sessions(&self) -> Vec<SessionId> {
        let shown = self.tabs.iter().flat_map(|tab| tab.root.sessions());
        shown.cloned().collect()
    }

    /// Empties every pane whose session is not in `alive` (D-5).
    pub fn clear_sessions_not_in(&mut self, alive: &[SessionId]) {
        self.background.retain(|s| alive.contains(s));
        for tab in &mut self.tabs {
            for_each_leaf(&mut tab.root, &mut |_, slot| {
                if slot.as_ref().is_some_and(|s| !alive.contains(s)) {
                    *slot = None;
                }
            });
        }
    }

    /// Takes away the tabs in which no pane has a session. The tab in front stays in front, or
    /// the one before it comes there.
    pub fn drop_empty_tabs(&mut self) {
        for index in (0..self.tabs.len()).rev() {
            if self.tabs[index].root.sessions().is_empty() {
                self.close_tab(index);
            }
        }
    }

    /// Moves the active tab's focus to the nearest pane in `direction`, if any.
    pub fn move_focus(&mut self, direction: Direction, area: Rect) {
        let Some(tab) = self.tabs.get_mut(self.active_tab) else {
            return;
        };
        let rects = pane_rects(tab, area);
        let Some(&(_, cur)) = rects.iter().find(|(id, _)| *id == tab.focus) else {
            return;
        };
        let best = rects
            .iter()
            .filter(|(id, _)| *id != tab.focus)
            .filter_map(|(id, r)| {
                let (distance, shared) = match direction {
                    Direction::Right if r.x >= cur.x + cur.width => (
                        r.x - (cur.x + cur.width),
                        overlap(cur.y, cur.height, r.y, r.height),
                    ),
                    Direction::Left if r.x + r.width <= cur.x => (
                        cur.x - (r.x + r.width),
                        overlap(cur.y, cur.height, r.y, r.height),
                    ),
                    Direction::Down if r.y >= cur.y + cur.height => (
                        r.y - (cur.y + cur.height),
                        overlap(cur.x, cur.width, r.x, r.width),
                    ),
                    Direction::Up if r.y + r.height <= cur.y => (
                        cur.y - (r.y + r.height),
                        overlap(cur.x, cur.width, r.x, r.width),
                    ),
                    _ => return None,
                };
                (shared > 0).then_some((distance, std::cmp::Reverse(shared), *id))
            })
            .min_by_key(|(distance, shared, _)| (*distance, *shared));
        if let Some((_, _, id)) = best {
            tab.focus = id;
        }
    }
}

/// A split found under the mouse: its place in the tab's tree and the area it divides.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SplitHandle {
    /// `false` = first child, `true` = second child, from the root down to the split.
    path: Vec<bool>,
    dir: SplitDir,
    area: Rect,
    /// The first child's last column (side by side) or row (stacked) when it was found.
    first_end: u16,
}

impl SplitHandle {
    pub fn dir(&self) -> SplitDir {
        self.dir
    }

    /// The first child's last column or row when the border was found; a grab one cell
    /// further (the second child's edge) is offset by one so the border follows the mouse.
    pub fn first_end(&self) -> u16 {
        self.first_end
    }
}

fn child_areas(dir: SplitDir, ratio_permille: u16, area: Rect) -> (Rect, Rect) {
    match dir {
        SplitDir::SideBySide => {
            let w = share(area.width, ratio_permille);
            (
                Rect { width: w, ..area },
                Rect {
                    x: area.x + w,
                    width: area.width - w,
                    ..area
                },
            )
        }
        SplitDir::Stacked => {
            let h = share(area.height, ratio_permille);
            (
                Rect { height: h, ..area },
                Rect {
                    y: area.y + h,
                    height: area.height - h,
                    ..area
                },
            )
        }
    }
}

fn find_border(
    node: &PaneNode,
    area: Rect,
    col: u16,
    row: u16,
    path: &mut Vec<bool>,
) -> Option<SplitHandle> {
    let PaneNode::Split {
        dir,
        ratio_permille,
        first,
        second,
    } = node
    else {
        return None;
    };
    let (a, b) = child_areas(*dir, *ratio_permille, area);
    for (child, child_area, side) in [(first, a, false), (second, b, true)] {
        path.push(side);
        if let Some(found) = find_border(child, child_area, col, row, path) {
            return Some(found);
        }
        path.pop();
    }
    let inside =
        col >= area.x && col < area.x + area.width && row >= area.y && row < area.y + area.height;
    // Each pane draws its own border, so the line between two panes is two cells wide.
    let on_border = match dir {
        SplitDir::SideBySide => col + 1 == b.x || col == b.x,
        SplitDir::Stacked => row + 1 == b.y || row == b.y,
    };
    let first_end = match dir {
        SplitDir::SideBySide => b.x.saturating_sub(1),
        SplitDir::Stacked => b.y.saturating_sub(1),
    };
    (inside && on_border).then(|| SplitHandle {
        path: path.clone(),
        dir: *dir,
        area,
        first_end,
    })
}

/// The split whose border lies under (`col`, `row`) when `tab` fills `area`; the deepest wins.
pub fn split_border_at(tab: &Tab, area: Rect, col: u16, row: u16) -> Option<SplitHandle> {
    find_border(&tab.root, area, col, row, &mut Vec::new())
}

/// Where each pane of `tab` sits inside `area`, in tree order.
pub fn pane_rects(tab: &Tab, area: Rect) -> Vec<(PaneId, Rect)> {
    let mut out = Vec::new();
    collect_rects(&tab.root, area, &mut out);
    out
}

/// The key a workspace is stored under: absolute, `/`-separated, no trailing separator,
/// lowercase on Windows where paths are case-insensitive (Review Focus 3).
pub fn workspace_key(path: &Path) -> String {
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let text = absolute.to_string_lossy().replace('\\', "/");
    let trimmed = text.trim_end_matches('/');
    let key = if trimmed.is_empty() { "/" } else { trimmed };
    if cfg!(windows) {
        key.to_lowercase()
    } else {
        key.to_owned()
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use super::*;

    const AREA: Rect = Rect {
        x: 0,
        y: 0,
        width: 100,
        height: 40,
    };

    fn sid(c: char) -> SessionId {
        SessionId::parse(&format!("ses_{}", c.to_string().repeat(32))).unwrap()
    }

    fn leaves(node: &PaneNode) -> Vec<(PaneId, Option<SessionId>)> {
        match node {
            PaneNode::Leaf { pane, session } => vec![(*pane, session.clone())],
            PaneNode::Split { first, second, .. } => [leaves(first), leaves(second)].concat(),
        }
    }

    #[test]
    fn split_creates_pane_with_half_ratio() {
        let mut layout = Layout::new(Some(sid('a')));
        let first = layout.active().unwrap().focus;
        let new = layout.split(first, SplitDir::SideBySide).unwrap();
        let tab = layout.active().unwrap();
        assert_eq!(tab.focus, new);
        match &tab.root {
            PaneNode::Split {
                dir,
                ratio_permille,
                ..
            } => assert_eq!((*dir, *ratio_permille), (SplitDir::SideBySide, 500)),
            other => panic!("{other:?}"),
        }
        assert_eq!(
            leaves(&tab.root),
            vec![(first, Some(sid('a'))), (new, None)]
        );
    }

    #[test]
    fn resize_is_clamped_between_10_and_90_percent() {
        let mut layout = Layout::new(None);
        let first = layout.active().unwrap().focus;
        let second = layout.split(first, SplitDir::Stacked).unwrap();
        layout.resize(first, 1000);
        let ratio = |l: &Layout| match &l.active().unwrap().root {
            PaneNode::Split { ratio_permille, .. } => *ratio_permille,
            _ => 0,
        };
        assert_eq!(ratio(&layout), MAX_RATIO);
        layout.resize(second, 50);
        assert_eq!(ratio(&layout), MAX_RATIO - 50);
        layout.resize(first, -2000);
        assert_eq!(ratio(&layout), MIN_RATIO);
    }

    #[test]
    fn closing_a_pane_gives_its_space_to_the_sibling() {
        let mut layout = Layout::new(Some(sid('a')));
        let first = layout.active().unwrap().focus;
        let second = layout.split(first, SplitDir::SideBySide).unwrap();
        layout.close(second);
        let tab = layout.active().unwrap();
        assert_eq!(
            tab.root,
            PaneNode::Leaf {
                pane: first,
                session: Some(sid('a'))
            }
        );
        assert_eq!(tab.focus, first);
    }

    #[test]
    fn close_last_pane_in_tab_removes_tab() {
        let mut layout = Layout::new(None);
        let only = layout.active().unwrap().focus;
        let second_tab_pane = layout.new_tab("2");
        assert_eq!((layout.tabs.len(), layout.active_tab), (2, 1));
        layout.close(second_tab_pane);
        assert_eq!((layout.tabs.len(), layout.active_tab), (1, 0));
        assert_eq!(layout.active().unwrap().focus, only);
    }

    #[test]
    fn a_closed_pane_s_session_is_put_in_the_background_until_it_is_shown_again() {
        let mut layout = Layout::new(Some(sid('a')));
        let first = layout.active().unwrap().focus;
        let second = layout.split(first, SplitDir::SideBySide).unwrap();
        layout.assign(second, sid('b'));
        assert!(!layout.is_background(&sid('b')));
        layout.close(second);
        assert!(layout.is_background(&sid('b')));
        layout.close_tab(0);
        assert!(layout.is_background(&sid('a')));
        let pane = layout.new_tab("1");
        layout.assign(pane, sid('b'));
        assert!(!layout.is_background(&sid('b')));
        layout.clear_sessions_not_in(&[sid('b')]);
        assert!(!layout.is_background(&sid('a')), "it has ended");
        // A layout stored by an earlier version has no such list.
        let old = serde_json::to_string(&Layout::new(None)).unwrap();
        assert!(!old.contains("background"));
        assert_eq!(
            serde_json::from_str::<Layout>(&old).unwrap(),
            Layout::new(None)
        );
    }

    #[test]
    fn clear_sessions_not_in_keeps_panes_empty() {
        let mut layout = Layout::new(Some(sid('a')));
        let first = layout.active().unwrap().focus;
        let second = layout.split(first, SplitDir::Stacked).unwrap();
        layout.assign(second, sid('b'));
        layout.clear_sessions_not_in(&[sid('b')]);
        assert_eq!(
            leaves(&layout.active().unwrap().root),
            vec![(first, None), (second, Some(sid('b')))]
        );
    }

    #[test]
    fn a_layout_saved_before_titles_existed_still_opens() {
        let old = r#"{"tabs":[{"name":"1","root":{"Leaf":{"pane":0,"session":null}},"focus":0}],"active_tab":0,"next_pane":1}"#;
        let layout: Layout = serde_json::from_str(old).unwrap();
        assert_eq!(layout, Layout::new(None));
        assert_eq!(
            serde_json::to_string(&layout).unwrap(),
            old,
            "and an older service can read what is written without a title"
        );
    }

    #[test]
    fn a_moved_tab_keeps_the_same_one_in_front() {
        for front in 0..4 {
            for from in 0..5 {
                for to in 0..5 {
                    let mut layout = Layout::new(None);
                    for name in ["2", "3", "4"] {
                        layout.new_tab(name);
                    }
                    layout.active_tab = front;
                    let names = |l: &Layout| -> Vec<String> {
                        l.tabs.iter().map(|t| t.name.clone()).collect()
                    };
                    let (before, shown) = (names(&layout), layout.tabs[front].name.clone());
                    layout.move_tab(from, to);
                    let mut wanted = before.clone();
                    if from < 4 && to < 4 {
                        let moved = wanted.remove(from);
                        wanted.insert(to, moved);
                    }
                    assert_eq!(names(&layout), wanted, "{from} to {to}");
                    assert_eq!(layout.tabs[layout.active_tab].name, shown);
                }
            }
        }
    }

    #[test]
    fn closing_a_tab_keeps_the_right_one_active() {
        let mut layout = Layout::new(Some(sid('a')));
        layout.new_tab("2");
        layout.new_tab("3");
        layout.active_tab = 1;
        layout.close_tab(0);
        assert_eq!((layout.tabs.len(), layout.active_tab), (2, 0));
        assert_eq!(layout.active().unwrap().name, "2");
        layout.close_tab(0);
        layout.close_tab(0);
        assert!(layout.active().is_none());
        layout.close_tab(5);
    }

    #[test]
    fn layout_json_round_trips() {
        let mut layout = Layout::new(Some(sid('a')));
        let first = layout.active().unwrap().focus;
        layout.split(first, SplitDir::Stacked).unwrap();
        layout.new_tab("ikinci sekme");
        let json = serde_json::to_string(&layout).unwrap();
        let back: Layout = serde_json::from_str(&json).unwrap();
        assert_eq!(back, layout);
        // Ids stay unique after a round trip.
        let mut back = back;
        let p = back.active().unwrap().focus;
        let fresh = back.split(p, SplitDir::SideBySide).unwrap();
        assert!(
            back.tabs
                .iter()
                .flat_map(|t| leaves(&t.root))
                .filter(|(id, _)| *id == fresh)
                .count()
                == 1
        );
    }

    #[test]
    fn pane_rects_cover_the_area_without_overlap() {
        let mut layout = Layout::new(None);
        let first = layout.active().unwrap().focus;
        let right = layout.split(first, SplitDir::SideBySide).unwrap();
        let bottom_right = layout.split(right, SplitDir::Stacked).unwrap();
        let rects = pane_rects(layout.active().unwrap(), AREA);
        assert_eq!(
            rects,
            vec![
                (
                    first,
                    Rect {
                        x: 0,
                        y: 0,
                        width: 50,
                        height: 40
                    }
                ),
                (
                    right,
                    Rect {
                        x: 50,
                        y: 0,
                        width: 50,
                        height: 20
                    }
                ),
                (
                    bottom_right,
                    Rect {
                        x: 50,
                        y: 20,
                        width: 50,
                        height: 20
                    }
                ),
            ]
        );
    }

    #[test]
    fn focus_moves_to_the_nearest_pane_in_the_direction() {
        let mut layout = Layout::new(None);
        let left = layout.active().unwrap().focus;
        let right = layout.split(left, SplitDir::SideBySide).unwrap();
        let bottom_right = layout.split(right, SplitDir::Stacked).unwrap();
        layout.move_focus(Direction::Up, AREA);
        assert_eq!(layout.active().unwrap().focus, right);
        layout.move_focus(Direction::Left, AREA);
        assert_eq!(layout.active().unwrap().focus, left);
        layout.move_focus(Direction::Left, AREA);
        assert_eq!(layout.active().unwrap().focus, left);
        layout.move_focus(Direction::Right, AREA);
        assert!([right, bottom_right].contains(&layout.active().unwrap().focus));
    }

    #[cfg(windows)]
    #[test]
    fn wr_ac8_turkish_and_differently_cased_paths_map_to_same_workspace() {
        assert_eq!(
            workspace_key(Path::new(r"C:\Projeler\Ön-Yüz")),
            workspace_key(Path::new(r"c:\projeler\ön-yüz\"))
        );
        assert_eq!(
            workspace_key(Path::new(r"C:\Projeler\Ön-Yüz")),
            "c:/projeler/ön-yüz"
        );
    }

    #[test]
    fn workspace_key_has_no_trailing_separator() {
        let key = workspace_key(Path::new("/tmp/proje/"));
        assert!(!key.ends_with('/'), "{key}");
    }

    #[test]
    fn split_border_is_found_at_its_column() {
        let mut layout = Layout::new(None);
        let first = layout.active().unwrap().focus;
        let right = layout.split(first, SplitDir::SideBySide).unwrap();
        layout.split(right, SplitDir::Stacked).unwrap();
        let tab = layout.active().unwrap();
        // The side-by-side border: the left pane's right edge (49) and the right pane's left edge (50).
        for col in [49, 50] {
            let handle = split_border_at(tab, AREA, col, 10).unwrap();
            assert_eq!(handle.dir(), SplitDir::SideBySide, "col {col}");
        }
        // The stacked border inside the right half: rows 19 and 20.
        assert_eq!(
            split_border_at(tab, AREA, 70, 20).unwrap().dir(),
            SplitDir::Stacked
        );
        assert!(split_border_at(tab, AREA, 20, 10).is_none());
        assert!(
            split_border_at(tab, AREA, 20, 20).is_none(),
            "the left pane has no stacked border"
        );
    }

    #[test]
    fn dragging_a_border_moves_the_split_within_limits() {
        let mut layout = Layout::new(None);
        let first = layout.active().unwrap().focus;
        let right = layout.split(first, SplitDir::SideBySide).unwrap();
        let handle = split_border_at(layout.active().unwrap(), AREA, 49, 5).unwrap();
        layout.drag_split(&handle, 69, 5);
        let rects = pane_rects(layout.active().unwrap(), AREA);
        assert_eq!(
            rects[0].1.width, 70,
            "the left pane now ends at the dragged column"
        );
        assert_eq!(
            rects[1],
            (
                right,
                Rect {
                    x: 70,
                    y: 0,
                    width: 30,
                    height: 40
                }
            )
        );
        layout.drag_split(&handle, 0, 5);
        assert_eq!(ratio(&layout), MIN_RATIO);
        layout.drag_split(&handle, 99, 5);
        assert_eq!(ratio(&layout), MAX_RATIO);
    }

    fn ratio(layout: &Layout) -> u16 {
        match &layout.active().unwrap().root {
            PaneNode::Split { ratio_permille, .. } => *ratio_permille,
            PaneNode::Leaf { .. } => panic!("no split"),
        }
    }

    #[test]
    fn a_closed_tab_or_pane_comes_back_to_its_place() {
        let mut layout = Layout::new(Some(sid('a')));
        let first = layout.active().unwrap().focus;
        let second = layout.split(first, SplitDir::SideBySide).unwrap();
        layout.assign(second, sid('b'));
        let third = layout.new_tab("2");
        layout.assign(third, sid('c'));
        layout.active_tab = 0;
        let before = layout.clone();
        let tab = layout.tabs[0].clone();
        layout.close_tab(0);
        layout.put_back(0, tab.clone());
        assert_eq!(layout, before);
        layout.close(second);
        layout.put_back(0, tab.clone());
        assert_eq!(layout, before);
        // Beside the rest of it something new was opened meanwhile: that stays.
        layout.close(second);
        let new = layout.split(first, SplitDir::Stacked).unwrap();
        layout.assign(new, sid('d'));
        layout.put_back(0, tab);
        let all = [sid('a'), sid('d'), sid('c'), sid('b')];
        assert_eq!(layout.sessions(), all);
        assert_eq!(layout.active_tab, 2);
        assert!(!layout.is_background(&sid('b')));
    }
}
