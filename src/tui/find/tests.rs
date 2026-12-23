#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use std::num::NonZeroU16;

use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use weavr_types::{Layout, SplitDir};

use super::super::app::Effect;
use super::super::keys::{MouseButton, MouseEvent, MouseKind};
use super::super::theme::Colours;
use super::super::view;
use super::*;
use crate::messages::Messages;

const AREA: Rect = Rect::new(0, 0, 100, 24);

fn parser(cols: u16, rows: u16, history: usize) -> vt100::Parser {
    let size = |n| NonZeroU16::new(n).unwrap();
    vt100::Parser::new(size(rows), size(cols), history)
}

fn places(cols: u16, output: &str, wanted: &str) -> Vec<(Place, Place)> {
    let mut parser = parser(cols, 4, 100);
    parser.process(output.as_bytes());
    let rows = read(parser.screen_mut());
    let hits = search(&rows, 0, wanted).into_iter();
    hits.map(Hit::into_inner).collect()
}

#[test]
fn text_is_found_in_the_history_whatever_its_case() {
    let output = "Error one\r\n2\r\n3\r\nan ERROR and an error\r\n5\r\n6\r\n7\r\n8";
    let found = [((0, 0), (0, 4)), ((3, 3), (3, 7)), ((3, 16), (3, 20))];
    assert_eq!(places(40, output, "eRRor"), found);
    assert_eq!(places(40, output, ""), []);
    assert_eq!(places(40, output, "missing"), []);
}

#[test]
fn turkish_letters_and_wide_ones_keep_their_columns() {
    for (output, wanted) in [("IŞIK açık", "ışık"), ("ışık açık", "IŞIK")] {
        assert_eq!(places(40, output, wanted), [((0, 0), (0, 3))], "{output}");
    }
    assert_eq!(places(40, "İİİ son", "SON"), [((0, 4), (0, 6))]);
    assert_eq!(places(40, "日本 x日y", "日y"), [((0, 6), (0, 8))]);
    assert_eq!(places(40, "ş\x1b[10Gson", "son"), [((0, 9), (0, 11))]);
}

#[test]
fn a_match_broken_over_full_rows_is_found() {
    let output = "0123456789abcdefghij\r\nz";
    assert_eq!(places(10, output, "89AB"), [((0, 8), (1, 1))]);
    assert_eq!(places(10, "0123456789\r\nabc", "89ab"), [], "two lines");
}

// --- in the interface ---

fn sid(c: char) -> SessionId {
    SessionId::parse(&format!("ses_{}", c.to_string().repeat(32))).unwrap()
}

/// One terminal that printed the lines `line 0` to `line 99`, every tenth an `Error`.
fn app(language: &str) -> App {
    let mut app = App::new(
        "C:/code/shop-api".into(),
        Layout::new(Some(sid('a'))),
        Vec::new(),
    );
    app.speak(Messages::for_language(language));
    app.add_session(sid('a'), "api".into(), 80, 24);
    app.fit_sessions(AREA);
    for i in 0..100 {
        let word = if i % 10 == 0 { "Error" } else { "line" };
        app.on_output(&sid('a'), format!("{word} {i}\r\n").as_bytes());
    }
    app
}

/// Types, and checks that no program heard any of it.
fn keys(app: &mut App, bytes: &[u8]) {
    let effects = app.on_keys(bytes, AREA);
    assert_eq!(effects, [], "{bytes:?}");
}

fn up(app: &App) -> usize {
    app.sessions[&sid('a')].parser.screen().scrollback()
}

fn draw(app: &mut App, (cols, rows): (u16, u16)) -> (Buffer, (u16, u16)) {
    app.tick(Instant::now());
    let mut terminal = Terminal::new(TestBackend::new(cols, rows)).unwrap();
    terminal.draw(|f| view::render(app, f)).unwrap();
    let cursor = terminal.get_cursor_position().unwrap();
    (terminal.backend().buffer().clone(), (cursor.x, cursor.y))
}

fn row(buffer: &Buffer, y: u16) -> String {
    let cells = (0..buffer.area.width).map(|x| buffer[(x, y)].symbol());
    cells.collect()
}

/// The text of the match in use, and of the others in sight.
fn lit(buffer: &Buffer) -> (String, String) {
    let (mut this, mut others) = (String::new(), String::new());
    for y in 1..buffer.area.height - 1 {
        for x in 0..buffer.area.width {
            let cell = &buffer[(x, y)];
            if cell.modifier.contains(Modifier::UNDERLINED) {
                this += cell.symbol();
            } else if cell.modifier.contains(Modifier::REVERSED) {
                others += cell.symbol();
            }
        }
    }
    (this, others)
}

