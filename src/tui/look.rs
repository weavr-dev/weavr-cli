//! What the screen shows at rest (`session-6`): no keys, nothing said twice, tabs that look like
//! tabs, and one row below with the settings, the account and the sign of a connected browser.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use std::time::Instant;

use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use weavr_types::{Layout, SessionId, SplitDir, Stage, workspace_key};

use super::app::{App, Effect, Notice};
use super::hits::{Target, width};
use super::keys::{MouseButton, MouseEvent, MouseKind};
use super::overlay::Page;
use super::theme::{Colours, Theme};
use super::view;
use super::watch::{Mark, Sample};
use crate::ipc::{LinkState, RemoteConnected, RemoteStatus};
use crate::messages::{LANGUAGES, Messages};

const SIZES: [(u16, u16); 4] = [(60, 20), (80, 24), (120, 30), (160, 40)];
const TINY: [(u16, u16); 3] = [(20, 6), (30, 10), (39, 12)];

fn sid(c: char) -> SessionId {
    SessionId::parse(&format!("ses_{}", c.to_string().repeat(32))).unwrap()
}

/// `api` with a waiting agent in the open tab, `web` with a working one in the next.
fn app(language: &str) -> App {
    let layout = Layout::new(Some(sid('a')));
    let mut app = App::new("C:/code/shop".into(), layout, Vec::new());
    app.speak(Messages::for_language(language));
    app.theme = Theme::named("weavr");
    app.colours = Colours::Full;
    app.add_session(sid('a'), "api".into(), 70, 20);
    let pane = app.layout.new_tab("2");
    app.assign(pane, sid('b'), "web".into(), 70, 20);
    app.layout.active_tab = 0;
    app.set_workspaces(Vec::new());
    app.team.account = Some(("elif".into(), "https://weavr.example.org".into()));
    let key = workspace_key(&app.workspace);
    let agent = |session, alias: &str, stage| Sample {
        session: sid(session).to_string(),
        workspace: key.clone(),
        folder: "C:/code/shop".into(),
        alias: alias.into(),
        agent: "Claude Code".into(),
        stage: Some(stage),
        background: None,
    };
    let seen = vec![
        agent('a', "api", Stage::Idle),
        agent('b', "web", Stage::Working),
    ];
    let _ = app.agents_seen(seen, Instant::now());
    app
}

fn whole(size: (u16, u16)) -> Rect {
    Rect::new(0, 0, size.0, size.1)
}

fn drawn(app: &App, (cols, rows): (u16, u16)) -> Buffer {
    let mut terminal = Terminal::new(TestBackend::new(cols, rows)).unwrap();
    terminal.draw(|f| view::render(app, f)).unwrap();
    terminal.backend().buffer().clone()
}

fn rows(app: &App, size: (u16, u16)) -> Vec<String> {
    let cells = drawn(app, size).content().to_vec();
    let row = |r: &[ratatui::buffer::Cell]| r.iter().map(|c| c.symbol()).collect();
    cells.chunks(usize::from(size.0)).map(row).collect()
}

/// Where `text` stands on the screen.
fn find(app: &App, size: (u16, u16), text: &str) -> Option<(u16, u16)> {
    rows(app, size).iter().enumerate().find_map(|(y, row)| {
        let x = row[..row.find(text)?].chars().count();
        Some((u16::try_from(x).unwrap(), u16::try_from(y).unwrap()))
    })
}

fn click(app: &mut App, size: (u16, u16), text: &str) -> Vec<Effect> {
    let area = Rect::new(0, 0, size.0, size.1);
    app.a_while_later(area);
    let (col, row) = find(app, size, text)
        .unwrap_or_else(|| panic!("no {text}:\n{}", rows(app, size).join("\n")));
    app.on_mouse(press(col + 1, row), area)
}

fn press(col: u16, row: u16) -> MouseEvent {
    MouseEvent {
        kind: MouseKind::Press(MouseButton::Left),
        col,
        row,
        mods: 0,
    }
}

