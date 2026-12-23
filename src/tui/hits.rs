//! Where the clickable parts of the interface are (session-3 F-3–F-6). The view draws its
//! buttons at these rectangles and the mouse handler reads them, so the two never disagree.

use ratatui::layout::Rect;
use ratatui::text::Line;
use weavr_types::PaneId;

use super::keys::TuiCommand;
use super::overlay::Key;
use super::questions::CardButton;
use crate::messages::Messages;

/// Button texts, from the message catalog (WR-UI-08).
#[derive(Debug, Clone, Default)]
pub struct Labels {
    pub new_tab: String,
    pub new_workspace: String,
    pub workspaces: String,
    pub all_workspaces: String,
    pub weavr: String,
    pub commands: String,
    pub help: String,
    pub quit: String,
    /// Before the hints of the status bar, and the same in little room.
    pub then: String,
    pub then_short: String,
    pub menu: String,
    pub close: String,
    pub settings: String,
    pub team_shares: String,
    pub agents: String,
}

impl Labels {
    pub fn from_messages(m: &Messages) -> Labels {
        Labels {
            new_tab: m.get("tui.button.new_tab"),
            new_workspace: m.get("tui.button.new_workspace"),
            workspaces: m.get("tui.workspaces"),
            all_workspaces: m.get("tui.all_workspaces"),
            weavr: m.get("tui.button.weavr"),
            commands: m.get("tui.button.commands"),
            help: m.get("tui.button.help"),
            quit: m.get("tui.button.quit"),
            menu: m.get("tui.button.menu"),
            then: m.get("tui.status.then"),
            then_short: m.get("tui.status.then_short"),
            close: m.get("tui.button.close"),
            settings: m.get("tui.button.settings"),
            team_shares: m.get("tui.shares"),
            agents: m.get("tui.agents"),
        }
    }
}

/// What a click lands on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    /// A workspace by its place in the sorted list.
    Workspace(usize),
    AllWorkspaces,
    NewWorkspace,
    Tab(usize),
    /// Tabs left out of the tab row on either side.
    EarlierTab,
    LaterTab,
    NewTab,
    /// The command list.
    Commands,
    Help,
    Quit,
    /// Everything a right click on the pane offers, for a left click.
    PaneMenu(PaneId),
    ClosePane(PaneId),
    /// The team window, and the settings.
    Team,
    Settings,
    /// The heading of what teammates share, and one of them by its place in the list. Both
    /// open the whole list.
    TeamShares,
    TeamShare(usize),
    /// A button of the question card.
    Question(CardButton),
    /// A running terminal by its place in the left column's list, and work an agent left
    /// running in it.
    Terminal(usize),
    Work(usize, usize),
    /// The row that says how many terminals of the open workspace are not shown.
    MoreTerminals,
    /// A hint of an open window that stands for this key.
    Press(Key),
    /// What the status bar says, as the command that leads there.
    Do(TuiCommand),
    /// Weavr's own version, in the settings.
    Updates,
    /// The answers nobody has read.
    Answers,
    /// The accepted question that has no card.
    Answering,
}

/// Columns `text` takes on the screen.
pub fn width(text: &str) -> u16 {
    u16::try_from(Line::from(text).width()).unwrap_or(u16::MAX)
}

/// `text` in at most `limit` columns; what does not fit is replaced by an ellipsis.
pub fn clip(text: &str, limit: u16) -> String {
    if width(text) <= limit {
        return text.to_owned();
    }
    let mut out = String::new();
    for c in text.chars() {
        out.push(c);
        if width(&out) >= limit {
            out.pop();
            break;
        }
    }
    if limit > 0 {
        out.push('…');
    }
    out
}

/// The buttons in the status bar, the last row of `area`, when nothing special goes on.
pub fn status_button_rects(area: Rect, labels: &Labels) -> Vec<(Rect, Target)> {
    buttons_of(super::frame::hints(area, labels, true))
}

pub(super) fn buttons_of(hints: Vec<super::frame::Hint>) -> Vec<(Rect, Target)> {
    let button = |(rect, _, target): super::frame::Hint| Some((rect, target?));
    hints.into_iter().filter_map(button).collect()
}

