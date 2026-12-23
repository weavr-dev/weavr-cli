//! The last row: the settings and the account, then what no list on the screen says, and at the
//! right end the sign that a browser is connected (`session-6`).

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::widgets::Paragraph;

use super::app::{App, Notice};
use super::hits::{Target, clip, contains, width};
use super::keys::TuiCommand;
use super::overlay::Key;
use crate::ipc::LinkState;

/// Under this width the settings are only their sign, and the account's name is short.
const ROOMY: u16 = 40;
/// Between the buttons, and before what is said after them.
const GAP: u16 = 3;

/// A piece of the bar, and what a click on it does.
pub type Hint = (Rect, String, Option<Target>);

pub struct StatusBar {
    pub row: Rect,
    /// The settings and the account. A message that needs their place takes it for its moment.
    pub fixed: Vec<Hint>,
    pub left: (Rect, String),
    /// The words of the left part that lead somewhere.
    pub said: Vec<(Rect, Target)>,
    /// The buttons of the search while that is open.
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

/// Between two things the left part says.
const BETWEEN: &str = " · ";

/// Something the left part says, and where a click on it leads.
type Said = (String, Target);

fn joined(parts: &[Said]) -> String {
    let texts: Vec<&str> = parts.iter().map(|(text, _)| text.as_str()).collect();
    texts.join(BETWEEN)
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
        let end = self.sign(area).map_or(row.right(), |(rect, _)| rect.x);
        let free = Rect {
            width: end - row.x,
            ..row
        };
        let window = self.overlay.is_some() || self.help;
        let find = self.find_hints(free.width).filter(|_| !window);
        let finding = find.is_some();
        let right = right_aligned(free, find.unwrap_or_default());
        let told = match &self.notice {
            Some(notice) => Some(self.notice_text(notice)),
            None if window => None,
            None if finding => Some(self.texts.get("tui.find.name")),
            None if self.prefix_armed() => Some(self.texts.get("tui.status.armed")),
            None if self.begun.gone.is_some() => Some(self.gone_text()),
            None => None,
        };
        let mut fixed = self.fixed_buttons(free, self.is_bare(area));
        let after = |fixed: &[Hint]| {
            let last = fixed.last();
            last.map_or(free.x, |(r, ..)| (r.right() + GAP - 1).min(free.right()))
        };
        let short = |text: &String| width(text) + 1 > free.right() - after(&fixed);
        if finding || told.as_ref().is_some_and(short) {
            fixed.clear();
        }
        let from = after(&fixed);
        let end = right.first().map_or(free.right(), |(r, ..)| r.x);
        let room = Rect {
            x: from,
            width: end.saturating_sub(from),
            ..row
        };
        let space = room.width.saturating_sub(1);
        let mut said = Vec::new();
        let text = told.unwrap_or_else(|| {
            let parts = self.situation(self.sidebar_area(area).is_none(), space);
            let mut x = room.x + 1;
            for (text, target) in &parts {
                let left = room.right().saturating_sub(x);
                let rect = Rect::new(x, row.y, width(text).min(left), 1);
                said.push((rect, *target));
                x = x.saturating_add(width(text) + width(BETWEEN));
            }
            said.retain(|(rect, _)| rect.width > 0);
            joined(&parts)
        });
        StatusBar {
            row,
            fixed,
            left: (room, format!(" {}", clip(&text, space))),
            said,
            right,
        }
    }

    /// The settings and the account, always at the same place; before them the list of
    /// everything where nothing above has it.
    fn fixed_buttons(&self, row: Rect, bare: bool) -> Vec<Hint> {
        let whole = row.width >= ROOMY;
        let settings = match whole {
            true => self.labels.settings.clone(),
            false => self.labels.settings.chars().take(1).collect(),
        };
        let team = clip(&self.team_label(), if whole { 24 } else { 12 });
        let mut x = row.x + 1;
        let list = bare.then(|| ("≡".to_owned(), Target::Commands));
        let each = [(settings, Target::Settings), (team, Target::Team)];
        let each = list.into_iter().chain(each);
        let place = |(text, target): (String, Target)| {
            let rect = Rect::new(x, row.y, width(&text), 1);
            x = rect.right() + GAP;
            (rect.right() <= row.right()).then_some((rect, text, Some(target)))
        };
        each.map_while(place).collect()
    }

