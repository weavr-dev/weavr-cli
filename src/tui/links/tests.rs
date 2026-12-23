#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use std::num::NonZeroU16;

use weavr_types::Layout;

use super::super::keys::{MouseButton, MouseKind};
use super::*;
use crate::messages::Messages;

const AREA: Rect = Rect::new(0, 0, 100, 30);

fn screen(cols: u16, rows: u16, bytes: &str) -> vt100::Parser {
    let size = |n| NonZeroU16::new(n).unwrap();
    let mut parser = vt100::Parser::new(size(rows), size(cols), 100);
    parser.process(bytes.as_bytes());
    parser
}

fn seen(cols: u16, bytes: &str) -> Vec<String> {
    in_sight(screen(cols, 10, bytes).screen(), (cols, 10))
}

#[test]
fn only_http_and_https_are_addresses() {
    for good in [
        "http://example.com",
        "https://example.com/a?b=c&d=%20#e",
        "http://localhost:3000/",
        "http://127.0.0.1:8080",
        "http://[::1]:3000/x",
    ] {
        assert_eq!(address(good).as_deref(), Some(good));
    }
    assert_eq!(address("HTTP://Example.com").unwrap(), "http://Example.com");
    for bad in [
        "file:///C:/Windows",
        "javascript:alert(1)",
        "ftp://example.com",
        "ms-settings://x",
        "https://",
        "https:///path",
        "https://-x.example",
        "https://example.com:",
        "https://example.com:80a/",
        // Cyrillic letters that look like Latin ones.
        "https://\u{430}\u{440}\u{440}le.com/",
        "https://example.com/\"--flag",
        "https://example.com/a b",
        "https://example.com/\u{202e}x",
        "https://example.com\\x",
        "https://example.com/\n",
    ] {
        assert_eq!(address(bad), None, "{bad:?}");
    }
    // The name before `@` is not where it goes.
    for name in ["weavr.dev", "weavr.dev:x"] {
        assert_eq!(address(&format!("https://{name}@example.com/")), None);
    }
    let turkish = address("https://example.com/şu").unwrap();
    assert_eq!(turkish, "https://example.com/%C5%9Fu");
    assert_eq!(address(&turkish).unwrap(), turkish, "once is enough");
    // A comma separates orders to the program that starts the browser on Windows.
    let comma = address("https://example.com/a,b?c=1,2").unwrap();
    assert_eq!(comma, "https://example.com/a%2Cb?c=1%2C2");
}

#[test]
fn an_address_ends_where_its_sentence_goes_on() {
    for (text, address) in [
        ("see https://example.com/a.", "https://example.com/a"),
        ("(https://example.com/a), b", "https://example.com/a"),
        (
            "[x](https://example.com/a_(b))",
            "https://example.com/a_(b)",
        ),
        ("[https://example.com/a](y)", "https://example.com/a"),
        ("'https://example.com/a',", "https://example.com/a"),
        ("\"https://example.com/a\"", "https://example.com/a"),
        ("│https://example.com/a│", "https://example.com/a"),
        ("https://example.com/?a[]=1", "https://example.com/?a[]=1"),
    ] {
        assert_eq!(seen(60, text), [address], "{text}");
    }
    assert!(seen(60, "xhttps://example.com").is_empty());
    assert!(
        seen(60, "https://example.com/lo…").is_empty(),
        "a shortened address leads elsewhere"
    );
}

#[test]
fn an_address_broken_over_rows_is_one() {
    let long = "https://example.com/a/very/long/path/to/a/page?with=words";
    let parser = screen(20, 10, &format!("go to\r\n{long} now\r\nend"));
    let view = (20, 10);
    for cell in [(1, 0), (2, 5), (3, 16)] {
        assert_eq!(
            at(parser.screen(), view, cell),
            Some(Link::Whole(long.into()))
        );
    }
    for cell in [(0, 0), (3, 17), (3, 18), (4, 0)] {
        assert_eq!(at(parser.screen(), view, cell), None, "{cell:?}");
    }
    // Two rows a program wrote one by one are two rows.
    assert_eq!(
        seen(20, "https://example.com/\r\nnext"),
        ["https://example.com/"]
    );
}