/// Buttons on the top border of `pane` at `rect`, right-aligned before the corner; none when
/// the pane is too narrow for them and a bit of its title.
pub fn pane_buttons(rect: Rect, pane: PaneId, labels: &Labels) -> Vec<(Rect, Target)> {
    let buttons = [
        (&labels.menu, Target::PaneMenu(pane)),
        (&labels.close, Target::ClosePane(pane)),
    ];
    let total: u16 = buttons.iter().map(|(l, _)| width(l)).sum();
    if total == 0 || rect.width < total + 8 {
        return Vec::new();
    }
    let mut x = rect.x + rect.width - 1 - total;
    buttons
        .into_iter()
        .map(|(label, target)| {
            let w = width(label);
            let r = Rect::new(x, rect.y, w, 1);
            x += w;
            (r, target)
        })
        .collect()
}

/// Widest one tab's text gets in the tab row.
pub(super) const TAB_WIDTH: u16 = 24;

/// The tab row at `row`: tabs from the left, then the new-tab button. When they do not all fit,
/// the active one is among those shown and an arrow stands for the rest on each side.
pub fn tab_bar(row: Rect, tabs: &[String], active: usize, new_tab: &str) -> Vec<(Rect, Target)> {
    let end = row.x + row.width;
    let size = |i: usize| width(&tabs[i]).min(TAB_WIDTH) + 2;
    let button = width(new_tab);
    let total: u16 = (0..tabs.len()).map(|i| size(i) + 1).sum();
    let fits = total + button <= row.width;
    // Room for both arrows when some tabs are left out.
    let room = row.width.saturating_sub(button + if fits { 0 } else { 4 });
    let mut first = 0;
    if !fits {
        while first < active && (first..=active).map(|i| size(i) + 1).sum::<u16>() > room {
            first += 1;
        }
    }
    let mut out = Vec::new();
    let mut x = row.x;
    let mut put = |x: &mut u16, w: u16, target: Target| {
        let w = w.min(end.saturating_sub(*x));
        if w > 0 {
            out.push((Rect::new(*x, row.y, w, 1), target));
        }
        *x = (*x + w + 1).min(end);
    };
    if first > 0 {
        put(&mut x, 1, Target::EarlierTab);
    }
    let limit = x + room;
    let mut next = first;
    while next < tabs.len() && (next == first || x + size(next) <= limit) {
        put(&mut x, size(next), Target::Tab(next));
        next += 1;
    }
    if next < tabs.len() {
        put(&mut x, 1, Target::LaterTab);
    }
    put(&mut x, button, Target::NewTab);
    out
}

pub fn contains(r: Rect, col: u16, row: u16) -> bool {
    col >= r.x && col < r.x + r.width && row >= r.y && row < r.y + r.height
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn long_text_is_cut_to_its_place() {
        assert_eq!(clip("kısa", 4), "kısa");
        assert_eq!(clip("uzun ad", 5), "uzun…");
        assert_eq!(clip("\u{4e2d}\u{6587}\u{4e2d}", 4), "\u{4e2d}…");
        assert_eq!(clip("ab", 0), "");
    }

    #[test]
    fn the_active_tab_stays_in_a_full_tab_row() {
        let tabs: Vec<String> = (1..=20).map(|i| format!("{i} oturum")).collect();
        let row = Rect::new(22, 0, 60, 1);
        for active in [0, 9, 19] {
            let hits = tab_bar(row, &tabs, active, "[+]");
            assert!(hits.iter().any(|(_, t)| *t == Target::Tab(active)));
            assert_eq!(hits.last().unwrap().1, Target::NewTab);
            for pair in hits.windows(2) {
                assert!(pair[0].0.x + pair[0].0.width <= pair[1].0.x);
            }
            let (last, _) = hits.last().unwrap();
            assert!(last.x + last.width <= 82);
            assert_eq!(last.width, 3, "the new-tab button is whole");
        }
        let few = tab_bar(row, &tabs[..2], 0, "[+]");
        let targets: Vec<Target> = few.iter().map(|(_, t)| *t).collect();
        assert_eq!(
            targets,
            vec![Target::Tab(0), Target::Tab(1), Target::NewTab]
        );
    }
}
