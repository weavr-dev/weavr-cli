//! The status bar: on the left what matters now, on the right what can be pressed. The right
//! part is laid out first and the left part gets what is over, so the two never overlap.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Modifier;
use ratatui::widgets::Paragraph;

use super::app::{App, Notice};
use super::hits::{Labels, Target, clip, contains, width};
use super::overlay::{HINT_GAP, Key, hint_key};
use crate::ipc::LinkState;

/// From this width on the bar names the workspace and spreads its hints.
const ROOMY: u16 = 100;
/// Columns the left part keeps before the hints give way.
const LEFT_LEAST: u16 = 14;

/// A piece of the bar's right part, and what a click on it does.
pub type Hint = (Rect, String, Option<Target>);

pub struct StatusBar {
    pub row: Rect,
    pub left: (Rect, String),
    pub right: Vec<Hint>,
}

/// `parts` side by side, ending where `row` does.
fn right_aligned(row: Rect, parts: Vec<(String, Option<Target>)>) -> Vec<Hint> {
    let total: u16 = parts.iter().map(|(text, _)| width(text)).sum();
    let mut x = (row.x + row.width).saturating_sub(total);
    let place = |(text, target): (String, Option<Target>)| {
        let rect = Rect::new(x, row.y, width(&text), 1);
        x += rect.width;
        (rect, text, target)
    };
    parts.into_iter().map(place).collect()
}

fn total(parts: &[(String, Option<Target>)]) -> u16 {
    parts.iter().map(|(text, _)| width(text)).sum()
}

/// What can be pressed when nothing special goes on, in the last row of `area`; `f1` says
/// whether F1 opens the command list now.
pub fn hints(area: Rect, labels: &Labels, f1: bool) -> Vec<Hint> {
    let row = last_row(area);
    let list = |key: &'static str| (key, &labels.commands, Target::Commands);
    let keys = ("?", &labels.help, Target::Help);
    let leave = ("d", &labels.quit, Target::Quit);
    let words = |then: &str, gap: &str, end: &str| {
        let mut parts = Vec::new();
        let mut put = |lead: &str, (key, label, target): (&str, &String, Target)| {
            parts.push((format!("{lead}{key} "), None));
            parts.push((label.clone(), Some(target)));
        };
        if f1 {
            put("", list("F1"));
            put(&format!("  {then}{gap}"), keys);
        } else {
            put(&format!("{then}{gap}"), list("Space"));
            put(gap, keys);
        }
        put(gap, leave);
        parts.push((end.to_owned(), None));
        parts.retain(|(text, _)| !text.is_empty());
        parts
    };
    let buttons = |of: &[(&str, &String, Target)]| {
        let each = of.iter().flat_map(|(_, label, target)| {
            [(" ".to_owned(), None), ((*label).clone(), Some(*target))]
        });
        each.collect::<Vec<_>>()
    };
    if area.width < super::tree::COLUMN_FROM {
        let (key, label, target) = list(if f1 { "F1" } else { "Ctrl+B Space" });
        let long = vec![(format!("{key} "), None), (label.clone(), Some(target))];
        let short = vec![(label.clone(), Some(target))];
        let mut either = [long, short].into_iter();
        let fits = |parts: &Vec<_>| total(parts) + LEFT_LEAST <= row.width;
        return right_aligned(row, either.find(fits).unwrap_or_default());
    }
    let choices = [
        words(&labels.then, "  ", " "),
        words(&labels.then_short, " ", ""),
        buttons(&[list(""), keys, leave]),
        buttons(&[keys, leave]),
    ];
    let first = usize::from(area.width < ROOMY);
    let fits = |parts: &Vec<_>| total(parts) + LEFT_LEAST <= row.width;
    let chosen = choices.into_iter().skip(first).find(fits);
    right_aligned(row, chosen.unwrap_or_default())
}

/// What can be pressed after the prefix.
fn armed_hints(row: Rect, labels: &Labels, cancel: &str) -> Vec<Hint> {
    let text = |t: String| (t, None);
    let mut parts = vec![
        text("Space ".to_owned()),
        (labels.commands.clone(), Some(Target::Commands)),
        text("  ? ".to_owned()),
        (labels.help.clone(), Some(Target::Help)),
        text(format!("  {cancel} ")),
    ];
    if total(&parts) + LEFT_LEAST > row.width {
        parts.clear();
    }
    right_aligned(row, parts)
}