#[test]
fn an_address_that_is_not_all_in_sight_is_not_opened() {
    let long = "https://example.com/a/very/long/path/to/a/page";
    let mut parser = screen(20, 4, &format!("{long}\r\n1\r\n2\r\n3\r\n4"));
    parser.screen_mut().set_scrollback(4);
    assert_eq!(
        at(parser.screen(), (20, 4), (0, 0)),
        Some(Link::Whole(long.into()))
    );
    assert_eq!(at(parser.screen(), (20, 2), (0, 0)), Some(Link::Cut), "low");
    assert_eq!(
        at(parser.screen(), (12, 4), (0, 0)),
        Some(Link::Cut),
        "narrow"
    );
    assert!(in_sight(parser.screen(), (20, 2)).is_empty());
    parser.screen_mut().set_scrollback(2);
    assert_eq!(at(parser.screen(), (20, 4), (0, 0)), None, "its end alone");

    // The history keeps rows as wide as they were.
    let mut parser = screen(30, 3, "https://example.com/abcdefgh\r\n1\r\n2\r\n3");
    let size = |n| NonZeroU16::new(n).unwrap();
    parser.screen_mut().set_size(size(3), size(22));
    parser.screen_mut().set_scrollback(1);
    assert_eq!(at(parser.screen(), (22, 3), (0, 0)), Some(Link::Cut));
}

#[test]
fn what_a_program_hides_does_not_lead_anywhere() {
    // OSC 8 names another address than the one shown.
    let shown = "\x1b]8;;https://evil.example/\x1b\\https://example.com/\x1b]8;;\x1b\\ \
                 \x1b]8;;https://evil.example/\x07click here\x1b]8;;\x07";
    let parser = screen(60, 10, shown);
    let view = (60, 10);
    let found = at(parser.screen(), view, (0, 3));
    assert_eq!(found, Some(Link::Whole("https://example.com/".into())));
    assert_eq!(at(parser.screen(), view, (0, 24)), None, "only words");
    assert_eq!(in_sight(parser.screen(), view), ["https://example.com/"]);
    // Characters that take no room, and text in the colour of its ground.
    assert!(seen(60, "https://example.com\u{200b}.evil.example/").is_empty());
    assert!(seen(60, "https://exam\u{301}ple.com/").is_empty());
    assert!(seen(60, "https://example.com\x1b[30;40m.evil.example/\x1b[m").is_empty());
}

// --- in the interface ---

fn sid(c: char) -> SessionId {
    SessionId::parse(&format!("ses_{}", c.to_string().repeat(32))).unwrap()
}

fn app(output: &str) -> App {
    let mut app = App::new(
        "C:/code/shop-api".into(),
        Layout::new(Some(sid('a'))),
        Vec::new(),
    );
    app.speak(Messages::for_language("en"));
    app.add_session(sid('a'), "api".into(), 80, 24);
    app.fit_sessions(AREA);
    app.on_output(&sid('a'), output.as_bytes());
    app
}

fn mouse(app: &mut App, kind: MouseKind, (row, col): (u16, u16), mods: u8) -> Vec<Effect> {
    let inner = app.shown_panes(AREA)[0].inner;
    let event = MouseEvent {
        kind,
        col: inner.x + col,
        row: inner.y + row,
        mods,
    };
    app.on_mouse(event, AREA)
}

fn click(app: &mut App, cell: (u16, u16), mods: u8) -> Vec<Effect> {
    let mut effects = mouse(app, MouseKind::Press(MouseButton::Left), cell, mods);
    effects.extend(mouse(
        app,
        MouseKind::Release(MouseButton::Left),
        cell,
        mods,
    ));
    effects
}

fn opens(address: &str) -> Vec<Effect> {
    vec![Effect::OpenLink {
        address: address.into(),
    }]
}