fn with_browser(app: &mut App) {
    let status = RemoteStatus {
        on: true,
        connected: vec![RemoteConnected {
            browser_id: "rbr_0112131415161718191a1b1c".into(),
            label: "Chrome · Android".into(),
            since_ms: crate::output::now_ms() - 5 * 60_000,
        }],
        ..RemoteStatus::default()
    };
    let _ = app.browsers_told(Some(status));
}

/// The names of keys, as the interface writes them.
const KEYS: [&str; 11] = [
    "Ctrl",
    "F1",
    "Esc",
    "Enter",
    "PgUp",
    "PgDn",
    "Shift",
    "↑↓",
    "←→",
    "Space",
    "Boşluk tuşu",
];

#[test]
fn no_key_is_named_on_the_screen_or_in_a_window() {
    type Open = (&'static str, fn(&mut App));
    const ANY: Rect = Rect::new(0, 0, 120, 30);
    let windows: [Open; 13] = [
        ("nothing", |_| {}),
        ("commands", |a| a.open_commands(ANY)),
        ("settings", |a| a.open_page(Page::Settings, &mut Vec::new())),
        ("team", |a| a.open_page(Page::Team, &mut Vec::new())),
        ("colours", |a| a.open_page(Page::Colours, &mut Vec::new())),
        ("remote", |a| a.open_page(Page::Browsers, &mut Vec::new())),
        ("connected", |a| {
            a.open_page(Page::Connected, &mut Vec::new());
        }),
        ("name", |a| drop(a.on_keys(b"\x02,", ANY))),
        ("terminal", |a| drop(a.on_keys(b"\x02C", ANY))),
        ("menu", |a| drop(a.on_keys(b"\x02m", ANY))),
        ("end", |a| drop(a.on_keys(b"\x02X", ANY))),
        ("find", |a| drop(a.on_keys(b"\x02/api", ANY))),
        ("ended", |a| {
            a.on_ended(&sid('a'), Some(3));
        }),
    ];
    for language in ["en", "tr"] {
        for size in SIZES.into_iter().chain(TINY) {
            for (what, open) in windows {
                let mut app = app(language);
                with_browser(&mut app);
                open(&mut app);
                let screen = rows(&app, size).join("\n");
                for key in KEYS {
                    // The setting that is about F1 has to name it.
                    if key == "F1" && matches!(what, "settings" | "commands") {
                        continue;
                    }
                    assert!(!screen.contains(key), "{language} {what} {key}:\n{screen}");
                }
            }
        }
        // Nothing open, nothing running, and a workspace without any tab.
        for layout in [Layout::new(None), Layout::new(Some(sid('a')))] {
            let mut empty = App::new("C:/code/shop".into(), layout, Vec::new());
            empty.speak(Messages::for_language(language));
            for size in SIZES {
                let screen = rows(&empty, size).join("\n");
                for key in KEYS {
                    assert!(!screen.contains(key), "{language} empty {key}:\n{screen}");
                }
            }
        }
    }
}

/// Also what only some moment shows: every text of the interface but those that teach the keys.
#[test]
fn the_catalogs_name_keys_only_where_they_teach_them() {
    let teaches = |id: &str| {
        let about = [
            "tui.help",
            "tui.sheet.",
            "tui.mouse.",
            "tui.keys.help",
            "tui.f1",
            "tui.settings.f1",
            "tui.settings.about_f1",
        ];
        about.iter().any(|start| id.starts_with(start))
    };
    let files = [
        include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/messages/en.json")),
        include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/messages/tr.json")),
    ];
    assert_eq!(files.len(), LANGUAGES.len());
    for file in files {
        let all: serde_json::Map<String, serde_json::Value> = serde_json::from_str(file).unwrap();
        let shown = all.iter().filter(|(id, _)| id.starts_with("tui."));
        for (id, text) in shown.filter(|(id, _)| !teaches(id)) {
            let text = text.as_str().unwrap();
            for key in KEYS {
                assert!(!text.contains(key), "{id}: {text}");
            }
        }
    }
}

#[test]
fn the_last_row_has_the_settings_and_the_account_and_counts_nothing() {
    for (language, settings) in [("en", "☼ Settings"), ("tr", "☼ Ayarlar")] {
        for size in SIZES {
            let app = app(language);
            let last = rows(&app, size).pop().unwrap();
            assert!(
                last.starts_with(&format!(" {settings}   ○ @elif")),
                "{last}"
            );
            let rest = last.replace(settings, "").replace("○ @elif", "");
            // Only where no column says it.
            let place = if size.0 < 80 { "shop" } else { "" };
            assert_eq!(rest.trim(), place, "nothing else: {last}");
        }
    }
    for size in SIZES.into_iter().chain(TINY) {
        for (at, page) in [
            (Target::Settings, Page::Settings),
            (Target::Team, Page::Team),
        ] {
            let mut app = app("en");
            with_browser(&mut app);
            let targets = app.targets(whole(size));
            let place = targets.iter().find(|(_, t)| *t == at);
            let (rect, _) = place.unwrap_or_else(|| panic!("{size:?}: no {at:?}"));
            app.on_mouse(press(rect.x, rect.y), whole(size));
            assert_eq!(app.page().map(|p| p.0), Some(page), "{size:?}");
        }
    }
}

#[test]
fn news_stands_behind_the_buttons_and_a_long_message_takes_their_place() {
    let last = |app: &App, size| rows(app, size).pop().unwrap();
    for size in SIZES {
        let mut app = app("tr");
        with_browser(&mut app);
        let list = serde_json::json!([{"request_id": "r1", "status": "delivered"}]);
        let asked = super::watching::questions_in(&list);
        app.questions.update(&asked, Instant::now());
        app.questions.put_aside("r1", Instant::now());
        app.team.link = Some(LinkState::Disconnected {
            retry_in_secs: 5,
            detail: String::new(),
        });
        let row = last(&app, size);
        assert!(row.starts_with(" ☼ Ayarlar   ○ @elif   "), "{row}");
        assert!(row.contains("1 soru bekliyor"), "{row}");
        assert!(row.ends_with(" ● REC "), "{row}");

        app.notice = Some(Notice::Text("Kısa".into()));
        assert!(last(&app, size).starts_with(" ☼ Ayarlar   ○ @elif   Kısa"));
        app.notice = Some(Notice::Text(format!("{}.", "uzun ".repeat(60))));
        let row = last(&app, size);
        assert!(row.starts_with(" uzun uzun") && row.contains('…'), "{row}");
        assert!(row.ends_with(" ● REC "), "{row}");
        let clear = app.targets(whole(size));
        assert!(
            !clear.iter().any(|(_, t)| *t == Target::Settings),
            "it is not there"
        );
    }
}

#[test]
fn a_connected_browser_is_a_red_sign_that_opens_a_menu_to_cut_it_off() {
    for (language, title, time, cut) in [
        ("en", "Browser connected", "5 min", "Disconnect"),
        ("tr", "Tarayıcı bağlı", "5 dakika", "Bağlantıyı kes"),
    ] {
        for size in SIZES.into_iter().chain([(40, 12)]).chain(TINY) {
            let mut app = app(language);
            let area = whole(size);
            let sign = if size.0 < 40 { " ● " } else { " ● REC " };
            let before = app.panes(area);
            assert!(!rows(&app, size).pop().unwrap().ends_with(sign));
            with_browser(&mut app);
            assert_eq!(app.panes(area), before, "it takes no row");
            let light = (size.0 - width(sign) + 1, size.1 - 1);
            let cell = drawn(&app, size)[light].clone();
            assert_eq!(cell.symbol(), "●");
            let ratatui::style::Color::Rgb(red, green, blue) = cell.bg else {
                panic!("{:?} is no red", cell.bg);
            };
            assert!(red > 150 && green < 60 && blue < 60, "red as a light");
            let screen = rows(&app, size).join("\n");
            assert!(!screen.contains("Chrome") && !screen.contains(title));

            app.a_while_later(area);
            let effects = app.on_mouse(press(size.0 - 2, size.1 - 1), area);
            assert_eq!(effects, [], "a click cuts nothing off yet");
            let screen = rows(&app, size);
            assert!(screen.last().unwrap().ends_with(sign), "the sign stays");
            let screen = screen.join("\n");
            // On the smallest the choices come before what is told.
            let told = match size {
                (_, ..10) => &[cut][..],
                (30, _) => &[title, "Chrome", cut],
                _ => &[title, "Chrome", time, cut],
            };
            for part in told {
                assert!(screen.contains(part), "{size:?} {part}:\n{screen}");
            }
            let choice = format!("› {cut}");
            assert_eq!(click(&mut app, size, &choice), [Effect::CutBrowsers]);
        }
    }
    // The key goes on working without being shown.
    let mut app = app("en");
    with_browser(&mut app);
    assert_eq!(
        app.on_keys(b"\x02k", whole((80, 24))),
        [Effect::CutBrowsers]
    );
}

#[test]
fn the_menu_goes_when_the_browser_does() {
    let mut app = app("en");
    with_browser(&mut app);
    app.open_page(Page::Connected, &mut Vec::new());
    let _ = app.browsers_told(Some(RemoteStatus::default()));
    assert!(app.overlay.is_none());
}

#[test]
fn a_pane_repeats_no_name_unless_there_are_several() {
    let size = (120, 30);
    let mut app = app("en");
    let border = |app: &App| -> String { rows(app, size)[1].chars().skip(28).collect() };
    assert!(!border(&app).contains("api"), "{}", border(&app));
    assert!(!border(&app).contains("Claude"), "{}", border(&app));
    let pane = app.focused_pane().unwrap();
    let new = app.layout.split(pane, SplitDir::SideBySide).unwrap();
    app.assign(new, sid('c'), "db".into(), 30, 20);
    let shown = border(&app);
    assert!(shown.contains(" api ") && shown.contains(" db "), "{shown}");
    // How a program ended and what a terminal is for is said in either case.
    let mut app = self::app("en");
    app.descriptions.insert(sid('a'), "Refunds".into());
    assert!(border(&app).contains(" Refunds "), "{}", border(&app));
    app.on_ended(&sid('a'), Some(3));
    assert!(rows(&app, size).join("\n").contains("exit code 3"));
}

#[test]
fn tabs_and_terminals_have_names_and_no_numbers() {
    for size in SIZES.into_iter().chain([(39, 12)]) {
        let app = app("en");
        let screen = rows(&app, size);
        let column = usize::from(super::tree::sidebar_width(size.0));
        let tabs: String = screen[0].chars().skip(column).collect();
        assert!(tabs.contains("api ") && tabs.contains("web"), "{tabs}");
        for row in &screen {
            assert!(!row.contains('1') && !row.contains('2'), "{row}");
        }
    }
    // A tab that has no name yet is told by its number.
    let mut app = app("en");
    app.layout.new_tab("");
    app.layout.tabs[2].title = None;
    assert_eq!(app.tab_label(2), "3");
}

#[test]
fn a_tab_that_is_not_open_looks_like_a_tab() {
    let size = (120, 30);
    let ground = |app: &App, text: &str| {
        let (x, y) = find(app, size, text).unwrap();
        assert!(x > 28 && y == 0, "the first {text} is the tab");
        drawn(app, size)[(x, y)].bg
    };
    for id in ["weavr", "night", "light", "contrast"] {
        let mut app = app("en");
        app.theme = Theme::named(id);
        assert_ne!(ground(&app, "web"), app.theme.base, "{id}");
        assert_ne!(ground(&app, "web"), app.theme.accent, "{id}");
    }
    // Without colours of its own it is told by its shape, and stands where it stood.
    let coloured = app("en").tab_bar(whole(size));
    let mut plain = app("en");
    plain.theme = Theme::named("terminal");
    let mut none = app("en");
    none.colours = Colours::None;
    for app in [plain, none] {
        let top = &rows(&app, size)[0];
        assert!(
            top.contains("│web            …│") && !top.contains("│api"),
            "{top}"
        );
        assert_eq!(app.tab_bar(whole(size)), coloured);
    }
}

#[test]
fn the_column_says_in_words_how_a_terminal_stands() {
    for (language, says) in [("en", "working"), ("tr", "çalışıyor")] {
        for size in [(80, 24), (120, 30)] {
            let app = app(language);
            let wide = usize::from(super::tree::sidebar_width(size.0));
            let column: Vec<String> = rows(&app, size)
                .iter()
                .map(|r| r.chars().take(wide).collect())
                .collect();
            let all = column.join("\n");
            let web = column.iter().find(|r| r.contains("web")).unwrap();
            assert!(web.contains(says), "{all}");
            // Its workspace stands apart from what is in it.
            let shop = column.iter().position(|r| r.starts_with("▼ shop"));
            let shop = shop.unwrap_or_else(|| panic!("no heading:\n{all}"));
            assert!(column[shop + 1].starts_with("  › api"), "{all}");
            assert!(column[shop + 2].starts_with("    web"), "{all}");
            assert_eq!(column[shop + 3].trim_end_matches(['│', ' ']), "", "{all}");
        }
    }
}

/// The word goes before the name does, and never half of it is shown.
#[test]
fn a_name_stays_readable_beside_every_word() {
    let stages = [
        Stage::Waiting,
        Stage::Working,
        Stage::Tool,
        Stage::Thinking,
        Stage::Idle,
    ];
    let long = "a-rather-long-terminal-name";
    for (language, _) in LANGUAGES {
        for stage in stages {
            for size in [(60, 24), (70, 24), (80, 24), (100, 30), (160, 40)] {
                let mut app = app(language);
                app.assign(app.layout.tabs[1].focus, sid('b'), long.into(), 70, 20);
                let seen = |stage| Sample {
                    session: sid('b').to_string(),
                    workspace: workspace_key(&app.workspace),
                    folder: "C:/code/shop".into(),
                    alias: long.into(),
                    agent: "Claude Code".into(),
                    stage: Some(stage),
                    background: None,
                };
                let looks = [Stage::Working, stage, stage, stage].map(seen);
                for look in looks {
                    let _ = app.agents_seen(vec![look], Instant::now());
                }
                let wide = super::tree::sidebar_width(size.0);
                if wide == 0 {
                    continue;
                }
                let screen = rows(&app, size);
                let column = |r: &String| r.chars().take(usize::from(wide)).collect::<String>();
                let row = screen[1..]
                    .iter()
                    .map(column)
                    .find(|r| r.contains("a-rath"));
                let row = row.unwrap_or_else(|| panic!("{size:?} no name\n{}", screen.join("\n")));
                let mark = app.agents.agents()[0].mark;
                let Some(mark) = mark else { continue };
                let word = app.texts.get(mark.short());
                let sign = mark.symbol();
                assert!(row.contains(&word) || row.contains(sign), "{size:?}: {row}");
            }
        }
    }
}

#[test]
fn every_window_closes_by_mouse() {
    let open: [fn(&mut App); 5] = [
        |a| a.open_commands(Rect::new(0, 0, 80, 24)),
        |a| a.open_page(Page::Settings, &mut Vec::new()),
        |a| a.open_page(Page::Team, &mut Vec::new()),
        |a| a.open_page(Page::Browsers, &mut Vec::new()),
        |a| drop(a.on_keys(b"\x02C", Rect::new(0, 0, 80, 24))),
    ];
    for language in ["en", "tr"] {
        for size in SIZES.into_iter().chain([(40, 12)]) {
            for (which, open) in open.iter().enumerate() {
                let mut app = app(language);
                open(&mut app);
                let area = whole(size);
                app.a_while_later(area);
                let screen = rows(&app, size);
                // The window's own, not the pane's behind it.
                let top = screen.iter().enumerate();
                let mut top = top.filter(|(_, r)| r.contains("[x]┐"));
                let (y, row) = top
                    .next()
                    .unwrap_or_else(|| panic!("{which} {size:?}\n{}", screen.join("\n")));
                let x = row[..row.find("[x]┐").unwrap()].chars().count();
                let at = (u16::try_from(x).unwrap() + 1, u16::try_from(y).unwrap());
                assert_eq!(app.on_mouse(press(at.0, at.1), area), []);
                assert!(app.overlay.is_none(), "{which} {size:?}");
            }
        }
    }
}

/// Who never learns a key can do everything (G-9).
#[test]
fn everything_is_reached_by_mouse_without_a_left_column() {
    for (size, no_column) in [((60, 20), false), ((40, 12), false), ((120, 30), true)] {
        let mut app = app("en");
        app.settings.no_column = no_column;
        assert!(app.sidebar_area(whole(size)).is_none(), "{size:?}");
        click(&mut app, size, "≡");
        let title = app.overlay.as_ref().map(|o| o.title().to_owned());
        assert_eq!(title.as_deref(), Some("Commands"), "{size:?}");
        // Down the list with the wheel.
        for _ in 0..40 {
            if find(&app, size, "Leave Weavr").is_none() {
                app.on_keys(b"\x1b[<65;20;8M", whole(size));
            }
        }
        let effects = click(&mut app, size, "Leave Weavr");
        assert_eq!(effects, [Effect::Quit], "{size:?}");
    }
}

/// A field with typed text, and the sign's menu in its place.
fn menu_over_a_field(area: Rect) -> App {
    let mut app = app("en");
    app.on_keys(b"\x02,", area);
    app.a_while_later(area);
    app.on_keys(b"\x15backend", area);
    with_browser(&mut app);
    app.on_mouse(press(area.width - 2, area.height - 1), area);
    assert_eq!(title(&app).as_deref(), Some("Browser connected"));
    app
}

fn title(app: &App) -> Option<String> {
    app.overlay.as_ref().map(|open| open.title().to_owned())
}

#[test]
fn a_field_that_comes_back_by_itself_takes_no_key_meant_for_the_menu() {
    let area = whole((80, 24));
    for key in [&b"\r"[..], b"\x1b"] {
        let mut app = menu_over_a_field(area);
        let _ = app.browsers_told(Some(RemoteStatus::default()));
        assert_eq!(title(&app).as_deref(), Some("Tab name"));
        assert_eq!(app.on_keys(key, area), [], "{key:?}");
        let _ = app.on_idle(area);
        assert_eq!(title(&app).as_deref(), Some("Tab name"), "{key:?}");
        assert!(rows(&app, (80, 24)).concat().contains("backend"));
        app.a_while_later(area);
        app.on_keys(b"\r", area);
        assert_eq!(app.layout.tabs[0].title.as_deref(), Some("backend"));
    }
}

#[test]
fn a_field_behind_the_signs_menu_is_kept_like_one_in_front() {
    let area = whole((80, 24));
    // The tab it is about may be another one now.
    let mut app = menu_over_a_field(area);
    app.follow(Layout::new(Some(sid('b'))));
    assert_eq!(title(&app).as_deref(), Some("Browser connected"));
    app.a_while_later(area);
    app.on_mouse(press(1, 12), area);
    assert_eq!(title(&app), None, "no field for a tab that moved");
    // Another workspace is shown: it was about the old one.
    let mut app = menu_over_a_field(area);
    app.switch("C:/code/other".into(), Layout::new(None));
    app.field_again();
    assert_eq!(title(&app), None);
    // A second one does not push the first out.
    let mut app = menu_over_a_field(area);
    app.overlay = None;
    app.on_keys(b"\x02$", area);
    assert_ne!(title(&app), None, "a second field");
    app.a_while_later(area);
    app.on_keys(b"x", area);
    app.on_mouse(press(78, 23), area);
    for _ in 0..2 {
        app.a_while_later(area);
        app.on_mouse(press(1, 12), area);
    }
    assert!(rows(&app, (80, 24)).concat().contains("backend"));
}

#[test]
fn a_very_low_terminal_still_leads_to_everything() {
    for size in [(80, 5), (60, 5), (120, 4), (19, 12)] {
        let area = whole(size);
        let mut app = app("en");
        with_browser(&mut app);
        let last = rows(&app, size).pop().unwrap();
        assert!(last.starts_with(" ≡   ☼"), "{size:?} {last}");
        let targets = app.targets(area);
        let all = targets.iter().filter(|(_, t)| *t == Target::Commands);
        assert_eq!(all.count(), 1, "{size:?}");
        assert!(targets.iter().all(|(r, _)| r.y == size.1 - 1), "{size:?}");
        app.on_mouse(press(1, size.1 - 1), area);
        assert_eq!(title(&app).as_deref(), Some("Commands"), "{size:?}");
    }
}

#[test]
fn on_two_rows_the_sign_is_there_and_nothing_unseen_is_pressed() {
    for rows_ in [1, 2] {
        let size = (80, rows_);
        let mut app = app("en");
        with_browser(&mut app);
        assert!(rows(&app, size).pop().unwrap().ends_with(" ● REC "));
        for col in 0..80 {
            assert_eq!(app.on_mouse(press(col, rows_ - 1), whole(size)), []);
            assert_eq!(title(&app), None, "{col}");
        }
        let cut = app.on_keys(b"\x02k", whole(size));
        assert_eq!(cut, [Effect::CutBrowsers]);
    }
}

#[test]
fn what_finished_out_of_sight_leaves_its_sign() {
    let size = (100, 8);
    let mut app = app("en");
    for c in ['c', 'd', 'e', 'f'] {
        app.add_unattached(sid(c), format!("job-{c}"));
    }
    let seen = |stage| -> Vec<Sample> {
        let of = |c: char| Sample {
            session: sid(c).to_string(),
            workspace: workspace_key(std::path::Path::new("C:/code/shop")),
            folder: "C:/code/shop".into(),
            alias: format!("job-{c}"),
            agent: "Claude Code".into(),
            stage: Some(stage),
            background: None,
        };
        ['c', 'd', 'e', 'f'].map(of).into()
    };
    for stage in [Stage::Working, Stage::Idle, Stage::Idle, Stage::Idle] {
        let _ = app.agents_seen(seen(stage), Instant::now());
    }
    let done = |id: char| app.agents.mark(sid(id).as_str()) == Some(Mark::Done);
    assert!(['c', 'd', 'e', 'f'].into_iter().all(done));
    let column: Vec<String> = rows(&app, size)
        .iter()
        .map(|r| r.chars().take(28).collect())
        .collect();
    let more = column.iter().find(|r| r.contains("… +"));
    assert!(more.unwrap().contains('✓'), "{}", column.join("\n"));
}

#[test]
fn the_signs_menu_takes_a_quick_second_press_and_the_sign_closes_it() {
    let area = whole((80, 24));
    let mut app = app("en");
    with_browser(&mut app);
    app.a_while_later(area);
    app.on_mouse(press(78, 23), area);
    let (col, row) = find(&app, (80, 24), "› Disconnect").unwrap();
    let effects = app.on_mouse(press(col + 3, row), area);
    assert_eq!(effects, [Effect::CutBrowsers], "it was opened on purpose");

    let mut app = self::app("en");
    with_browser(&mut app);
    app.on_mouse(press(78, 23), area);
    app.a_while_later(area);
    app.on_mouse(press(78, 23), area);
    assert_eq!(title(&app), None);
}

#[test]
fn a_long_title_leaves_room_for_the_x() {
    let size = (40, 20);
    let mut app = app("en");
    app.switch(
        "C:/code/a-workspace-with-a-very-long-name".into(),
        Layout::new(None),
    );
    app.on_keys(b"\x02C", whole(size));
    let top = rows(&app, size);
    let top = top.iter().find(|r| r.contains("[x]┐"));
    assert!(top.is_some_and(|r| r.contains("… [x]┐")), "{top:?}");
    // The window with the keys has one, too.
    for size in SIZES {
        app.on_keys(b"\x02?", whole(size));
        app.a_while_later(whole(size));
        let (col, row) = find(&app, size, "[x]┐").unwrap_or_else(|| panic!("{size:?}"));
        app.on_mouse(press(col + 1, row), whole(size));
        assert!(!app.help, "{size:?}");
    }
}

/// `weavr ask` goes by the terminal's name, whatever its tab is called.
#[test]
fn a_pane_says_its_name_where_nothing_else_does() {
    let mut app = app("en");
    app.layout.tabs[0].title = Some("backend".into());
    let border = |app: &App, size| rows(app, size)[1].clone();
    assert!(border(&app, (60, 20)).contains(" api "), "no column has it");
    let column = usize::from(super::tree::sidebar_width(120));
    let wide: String = border(&app, (120, 30)).chars().skip(column).collect();
    assert!(!wide.contains("api"), "{wide}");
}

/// Not a check: prints the screens for a person to look at.
/// It is the program, not the first of the workspaces.
#[test]
fn weavrs_own_name_stands_apart_from_the_workspaces() {
    for size in [(80, 24), (120, 30)] {
        let app = app("en");
        let screen = rows(&app, size);
        assert!(screen[0].starts_with("≡ Weavr"), "{}", screen[0]);
        assert!(screen[1].starts_with("──────────"), "{}", screen[1]);
        assert!(screen[2].starts_with("▼ shop"), "{}", screen[2]);
        let shown = drawn(&app, size);
        assert_ne!(shown[(0, 0)].bg, shown[(0, 2)].bg);
    }
    // On a low screen the rows are for the terminals.
    let screen = rows(&app("en"), (80, 7));
    assert!(screen[1].starts_with("▼ shop"), "{screen:#?}");
}

#[test]
#[ignore = "prints screens"]
fn screens() {
    for language in ["tr", "en"] {
        for size in [(120, 30), (80, 24), (60, 20), (30, 10)] {
            let show = |app: &App, what: &str| {
                let screen = rows(app, size).join("\n");
                println!("== {language} {}x{} {what}\n{screen}", size.0, size.1);
            };
            let mut app = app(language);
            let split = app
                .layout
                .split(app.layout.tabs[1].focus, SplitDir::SideBySide);
            app.assign(split.unwrap(), sid('c'), "log".into(), 30, 20);
            app.fit_sessions(whole(size));
            app.on_output(&sid('a'), b"> npm run build\r\nready in 2.1 s\r\n> ");
            show(&app, "at rest");
            with_browser(&mut app);
            let list = serde_json::json!([{"request_id": "r1", "status": "delivered"}]);
            let asked = super::watching::questions_in(&list);
            app.questions.update(&asked, Instant::now());
            app.questions.put_aside("r1", Instant::now());
            show(&app, "a browser and a question");
            app.open_page(Page::Connected, &mut Vec::new());
            show(&app, "the sign's menu");
            app.overlay = None;
            app.layout.active_tab = 1;
            app.colours = Colours::None;
            show(&app, "two panes, no colours");
            app.open_page(Page::Settings, &mut Vec::new());
            show(&app, "settings");
            app.overlay = None;
            app.on_keys(b"\x02fbuild", whole(size));
            show(&app, "find");
        }
    }
}