fn last_row(area: Rect) -> Rect {
    Rect {
        y: area.y + area.height.saturating_sub(1),
        height: 1,
        ..area
    }
}

impl App {
    pub fn status_bar(&self, area: Rect) -> StatusBar {
        let row = last_row(area);
        let texts = &self.texts;
        let said = |key: &str| {
            let text = texts.get(key);
            let mut parts = Vec::new();
            for hint in text.split(HINT_GAP) {
                if !parts.is_empty() {
                    parts.push((HINT_GAP.to_owned(), None));
                }
                parts.push((hint.to_owned(), hint_key(hint).map(Target::Press)));
            }
            parts.push((" ".to_owned(), None));
            if total(&parts) + LEFT_LEAST > row.width {
                parts.clear();
            }
            right_aligned(row, parts)
        };
        let window = self.window_name(area.width >= ROOMY);
        let find = self.find_hints(row.width).filter(|_| window.is_none());
        let finding = find.is_some();
        let right = match &window {
            None if finding => right_aligned(row, find.unwrap_or_default()),
            Some((_, keys)) => said(keys),
            None if self.prefix_armed() => {
                armed_hints(row, &self.labels, &texts.get("tui.keys.armed"))
            }
            None => hints(area, &self.labels, self.f1_is_ours()),
        };
        let end = right.first().map_or(row.x + row.width, |(r, ..)| r.x - 1);
        let room = Rect {
            width: end.saturating_sub(row.x),
            ..row
        };
        let space = room.width.saturating_sub(1);
        let text = match (&self.notice, window) {
            (Some(notice), Some(_)) => self.notice_text(notice),
            (None, Some((title, _))) if !title.is_empty() => title,
            (None, None) if finding => texts.get("tui.find.name"),
            _ if self.prefix_armed() => texts.get("tui.status.armed"),
            (Some(notice), None) => self.notice_text(notice),
            _ => self.situation(area.width >= ROOMY, space),
        };
        StatusBar {
            row,
            left: (room, format!(" {}", clip(&text, space))),
            right,
        }
    }

    /// The hint of the open window at (`col`, `row`), as the key it stands for.
    pub(super) fn hint_at(&self, area: Rect, (col, row): (u16, u16)) -> Option<Key> {
        if row + 1 != area.bottom() || (self.overlay.is_none() && !self.help && self.find.is_none())
        {
            return None;
        }
        let right = self.status_bar(area).right;
        right
            .into_iter()
            .find_map(|(rect, _, target)| match target {
                Some(Target::Press(key)) if contains(rect, col, row) => Some(key),
                _ => None,
            })
    }

    /// The open window's title, and the catalog key of what its keys do.
    fn window_name(&self, wide: bool) -> Option<(String, &'static str)> {
        if self.help {
            return Some((self.texts.get("tui.help_title"), "tui.keys.help"));
        }
        let open = self.overlay.as_ref()?;
        let keys = match open.keys() {
            "tui.keys.commands" if !wide => "tui.keys.panel",
            keys => keys,
        };
        Some((open.title().to_owned(), keys))
    }

    fn notice_text(&self, notice: &Notice) -> String {
        match notice {
            Notice::Text(text) => text.clone(),
            Notice::Copied(count) => self
                .texts
                .fmt("tui.copied", &[("count", &count.to_string())]),
        }
    }

    /// How things are, in at most `room` columns; the workspace's name gives way first.
    fn situation(&self, name: bool, room: u16) -> String {
        let texts = &self.texts;
        let open = self.open_workspace();
        let running = self.workspace_running(open).to_string();
        let mut parts = vec![texts.fmt("tui.status.running", &[("running", &running)])];
        match self.questions.waiting() {
            0 => {}
            1 => parts.push(texts.get("tui.status.question")),
            n => {
                let waiting = n.to_string();
                parts.push(texts.fmt("tui.status.questions", &[("waiting", &waiting)]));
            }
        }
        let wanting = self.wanting_text();
        let both = |w: &String| width(&parts.join(" · ")) + 3 + width(w) <= room;
        if self.questions.waiting() == 0 || wanting.as_ref().is_some_and(both) {
            parts.extend(wanting);
        }
        if self.team.account.is_some()
            && matches!(self.team.link, Some(LinkState::Disconnected { .. }))
        {
            parts.push(texts.get("tui.status.offline"));
        }
        // The least pressing of all: only where nothing else has to go for it.
        let ready = texts.get("tui.updates.status");
        let taken = width(&parts.join(" · ")) + 3 + width(&ready);
        if self.update_ready() && taken <= room {
            parts.push(ready);
        }
        // What waits says more than how many run.
        if parts.len() > 1 && width(&parts.join(" · ")) > room {
            parts.remove(0);
        }
        let rest = parts.join(" · ");
        let left = room.saturating_sub(width(&rest) + 3);
        // A few letters of it say nothing, and the hints stand close by.
        if !name || left < 8 {
            return rest;
        }
        format!("{} · {rest}", clip(&self.workspace_name(open), left))
    }