#[test]
fn enter_goes_to_older_matches_and_down_back_to_newer_ones() {
    let mut app = app("en");
    keys(&mut app, b"\x02f");
    keys(&mut app, b"error");
    let bar = |app: &mut App| {
        let (buffer, _) = draw(app, (100, 24));
        (row(&buffer, 23), lit(&buffer).0)
    };
    let (status, this) = bar(&mut app);
    assert!(status.starts_with(" Find: error"), "{status}");
    assert!(
        status.contains("1 of 10 [‹ Older] [Newer ›] [x]"),
        "{status}"
    );
    assert_eq!((this.as_str(), up(&app)), ("Error", 0), "the newest first");
    for n in 2..=10 {
        keys(&mut app, b"\r");
        let (status, this) = bar(&mut app);
        assert!(status.contains(&format!(" {n} of 10")), "{status}");
        assert_eq!(this, "Error", "it is in sight");
    }
    assert!(up(&app) >= 78, "at the oldest: {}", up(&app));
    keys(&mut app, b"\r");
    assert!(bar(&mut app).0.contains(" 1 of 10"), "round");
    keys(&mut app, b"\x1b[B");
    assert!(bar(&mut app).0.contains(" 10 of 10"), "and back");
    keys(&mut app, b"\x1b[B\x1b[B\x1b[A");
    assert!(bar(&mut app).0.contains(" 9 of 10"));
    keys(&mut app, b"x");
    assert!(bar(&mut app).0.contains("not found"));
}

#[test]
fn esc_ends_it_and_leaves_the_view_where_it_is() {
    let mut app = app("en");
    keys(&mut app, b"\x02ferror 20");
    let there = up(&app);
    assert!(there > 0);
    keys(&mut app, b"\x1b");
    assert_eq!(app.on_idle(AREA), [], "a lone Esc is told apart by time");
    assert!(app.find.is_none());
    assert_eq!(up(&app), there);
    let (buffer, _) = draw(&mut app, (100, 24));
    assert_eq!(lit(&buffer).0, "");
    // From here on the terminal hears the keys again.
    let typed = app.on_keys(b"x", AREA);
    assert!(matches!(&typed[..], [Effect::Input { .. }]), "{typed:?}");
    assert_eq!(up(&app), 0);
}

#[test]
fn output_does_not_take_the_match_away() {
    let mut app = app("en");
    keys(&mut app, b"\x02ferror");
    for i in 0..200 {
        app.on_output(&sid('a'), format!("more {i}\r\n").as_bytes());
    }
    let (buffer, _) = draw(&mut app, (100, 24));
    assert_eq!(lit(&buffer).0, "Error");
    app.on_output(&sid('a'), b"error again\r\n");
    app.settle_find(Instant::now() + AGAIN_AFTER);
    let (buffer, _) = draw(&mut app, (100, 24));
    assert!(
        row(&buffer, 23).contains(" 2 of 11"),
        "{}",
        row(&buffer, 23)
    );
}

#[test]
fn a_full_history_does_not_shift_the_matches() {
    let mut app = app("en");
    let line = |i: usize| format!("{i}\r\n");
    let many: String = (0..HISTORY_LINES).map(line).collect();
    app.on_output(&sid('a'), many.as_bytes());
    app.on_output(&sid('a'), b"needle\r\n");
    keys(&mut app, b"\x02fneedle");
    for i in 0..60 {
        app.on_output(&sid('a'), line(i).as_bytes());
        let (buffer, _) = draw(&mut app, (100, 24));
        assert_eq!(lit(&buffer).0, "needle", "after {i}");
    }
    app.settle_find(Instant::now() + AGAIN_AFTER);
    let (buffer, _) = draw(&mut app, (100, 24));
    assert_eq!(lit(&buffer).0, "needle");
}

#[test]
fn a_new_size_or_a_new_screen_is_searched_again() {
    let mut app = app("en");
    keys(&mut app, b"\x02ferror 20");
    app.fit_sessions(Rect::new(0, 0, 90, 20));
    let (buffer, _) = draw(&mut app, (90, 20));
    assert_eq!(lit(&buffer).0, "Error 20");
    app.on_snapshot(&sid('a'), b"\x1b[H\x1b[Jan error 20 here");
    let (buffer, _) = draw(&mut app, (90, 20));
    assert_eq!(lit(&buffer).0, "error 20");
    // A program that takes the whole screen has no history.
    app.on_output(&sid('a'), b"\x1b[?1049h\x1b[Hfull error 20");
    let (buffer, _) = draw(&mut app, (90, 20));
    assert_eq!(lit(&buffer).0, "error 20");
    app.on_output(&sid('a'), b"\x1b[?1049l");
    let (buffer, _) = draw(&mut app, (90, 20));
    assert_eq!(lit(&buffer).0, "error 20");
    assert_eq!(up(&app), 0);
}