    /// The button of the search at (`col`, `row`), as the key it stands for.
    pub(super) fn hint_at(&self, area: Rect, (col, row): (u16, u16)) -> Option<Key> {
        if row + 1 != area.bottom() || self.find.is_none() {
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

    fn notice_text(&self, notice: &Notice) -> String {
        match notice {
            Notice::Text(text) => text.clone(),
            Notice::Copied(count) => self
                .texts
                .fmt("tui.copied", &[("count", &count.to_string())]),
        }
    }

    /// What no list on the screen says, in at most `room` columns; with `name` also where one is.
    fn situation(&self, name: bool, room: u16) -> Vec<Said> {
        let texts = &self.texts;
        let mut parts = Vec::new();
        let question = Target::Do(TuiCommand::Question);
        match self.questions.waiting() {
            0 => {}
            1 => parts.push((texts.get("tui.status.question"), question)),
            n => {
                let waiting = [("waiting", &*n.to_string())];
                parts.push((texts.fmt("tui.status.questions", &waiting), question));
            }
        }
        // The first of these is always said, another one where both have room.
        let taken = |parts: &[Said]| match parts {
            [] => 0,
            some => width(&joined(some)) + width(BETWEEN),
        };
        let others = [
            (self.unread_text(), Target::Answers),
            (self.answering_text(), Target::Answering),
        ];
        for (text, target) in others {
            let Some(text) = text else { continue };
            if parts.is_empty() || taken(&parts) + width(&text) <= room {
                parts.push((text, target));
            }
        }
        if self.team.account.is_some()
            && matches!(self.team.link, Some(LinkState::Disconnected { .. }))
        {
            parts.push((texts.get("tui.status.offline"), Target::Team));
        }
        // The least pressing of all: only where nothing else has to go for it.
        let ready = texts.get("tui.updates.status");
        if self.update_ready() && taken(&parts) + width(&ready) <= room {
            parts.push((ready, Target::Updates));
        }
        // A few letters of a name say nothing.
        let left = room.saturating_sub(taken(&parts));
        if name && left >= 8 {
            let name = clip(&self.workspace_name(self.open_workspace()), left);
            parts.insert(0, (name, Target::AllWorkspaces));
        }
        parts
    }

    pub(super) fn render_status(&self, frame: &mut Frame<'_>, area: Rect) {
        let bar = self.status_bar(area);
        let style = self.theme.bar();
        frame.render_widget(Paragraph::new("").style(style), bar.row);
        for (rect, text, _) in bar.fixed {
            let style = style.patch(self.theme.accent());
            frame.render_widget(Paragraph::new(text).style(style), rect);
        }
        let (rect, text) = bar.left;
        frame.render_widget(Paragraph::new(text).style(style), rect);
        // Where one is is no news.
        let news = |t: &Target| *t != Target::AllWorkspaces;
        for (rect, _) in bar.said.iter().filter(|(_, target)| news(target)) {
            let bold = Style::default().add_modifier(Modifier::BOLD);
            frame.buffer_mut().set_style(*rect, bold);
        }
        self.render_find(frame, rect);
        for (rect, text, target) in bar.right {
            let style = match target {
                Some(_) => style.patch(self.theme.accent()),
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
    use super::super::overlay::Page;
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
        let cases: [Case; 8] = [
            ("normal", |_| {}),
            ("questions", |app| {
                let asked = |id| serde_json::json!({"request_id": id, "status": "delivered"});
                let list = serde_json::json!([asked("r1"), asked("r2")]);
                app.questions
                    .update(&questions_in(&list), std::time::Instant::now());
            }),
            ("answers", |app| {
                let ended = |id| serde_json::json!({"request_id": id, "status": "answered", "unread": true});
                app.questions_asked(&serde_json::json!([ended("r1"), ended("r2")]));
            }),
            ("notice", |app| {
                app.notice = Some(Notice::Text("çok uzun bir haber ".repeat(9)));
            }),
            ("armed", |app| drop(app.on_keys(b"\x02", whole(80)))),
            ("unknown", |app| drop(app.on_keys(b"\x02y", whole(80)))),
            ("window", |app| drop(app.on_keys(b"\x02w", whole(80)))),
            ("find", |app| drop(app.on_keys(b"\x02fapi", whole(80)))),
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
                        let mut end = 0;
                        let drawn = rows(&app, (cols, 24)).pop().unwrap();
                        let left = (*left, text.clone(), None);
                        for (rect, text, _) in bar.fixed.iter().chain([&left]).chain(&bar.right) {
                            assert!(rect.x >= end, "{at}: {text}");
                            assert!(rect.width >= width(text), "{at}: {text}");
                            end = rect.right();
                            let from: String = drawn.chars().skip(rect.x.into()).collect();
                            assert!(from.starts_with(text.as_str()), "{at}: {text}: {drawn}");
                        }
                        assert!(end <= cols, "{at}");
                    }
                }
            }
        }
    }

    /// Presses the left button on `text` in the bar.
    fn press(app: &mut App, cols: u16, text: &str) -> Vec<Effect> {
        let bar = rows(app, (cols, 24)).pop().unwrap();
        let at = bar.find(text).unwrap_or_else(|| panic!("no {text}: {bar}"));
        let col = bar[..at].chars().count() + 1;
        app.on_keys(format!("\x1b[<0;{};24M", col + 1).as_bytes(), whole(cols))
    }

    #[test]
    fn what_the_bar_announces_is_opened_where_it_stands() {
        for cols in [120, 80, 58] {
            let mut app = app("en", "shop-api");
            let list = serde_json::json!([{"request_id": "r1", "status": "delivered"}]);
            app.questions
                .update(&questions_in(&list), std::time::Instant::now());
            app.questions.put_aside("r1", std::time::Instant::now());
            press(&mut app, cols, "1 question waits");
            let page = app.page().map(|p| p.0);
            assert_eq!(page, Some(super::super::overlay::Page::Question), "{cols}");

            let mut app = self::app("en", "shop-api");
            app.team.account = Some(("deniz".into(), "https://weavr.test".into()));
            app.team.link = Some(LinkState::Disconnected {
                retry_in_secs: 5,
                detail: String::new(),
            });
            press(&mut app, cols, "team offline");
            let page = app.page().map(|p| p.0);
            assert_eq!(page, Some(super::super::overlay::Page::Team), "{cols}");
        }
        // An answer leads to itself and several to their list, also beside a waiting question.
        let ended = |id| {
            let owner = ("deniz", "api");
            serde_json::json!({"request_id": id, "owner": owner.0, "alias": owner.1,
                "status": "answered", "answer": "8080", "unread": true})
        };
        for (cols, ids, asked, said, leads) in [
            (58, &["r1"][..], false, "1 answer to read", Page::Answer),
            (120, &["r1"][..], true, "1 answer to read", Page::Answer),
            (
                80,
                &["r1", "r2"][..],
                false,
                "2 answers to read",
                Page::Asked,
            ),
        ] {
            let mut app = app("en", "shop-api");
            if asked {
                let list = serde_json::json!([{"request_id": "q1", "status": "delivered"}]);
                app.questions
                    .update(&questions_in(&list), std::time::Instant::now());
                app.questions.put_aside("q1", std::time::Instant::now());
            }
            let list: Vec<_> = ids.iter().map(ended).collect();
            app.questions_asked(&serde_json::json!(list));
            press(&mut app, cols, said);
            assert_eq!(app.page().map(|p| p.0), Some(leads), "{cols} {said}");
        }
        // What leads nowhere stays quiet, and so does the room behind the words.
        let mut app = app("en", "shop-api");
        press(&mut app, 80, "    ");
        assert!(app.overlay.is_none());
    }

    #[test]
    fn without_a_left_column_the_bar_says_where_one_is() {
        let bar = |app: &App, cols| rows(app, (cols, 24)).pop().unwrap();
        let mut app = app("en", "shop-api");
        assert!(bar(&app, 58).trim_end().ends_with("   shop-api"));
        assert!(!bar(&app, 80).contains("shop-api"), "the column says it");
        app.settings.no_column = true;
        assert!(bar(&app, 80).contains("   shop-api "));
        let long = bar(&self::app("en", "an-unusually-long-project-name"), 58);
        assert!(
            long.contains("   an-unusually") && long.contains('…'),
            "{long}"
        );
        press(&mut app, 80, "shop-api");
        let open = app.overlay.as_ref().map(|o| o.title().to_owned());
        assert_eq!(open.as_deref(), Some("Workspaces"));
    }

    #[test]
    fn after_the_prefix_the_bar_is_whole_in_a_narrow_window() {
        for language in ["en", "tr"] {
            let mut app = app(language, "shop-api");
            app.on_keys(b"\x02", whole(58));
            let bar = rows(&app, (58, 24)).pop().unwrap();
            assert!(!bar.contains('…'), "{bar}");
        }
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
        assert!(bar(&app).contains("   team offline, trying again"));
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
            ("\x02y", "y does nothing here."),
            ("\x02ş", "ş does nothing here."),
            ("\x02\x19", "Ctrl+Y does nothing here."),
            ("\x02\x1b[15~", "That key does nothing here."),
        ] {
            assert!(app.on_keys(keys.as_bytes(), whole(80)).is_empty(), "{said}");
            let bar = rows(&app, (120, 24)).pop().unwrap();
            assert!(bar.contains(said), "{bar}");
        }
        app.on_keys(b"x", whole(80));
        assert!(app.notice.is_none(), "until the next key");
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