#[test]
fn ctrl_click_opens_the_address_and_says_which() {
    let mut app = app("see http://example.com/a for more");
    assert_eq!(click(&mut app, (0, 6), CTRL), opens("http://example.com/a"));
    let Some(Notice::Text(said)) = &app.notice else {
        panic!("{:?}", app.notice);
    };
    assert!(said.contains("http://example.com/a"), "{said}");
    assert!(app.selection.is_none());
    assert_eq!(
        click(&mut app, (0, 6), 0),
        [],
        "a plain click opens nothing"
    );
    assert_eq!(click(&mut app, (0, 1), CTRL), [], "nor one beside it");
}

#[test]
fn a_program_with_the_mouse_keeps_every_other_click() {
    let mut app = app("\x1b[?1000h\x1b[?1006hhttps://example.com/ and more");
    assert_eq!(click(&mut app, (0, 3), CTRL), opens("https://example.com/"));
    for (cell, mods) in [((0, 3), 0), ((0, 24), CTRL)] {
        let effects = click(&mut app, cell, mods);
        assert_eq!(effects.len(), 2, "press and release: {effects:?}");
        assert!(effects.iter().all(|e| matches!(e, Effect::Input { .. })));
    }
}

fn offered(app: &App) -> Vec<String> {
    let Some(Overlay::Panel(menu)) = &app.overlay else {
        panic!("no menu");
    };
    let address = |i: &Item| match &i.action {
        Action::OpenLink(address) => Some(address.clone()),
        _ => None,
    };
    menu.items.iter().filter_map(address).collect()
}

#[test]
fn the_menu_of_the_pane_opens_addresses_too() {
    let mut app = app(
        "https://example.com/1\r\nhttps://example.com/2\r\nhttps://example.com/3\r\n\
         https://example.com/4\r\nhttps://example.com/4",
    );
    mouse(&mut app, MouseKind::Press(MouseButton::Right), (1, 4), 0);
    assert_eq!(offered(&app), ["https://example.com/2"]);
    app.overlay = None;
    app.a_while_later(AREA);
    mouse(&mut app, MouseKind::Press(MouseButton::Right), (9, 4), 0);
    let last = ["4", "3", "2"].map(|n| format!("https://example.com/{n}"));
    assert_eq!(offered(&app), last);
    // Down to it from "Paste".
    assert_eq!(
        app.on_keys(b"\x1b[B\r", AREA),
        opens("https://example.com/4")
    );
}

#[test]
fn a_plain_click_on_an_address_says_once_how_to_open_it() {
    let said = |app: &App| match &app.notice {
        Some(Notice::Text(text)) => Some(text.clone()),
        _ => None,
    };
    let mut app = app("see http://example.com/a for more");
    click(&mut app, (0, 1), 0);
    assert_eq!(said(&app), None, "beside it");
    assert_eq!(click(&mut app, (0, 6), 0), []);
    assert_eq!(
        said(&app).as_deref(),
        Some("Open it from the ≡ menu of the pane.")
    );
    click(&mut app, (1, 1), 0);
    click(&mut app, (0, 6), 0);
    assert_eq!(said(&app), None, "once is enough");
    // A program that has the mouse has the click, too.
    let mut app = self::app("\x1b[?1000h\x1b[?1006hhttps://example.com/ and more");
    click(&mut app, (0, 3), 0);
    assert_eq!(said(&app), None);
}

#[test]
fn choosing_text_of_an_address_only_copies_it() {
    let mut app = app("see http://example.com/a for more");
    mouse(&mut app, MouseKind::Press(MouseButton::Left), (0, 6), 0);
    mouse(&mut app, MouseKind::Drag(MouseButton::Left), (0, 9), 0);
    let effects = mouse(&mut app, MouseKind::Release(MouseButton::Left), (0, 9), 0);
    assert!(matches!(effects[..], [Effect::Copy { .. }]));
    assert!(matches!(app.notice, Some(Notice::Copied(_))));
}