#[test]
fn it_ends_when_something_else_gets_the_keyboard() {
    type Case = (&'static str, fn(&mut App));
    let cases: [Case; 4] = [
        ("F1", |app| keys(app, b"\x1bOP")),
        ("menu", |app| keys(app, b"\x02m")),
        ("help", |app| keys(app, b"\x02?")),
        ("click", |app| {
            let there = app.shown_panes(AREA)[1].inner;
            let kind = MouseKind::Press(MouseButton::Left);
            let (col, row) = (there.x, there.y);
            app.on_mouse(
                MouseEvent {
                    kind,
                    col,
                    row,
                    mods: 0,
                },
                AREA,
            );
        }),
    ];
    for (name, act) in cases {
        let mut app = app("en");
        let pane = app.focused_pane().unwrap();
        app.layout.split(pane, SplitDir::SideBySide).unwrap();
        app.focus(pane);
        app.fit_sessions(AREA);
        keys(&mut app, b"\x02ferror");
        assert!(app.find.is_some());
        act(&mut app);
        app.tick(Instant::now());
        assert!(app.find.is_none(), "{name}");
        assert!(
            name == "click" || app.overlay.is_some() || app.help,
            "{name}"
        );
    }
}

#[test]
fn the_wheel_and_the_hints_work_while_it_is_open() {
    let mut app = app("en");
    keys(&mut app, b"\x02ferror");
    let kind = MouseKind::WheelUp;
    app.on_mouse(
        MouseEvent {
            kind,
            col: 50,
            row: 10,
            mods: 0,
        },
        AREA,
    );
    assert_eq!(up(&app), 3);
    let (buffer, _) = draw(&mut app, (100, 24));
    let status = row(&buffer, 23);
    let col =
        |word: &str| u16::try_from(status[..status.find(word).unwrap()].chars().count()).unwrap();
    let kind = MouseKind::Press(MouseButton::Left);
    let press = |col| MouseEvent {
        kind,
        col,
        row: 23,
        mods: 0,
    };
    let (older, end) = (
        col("‹ Older"),
        status[..status.rfind("[x]").unwrap()].chars().count(),
    );
    app.on_mouse(press(older), AREA);
    assert!(row(&draw(&mut app, (100, 24)).0, 23).contains("2 of 10"));
    let (buffer, _) = draw(&mut app, (100, 24));
    let shown = row(&buffer, 23);
    let newer = shown[..shown.find("Newer").unwrap()].chars().count();
    app.on_mouse(press(u16::try_from(newer).unwrap()), AREA);
    assert!(row(&draw(&mut app, (100, 24)).0, 23).contains("1 of 10"));
    app.on_mouse(press(u16::try_from(end).unwrap()), AREA);
    assert!(app.find.is_none());
}

#[test]
fn a_message_is_seen_while_the_field_is_open() {
    let mut app = app("en");
    keys(&mut app, b"\x02ferror");
    app.notice = Some(Notice::Text("something happened".into()));
    let (buffer, _) = draw(&mut app, (100, 24));
    assert!(row(&buffer, 23).starts_with(" something happened "));
    keys(&mut app, b"\r");
    let (buffer, _) = draw(&mut app, (100, 24));
    assert!(
        row(&buffer, 23).starts_with(" Find: error "),
        "the next key"
    );
}

/// The first snapshot brings the history along; the later ones have the screen alone.
#[test]
fn a_later_snapshot_keeps_the_history_the_view_and_the_match() {
    let mut app = app("en");
    app.on_snapshot(&sid('a'), b"\x1b[H\x1b[Jwhole");
    assert_eq!(up_to(&app), 0, "a first one replaces everything");
    let lines: String = (0..60).map(|i| format!("old {i}\r\n")).collect();
    app.on_output(&sid('a'), lines.as_bytes());
    let kept = up_to(&app);
    keys(&mut app, b"\x02fold 7");
    let there = up(&app);
    assert!(there > 0);
    app.on_snapshot(&sid('a'), b"\x1b[?1049l\x1b[H\x1b[Jnew screen old 7");
    assert_eq!((up_to(&app), up(&app)), (kept, there));
    app.settle_find(Instant::now() + AGAIN_AFTER);
    let (buffer, _) = draw(&mut app, (100, 24));
    assert_eq!(lit(&buffer).0, "old 7");
    assert!(
        row(&buffer, 23).contains(" 2 of 2 "),
        "{}",
        row(&buffer, 23)
    );
}

#[test]
fn a_browser_that_changes_the_size_leaves_the_history() {
    let mut app = app("en");
    app.on_snapshot(&sid('a'), b"\x1b[H\x1b[J");
    let lines: String = (0..60).map(|i| format!("old {i}\r\n")).collect();
    app.on_output(&sid('a'), lines.as_bytes());
    let kept = up_to(&app);
    assert!(kept > 0);
    app.on_resized(&sid('a'), (60, 12), true);
    app.on_snapshot(&sid('a'), b"\x1b[?1049l\x1b[H\x1b[Jnew screen");
    assert!(up_to(&app) >= kept);
    let screen = app.sessions[&sid('a')].parser.screen();
    assert_eq!(screen.contents().trim_end(), "new screen");
}

/// Lines in the history.
fn up_to(app: &App) -> usize {
    app.sessions[&sid('a')].parser.screen().scrollback_len()
}

#[test]
fn an_empty_pane_and_an_ended_terminal() {
    let mut app = app("en");
    app.on_ended(&sid('a'), Some(1));
    keys(&mut app, b"\x02ferror 20");
    assert_eq!(lit(&draw(&mut app, (100, 24)).0).0, "Error 20");
    let mut app = App::new("C:/code/shop-api".into(), Layout::new(None), Vec::new());
    keys(&mut app, b"\x02f");
    assert!(app.find.is_none() && app.notice.is_some());
}

#[test]
fn matches_are_told_apart_without_colours_and_the_field_fits() {
    for language in ["en", "tr"] {
        for colours in [Colours::Full, Colours::Few, Colours::None] {
            for (cols, rows) in [(120, 35), (80, 24), (40, 12), (18, 5)] {
                let mut app = app(language);
                app.colours = colours;
                app.colour();
                app.fit_sessions(Rect::new(0, 0, cols, rows));
                // Two matches on the lowest rows, one below the other.
                app.on_output(&sid('a'), b"error x\r\nerror y");
                app.on_keys(b"\x02ferror", Rect::new(0, 0, cols, rows));
                let (buffer, cursor) = draw(&mut app, (cols, rows));
                let at = format!("{language} {colours:?} {cols}x{rows}");
                let (this, others) = lit(&buffer);
                assert_eq!(this, "error", "{at}");
                assert!(
                    others.starts_with("error") || others.ends_with("error"),
                    "{at}"
                );
                let status = row(&buffer, rows - 1);
                assert_eq!(cursor.1, rows - 1, "{at}: the cursor is in the field");
                if cols >= 80 {
                    assert!(
                        status.contains(": error ") && status.contains("[x]"),
                        "{at}: {status}"
                    );
                }
                assert!(cols < 40 || status.contains("12"), "{at}: {status}");
            }
        }
    }
}

/// `cargo test … print_the_screens -- --ignored --nocapture` shows how it looks.
#[test]
#[ignore = "prints pictures for a person"]
fn print_the_screens() {
    let mut full = app("en");
    let line = format!("{}\r\n", "some text é ".repeat(9));
    full.on_output(&sid('a'), line.repeat(HISTORY_LINES).as_bytes());
    let began = Instant::now();
    keys(&mut full, b"\x02f");
    let read = began.elapsed();
    keys(&mut full, b"e");
    let all = full.find.as_ref().unwrap().hits.len();
    println!(
        "read in {read:?}, {all} found in {:?}",
        began.elapsed() - read
    );
    for language in ["en", "tr"] {
        for (cols, rows) in [(120, 35), (80, 24)] {
            let area = Rect::new(0, 0, cols, rows);
            let mut app = app(language);
            app.fit_sessions(area);
            let output = b"see https://example.com/orders/42 for the error\r\n$ ";
            app.on_output(&sid('a'), output);
            app.on_keys(b"\x02ferror\r", area);
            let print = |app: &mut App| {
                let (buffer, _) = draw(app, (cols, rows));
                println!("--- {language} {cols}x{rows}");
                (0..rows).for_each(|y| println!("{}", row(&buffer, y)));
            };
            print(&mut app);
            app.on_keys(b"\x1b", area);
            app.on_idle(area);
            app.on_keys(b"\x02m", area);
            print(&mut app);
        }
    }
}