    pub(super) fn render_status(&self, frame: &mut Frame<'_>, area: Rect) {
        let bar = self.status_bar(area);
        let style = self.theme.bar();
        frame.render_widget(Paragraph::new("").style(style), bar.row);
        let (rect, text) = bar.left;
        frame.render_widget(Paragraph::new(text).style(style), rect);
        self.render_find(frame, rect);
        for (rect, text, target) in bar.right {
            let style = match target {
                Some(_) => style.add_modifier(Modifier::BOLD),
                None => style,
            };
            frame.render_widget(Paragraph::new(text).style(style), rect);
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use weavr_types::{Layout, PaneId, SessionId, SplitDir};

    use super::super::app::Effect;
    use super::super::view;
    use super::super::watching::questions_in;
    use super::*;
    use crate::messages::Messages;

    fn sid(c: char) -> SessionId {
        SessionId::parse(&format!("ses_{}", c.to_string().repeat(32))).unwrap()
    }

    /// One terminal in a workspace whose path has 90 characters, `last` being its folder.
    fn app(language: &str, last: &str) -> App {
        let path = format!("C:/{}/{last}", "x".repeat(86 - last.chars().count()));
        assert_eq!(path.chars().count(), 90);
        let mut app = App::new(path.into(), Layout::new(Some(sid('a'))), Vec::new());
        app.speak(Messages::for_language(language));
        app.add_session(sid('a'), "api".into(), 70, 20);
        app
    }

    fn rows(app: &App, (cols, rows): (u16, u16)) -> Vec<String> {
        let mut terminal = Terminal::new(TestBackend::new(cols, rows)).unwrap();
        terminal.draw(|f| view::render(app, f)).unwrap();
        let cells = terminal.backend().buffer().content().to_vec();
        let row = |r: &[ratatui::buffer::Cell]| r.iter().map(|c| c.symbol()).collect();
        cells.chunks(usize::from(cols)).map(row).collect()
    }

    fn whole(cols: u16) -> Rect {
        Rect::new(0, 0, cols, 24)
    }

    #[test]
    fn the_two_parts_of_the_status_bar_never_overlap() {
        type Case = (&'static str, fn(&mut App));
        let cases: [Case; 6] = [
            ("normal", |_| {}),
            ("questions", |app| {
                let asked = |id| serde_json::json!({"request_id": id, "status": "delivered"});
                let list = serde_json::json!([asked("r1"), asked("r2")]);
                app.questions
                    .update(&questions_in(&list), std::time::Instant::now());
            }),
            ("notice", |app| {
                app.notice = Some(Notice::Text("çok uzun bir haber ".repeat(9)));
            }),
            ("armed", |app| drop(app.on_keys(b"\x02", whole(80)))),
            ("unknown", |app| drop(app.on_keys(b"\x02y", whole(80)))),
            ("window", |app| drop(app.on_keys(b"\x02w", whole(80)))),
        ];
        let long = "ö".repeat(80);
        for language in ["en", "tr"] {
            for last in ["shop-api", long.as_str()] {
                for cols in [80, 120] {
                    for (case, set) in &cases {
                        let mut app = app(language, last);
                        set(&mut app);
                        let bar = app.status_bar(whole(cols));
                        let at = format!("{language} {cols} {case}");
                        let (left, text) = &bar.left;
                        assert!(width(text) <= left.width, "{at}: {text}");
                        let mut end = left.x + left.width;
                        assert!(!bar.right.is_empty(), "{at}");
                        for (rect, text, _) in &bar.right {
                            assert!(rect.x >= end, "{at}: {text}");
                            assert_eq!(rect.width, width(text), "{at}: {text}");
                            end = rect.x + rect.width;
                        }
                        assert!(end <= cols, "{at}");
                        let hints: String = bar.right.iter().map(|(_, t, _)| t.as_str()).collect();
                        let drawn = rows(&app, (cols, 24)).pop().unwrap();
                        assert!(drawn.ends_with(&hints), "{at}: {drawn}");
                        assert!(drawn.starts_with(text.as_str()), "{at}: {drawn}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_long_name_leaves_the_number_of_running_terminals_in_sight() {
        let app = app("en", &"ö".repeat(80));
        let bar = rows(&app, (120, 24)).pop().unwrap();
        assert!(bar.contains("… · 1 running"), "{bar}");
        let bar = rows(&app, (80, 24)).pop().unwrap();
        assert!(bar.starts_with(" 1 running"), "no name: {bar}");
    }

    #[test]
    fn a_team_that_cannot_be_reached_is_said() {
        let mut app = app("en", "shop-api");
        app.team.link = Some(LinkState::Disconnected {
            retry_in_secs: 5,
            detail: String::new(),
        });
        let bar = |app: &App| rows(app, (120, 24)).pop().unwrap();
        assert!(!bar(&app).contains("offline"), "nobody is logged in");
        app.team.account = Some(("deniz".into(), "https://weavr.test".into()));
        assert!(bar(&app).contains("1 running · team offline, trying again"));
    }

    #[test]
    fn escape_cancels_the_prefix_and_the_next_key_reaches_the_program() {
        let mut app = app("en", "shop-api");
        assert!(app.on_keys(b"\x02", whole(80)).is_empty());
        assert!(app.on_keys(b"\x1b", whole(80)).is_empty());
        assert!(app.escape_due().is_some(), "it is told apart from an arrow");
        assert!(app.on_idle(whole(80)).is_empty());
        assert!(!app.prefix_armed());
        let typed = Effect::Input {
            session: sid('a'),
            bytes: b"d".to_vec(),
        };
        assert_eq!(app.on_keys(b"d", whole(80)), [typed]);
    }

    #[test]
    fn an_arrow_after_the_prefix_moves_also_in_two_reads() {
        for reads in [&[&b"\x02\x1b[C"[..]][..], &[b"\x02\x1b", b"[C"]] {
            let mut app = app("en", "shop-api");
            let left = app.focused_pane().unwrap();
            let right = app.layout.split(left, SplitDir::SideBySide).unwrap();
            app.focus(left);
            for read in reads {
                app.on_keys(read, whole(80));
            }
            assert_eq!(app.focused_pane(), Some(right));
            assert!(app.escape_due().is_none());
        }
    }

    #[test]
    fn a_key_that_does_nothing_says_so() {
        let mut app = app("en", "shop-api");
        for (keys, said) in [
            ("\x02y", "Ctrl+B y does nothing."),
            ("\x02ş", "Ctrl+B ş does nothing."),
            ("\x02\x19", "Ctrl+B Ctrl+Y does nothing."),
            ("\x02\x1b[15~", "That key does nothing after Ctrl+B."),
        ] {
            assert!(app.on_keys(keys.as_bytes(), whole(80)).is_empty(), "{said}");
            let bar = rows(&app, (120, 24)).pop().unwrap();
            assert!(bar.contains(said), "{bar}");
        }
        app.on_keys(b"x", whole(80));
        assert!(app.notice.is_none(), "until the next key");
    }

    #[test]
    fn a_closed_panes_terminal_still_counts() {
        let mut app = app("en", "shop-api");
        let right = app.layout.split(PaneId(0), SplitDir::SideBySide).unwrap();
        app.assign(right, sid('b'), "web".into(), 40, 20);
        app.on_keys(b"\x02x", whole(120));
        let screen = rows(&app, (120, 24));
        assert!(screen[23].contains("· 2 running"), "{}", screen[23]);
        let open = screen.iter().find(|r| r.starts_with('▸')).unwrap();
        let column: String = open.chars().take(28).collect();
        assert!(column.trim_end().ends_with(" 2"), "{column}");
    }

    #[test]
    fn only_the_focused_pane_has_buttons() {
        let mut app = app("en", "shop-api");
        let alias = "n".repeat(25);
        app.add_session(sid('a'), alias.clone(), 40, 20);
        let right = app.layout.split(PaneId(0), SplitDir::SideBySide).unwrap();
        app.assign(right, sid('b'), "web".into(), 40, 20);
        app.focus(right);
        let top = &rows(&app, (80, 24))[1];
        assert!(top.contains(&format!("┌ {alias} ┐")), "{top}");
        assert_eq!(top.matches("[x]").count(), 1, "{top}");
        assert!(!top.contains("[|]") && !top.contains("[-]"), "{top}");
    }
}
