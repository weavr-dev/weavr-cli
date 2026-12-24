#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use super::mouse::encode_mouse;
use super::*;
use crate::tui::keys::TuiCommand;
use crate::tui::overlay::{self, Input};
use crate::tui::testing::sid;
use vt100::{MouseProtocolEncoding, MouseProtocolMode};
use weavr_types::SplitDir;

const AREA: Rect = Rect {
    x: 0,
    y: 0,
    width: 100,
    height: 30,
};

fn app_with_one_session() -> App {
    let mut app = App::new(
        PathBuf::from("C:/proje"),
        Layout::new(Some(sid('a'))),
        Vec::new(),
    );
    app.add_session(sid('a'), "api".into(), 80, 24);
    app
}

#[test]
fn typed_bytes_go_to_the_focused_session() {
    let mut app = app_with_one_session();
    assert_eq!(
        app.on_keys("ls çğ\r".as_bytes(), AREA),
        vec![Effect::Input {
            session: sid('a'),
            bytes: "ls çğ\r".as_bytes().to_vec()
        }]
    );
}

#[test]
fn prefix_percent_splits_focused_pane() {
    let mut app = app_with_one_session();
    let effects = app.on_keys(b"\x02%", AREA);
    let new = app.focused_pane().unwrap();
    assert_ne!(Some(new), Some(PaneId(0)));
    assert_eq!(
        effects,
        vec![
            Effect::SaveLayout,
            Effect::Start {
                pane: new,
                what: What::Shell
            }
        ]
    );
    assert!(app.session_in(new).is_none());
    assert_eq!(app.session_in(PaneId(0)), Some(&sid('a')));
}

#[test]
fn prefix_x_closes_view_but_not_session() {
    let mut app = app_with_one_session();
    app.layout.split(PaneId(0), SplitDir::SideBySide).unwrap();
    app.layout.move_focus(
        weavr_types::Direction::Left,
        weavr_types::Rect {
            x: 0,
            y: 0,
            width: 100,
            height: 30,
        },
    );
    let effects = app.on_keys(b"\x02x", AREA);
    assert_eq!(effects, vec![Effect::SaveLayout]);
    assert!(app.sessions.contains_key(&sid('a')));
    assert!(app.session_in(PaneId(0)).is_none());
}

#[test]
fn enter_in_an_empty_pane_starts_a_shell() {
    let mut app = App::new(PathBuf::from("C:/proje"), Layout::new(None), Vec::new());
    assert_eq!(app.on_keys(b"x", AREA), vec![]);
    assert_eq!(
        app.on_keys(b"\r", AREA),
        vec![Effect::Start {
            pane: PaneId(0),
            what: What::Shell
        }]
    );
}

#[test]
fn terminate_asks_for_confirmation() {
    let mut app = app_with_one_session();
    assert_eq!(app.on_keys(b"\x02X", AREA), vec![]);
    assert_eq!(app.on_keys(b"\r", AREA), vec![], "Enter alone keeps it");
    assert!(app.overlay.is_none());
    app.on_keys(b"\x02X", AREA);
    assert_eq!(
        app.on_keys(b"\x1b[B\r", AREA),
        vec![Effect::Terminate { session: sid('a') }]
    );
}

#[test]
fn the_menu_of_an_ended_terminal_does_not_say_that_it_runs() {
    let mut app = app_with_one_session();
    let text = |app: &App| {
        let Overlay::Panel(menu) = app.pane_menu(app.focused_pane().unwrap(), (30, 3)) else {
            panic!("no menu")
        };
        assert!(!menu.title.is_empty(), "it says whose menu it is");
        menu.items.last().unwrap().label.clone() + &menu.items[menu.items.len() - 2].label
    };
    assert!(text(&app).contains("its terminal keeps running"));
    let id = app.session_in(app.focused_pane().unwrap()).unwrap().clone();
    app.on_ended(&id, Some(0));
    let said = text(&app);
    assert!(
        said.contains("Close the pane") && !said.contains("running"),
        "{said}"
    );
}

#[test]
fn detach_quits_and_help_toggles() {
    let mut app = app_with_one_session();
    assert_eq!(app.on_keys(b"\x02?", AREA), vec![]);
    assert!(app.help);
    assert_eq!(app.on_keys(b"q", AREA), vec![]);
    assert!(app.help, "another key does nothing");
    assert_eq!(app.on_keys(b"\x02?", AREA), vec![]);
    assert!(!app.help);
    assert_eq!(app.on_keys(b"\x02d", AREA), vec![Effect::Quit]);
}

#[test]
fn ended_sessions_get_no_input() {
    let mut app = app_with_one_session();
    app.on_ended(&sid('a'), Some(3));
    assert_eq!(app.on_keys(b"ls\r", AREA), vec![]);
}

#[test]
fn sessions_are_fitted_to_their_panes_once() {
    let mut app = app_with_one_session();
    let first = app.fit_sessions(AREA);
    assert!(
        matches!(first.as_slice(), [Effect::Resize { .. }]),
        "{first:?}"
    );
    assert!(app.fit_sessions(AREA).is_empty());
}

#[test]
fn snapshot_replaces_the_screen() {
    let mut app = app_with_one_session();
    app.on_output(&sid('a'), b"eski");
    app.on_snapshot(&sid('a'), b"\x1b[H\x1b[Jyeni");
    let text = app.sessions[&sid('a')].parser.screen().contents();
    assert!(text.contains("yeni") && !text.contains("eski"), "{text}");
}

// --- mouse (session-3) ---

use super::super::hits::{Target, pane_buttons};
use super::super::keys::{MouseButton, MouseEvent, MouseKind};

fn ev(kind: MouseKind, col: u16, row: u16) -> MouseEvent {
    MouseEvent {
        kind,
        col,
        row,
        mods: 0,
    }
}
fn press(col: u16, row: u16) -> MouseEvent {
    ev(MouseKind::Press(MouseButton::Left), col, row)
}
fn drag(col: u16, row: u16) -> MouseEvent {
    ev(MouseKind::Drag(MouseButton::Left), col, row)
}
fn release(col: u16, row: u16) -> MouseEvent {
    ev(MouseKind::Release(MouseButton::Left), col, row)
}

/// One session in a pane split side by side with an empty pane: left (22,1,39,28), right (61,1,39,28).
fn split_app() -> (App, PaneId, PaneId) {
    let mut app = app_with_one_session();
    let left = app.focused_pane().unwrap();
    let right = app.layout.split(left, SplitDir::SideBySide).unwrap();
    app.fit_sessions(AREA);
    (app, left, right)
}

fn click(app: &mut App, col: u16, row: u16) -> Vec<Effect> {
    let mut effects = app.on_mouse(press(col, row), AREA);
    effects.extend(app.on_mouse(release(col, row), AREA));
    effects
}

fn center(r: Rect) -> (u16, u16) {
    (r.x + r.width / 2, r.y + r.height / 2)
}

#[test]
fn click_on_a_pane_moves_the_focus() {
    let (mut app, left, right) = split_app();
    assert_eq!(app.focused_pane(), Some(right));
    click(&mut app, 30, 11);
    assert_eq!(app.focused_pane(), Some(left));
    click(&mut app, 80, 11);
    assert_eq!(app.focused_pane(), Some(right));
}

/// Where `target` is drawn.
fn place(app: &App, target: Target) -> Rect {
    app.targets(AREA)
        .into_iter()
        .find(|(_, t)| *t == target)
        .unwrap_or_else(|| panic!("{target:?} is not shown"))
        .0
}

fn click_on(app: &mut App, target: Target) -> Vec<Effect> {
    let (col, row) = center(place(app, target));
    click(app, col, row)
}

#[test]
fn click_on_a_tab_switches_and_the_new_tab_button_opens_one() {
    let (mut app, _, _) = split_app();
    assert_eq!(place(&app, Target::Tab(0)).y, 0, "tabs are above the panes");
    click_on(&mut app, Target::NewTab);
    let effects = app.on_keys(b"\r", AREA);
    assert_eq!(app.layout.tabs.len(), 2);
    assert!(effects.iter().any(|e| matches!(e, Effect::Start { .. })));
    assert_eq!(app.layout.active_tab, 1);
    click_on(&mut app, Target::Tab(0));
    assert_eq!(app.layout.active_tab, 0);
}

#[test]
fn pane_buttons_open_the_menu_and_close_that_pane() {
    let (mut app, left, _) = split_app();
    let rect = |app: &App, i: usize| {
        view_rect(
            pane_rects(
                app.layout.active().unwrap(),
                model_rect(panes_area(AREA, false)),
            )[i]
                .1,
        )
    };
    let buttons = pane_buttons(rect(&app, 0), left, &app.labels);
    assert_eq!(
        buttons.iter().map(|(_, t)| *t).collect::<Vec<_>>(),
        vec![Target::PaneMenu(left), Target::ClosePane(left)]
    );
    // The pane has no buttons until it has the keyboard.
    let (col, row) = center(buttons[1].0);
    assert!(click(&mut app, col, row).is_empty());
    assert_eq!((app.focused_pane(), count(&app)), (Some(left), 2));
    let (col, row) = center(buttons[0].0);
    assert!(click(&mut app, col, row).is_empty());
    assert_eq!(menu(&app).items[0].action, Action::Paste(sid('a')));
    assert_eq!(
        menu(&app).at,
        Some((buttons[0].0.x, buttons[0].0.y + 1)),
        "under its button"
    );
    app.on_keys(b"\x1b", AREA);
    app.on_idle(AREA);
    assert!(app.overlay.is_none());
    click(&mut app, col, row);
    let effects = choose(&mut app, &Action::SplitStacked(left));
    assert!(
        effects.iter().any(|e| matches!(e, Effect::Start { .. })),
        "split stacked starts a shell"
    );
    assert_eq!(count(&app), 3);
    // The left pane is now the top half; its close button closes it, its session lives on.
    app.focus(left);
    let close = pane_buttons(rect(&app, 0), left, &app.labels)[1].0;
    let (col, row) = center(close);
    click(&mut app, col, row);
    assert_eq!(count(&app), 2);
    assert!(
        app.sessions.contains_key(&sid('a')),
        "closing a pane keeps its session"
    );
}

fn count(app: &App) -> usize {
    pane_rects(
        app.layout.active().unwrap(),
        model_rect(panes_area(AREA, false)),
    )
    .len()
}

#[test]
fn dragging_a_border_resizes_and_saves_on_release() {
    let (mut app, _, _) = split_app();
    assert!(app.on_mouse(press(60, 11), AREA).is_empty());
    app.on_mouse(drag(75, 11), AREA);
    let rects = pane_rects(
        app.layout.active().unwrap(),
        model_rect(panes_area(AREA, false)),
    );
    assert_eq!(
        rects[0].1.x + rects[0].1.width - 1,
        75,
        "the left pane now ends at the mouse"
    );
    assert_eq!(
        app.on_mouse(release(75, 11), AREA),
        vec![Effect::SaveLayout]
    );
}

fn write_lines(app: &mut App, id: &SessionId, lines: &[&str]) {
    let text = lines.join("\r\n");
    app.on_output(id, text.as_bytes());
}

#[test]
fn drag_selects_only_inside_the_pane_and_copies_its_text() {
    let (mut app, left, _) = split_app();
    write_lines(
        &mut app,
        &sid('a'),
        &["birinci satir", "ikinci satir", "ucuncu"],
    );
    // Inner area of the left pane starts at (23, 2). Drag from "birinci" past the right pane.
    app.on_mouse(press(23, 2), AREA);
    app.on_mouse(drag(95, 3), AREA);
    let effects = app.on_mouse(release(95, 3), AREA);
    assert_eq!(
        effects,
        vec![Effect::Copy {
            text: "birinci satir\nikinci satir".into()
        }]
    );
    assert_eq!(app.focused_pane(), Some(left));
    let selection = app.selection.as_ref().unwrap();
    assert!(
        selection.cols_end() <= 37,
        "selection stays inside the pane"
    );
    assert!(matches!(app.notice, Some(Notice::Copied(26))));
    app.on_keys(b"x", AREA);
    assert!(
        app.selection.is_none() && app.notice.is_none(),
        "typing clears the selection"
    );
}

#[test]
fn click_without_drag_does_not_copy() {
    let (mut app, _, _) = split_app();
    write_lines(&mut app, &sid('a'), &["metin"]);
    let effects = click(&mut app, 24, 2);
    assert!(effects.is_empty(), "{effects:?}");
    assert!(app.selection.is_none());
}

#[test]
fn wheel_scrolls_history_and_typing_returns_to_live() {
    let (mut app, left, _) = split_app();
    let lines: Vec<String> = (0..100).map(|i| format!("satir {i}")).collect();
    let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
    write_lines(&mut app, &sid('a'), &refs);
    app.on_mouse(ev(MouseKind::WheelUp, 30, 10), AREA);
    app.on_mouse(ev(MouseKind::WheelUp, 30, 10), AREA);
    assert_eq!(app.sessions[&sid('a')].parser.screen().scrollback(), 6);
    app.on_mouse(ev(MouseKind::WheelDown, 30, 10), AREA);
    assert_eq!(app.sessions[&sid('a')].parser.screen().scrollback(), 3);
    app.layout.tabs[0].focus = left;
    let effects = app.on_keys(b"l", AREA);
    assert_eq!(app.sessions[&sid('a')].parser.screen().scrollback(), 0);
    assert_eq!(
        effects,
        vec![Effect::Input {
            session: sid('a'),
            bytes: b"l".to_vec()
        }]
    );
}

#[test]
fn wheel_in_a_full_screen_program_sends_arrow_keys() {
    let (mut app, _, _) = split_app();
    app.on_output(&sid('a'), b"\x1b[?1049h");
    let effects = app.on_mouse(ev(MouseKind::WheelDown, 30, 10), AREA);
    assert_eq!(
        effects,
        vec![Effect::Input {
            session: sid('a'),
            bytes: b"\x1b[B\x1b[B\x1b[B".to_vec()
        }]
    );
}

#[test]
fn a_program_that_wants_the_mouse_gets_it_in_pane_coordinates() {
    let (mut app, _, _) = split_app();
    app.on_output(&sid('a'), b"\x1b[?1002h\x1b[?1006h");
    // Inner area starts at (23, 2): screen (30, 5) is pane cell (7, 4), reported 1-based.
    let effects = app.on_mouse(press(30, 6), AREA);
    assert_eq!(
        effects,
        vec![Effect::Input {
            session: sid('a'),
            bytes: b"\x1b[<0;8;5M".to_vec()
        }]
    );
    let effects = app.on_mouse(drag(31, 6), AREA);
    assert_eq!(
        effects,
        vec![Effect::Input {
            session: sid('a'),
            bytes: b"\x1b[<32;9;5M".to_vec()
        }]
    );
    let effects = app.on_mouse(release(31, 6), AREA);
    assert_eq!(
        effects,
        vec![Effect::Input {
            session: sid('a'),
            bytes: b"\x1b[<0;9;5m".to_vec()
        }]
    );
    assert!(
        app.selection.is_none(),
        "no selection in a pane whose program owns the mouse"
    );
}

#[test]
fn default_mouse_encoding_and_press_only_mode() {
    let (mut app, _, _) = split_app();
    app.on_output(&sid('a'), b"\x1b[?9h");
    assert_eq!(
        app.on_mouse(press(30, 6), AREA),
        vec![Effect::Input {
            session: sid('a'),
            bytes: vec![0x1b, b'[', b'M', 32, 32 + 8, 32 + 5]
        }]
    );
    assert!(
        app.on_mouse(release(30, 6), AREA).is_empty(),
        "press-only mode drops releases"
    );
}

#[test]
fn a_tab_is_called_after_the_focused_session() {
    let (app, _, _) = split_app();
    assert_eq!(app.tab_label(0), "api");
    let (mut app, left, _) = split_app();
    app.layout.tabs[0].focus = left;
    assert_eq!(app.tab_label(0), "api");
}

#[test]
fn click_in_an_empty_pane_starts_a_shell_there() {
    let (mut app, _, right) = split_app();
    assert_eq!(click(&mut app, 80, 11), [], "beside what it offers");
    let effects = click(&mut app, 68, 4);
    assert_eq!(
        effects,
        vec![Effect::Start {
            pane: right,
            what: What::Shell
        }]
    );
}

#[test]
fn prefix_key_is_shown_as_waiting_for_a_command() {
    let (mut app, _, _) = split_app();
    assert!(!app.prefix_armed());
    app.on_keys(b"\x02", AREA);
    assert!(app.prefix_armed());
    app.on_keys(b"?", AREA);
    assert!(!app.prefix_armed() && app.help);
}

#[test]
fn a_lone_escape_reaches_the_session_when_flushed() {
    let (mut app, left, _) = split_app();
    app.layout.tabs[0].focus = left;
    assert!(app.on_keys(b"\x1b", AREA).is_empty());
    assert!(app.pending_input());
    assert_eq!(
        app.on_idle(AREA),
        vec![Effect::Input {
            session: sid('a'),
            bytes: vec![0x1b]
        }]
    );
    assert!(!app.pending_input());
}

#[test]
fn sessions_are_fitted_once_after_a_border_drag() {
    let (mut app, _, _) = split_app();
    app.on_mouse(press(60, 11), AREA);
    app.on_mouse(drag(75, 11), AREA);
    assert!(
        app.fit_sessions(AREA).is_empty(),
        "no resize while dragging"
    );
    app.on_mouse(release(75, 11), AREA);
    assert!(
        app.fit_sessions(AREA)
            .iter()
            .any(|e| matches!(e, Effect::Resize { session, cols: 52, .. } if *session == sid('a'))),
        "the session gets its new width on release"
    );
}

#[test]
fn the_output_of_an_ended_session_can_be_selected_and_copied() {
    let (mut app, _, _) = split_app();
    write_lines(&mut app, &sid('a'), &["hata: dosya yok"]);
    app.on_ended(&sid('a'), Some(1));
    app.on_mouse(press(23, 2), AREA);
    app.on_mouse(drag(27, 2), AREA);
    assert_eq!(
        app.on_mouse(release(27, 2), AREA),
        vec![Effect::Copy {
            text: "hata:".into()
        }]
    );
}

#[test]
fn copied_lines_have_no_trailing_spaces() {
    let (mut app, _, _) = split_app();
    write_lines(&mut app, &sid('a'), &["kisa", "iki  ", "son"]);
    app.on_mouse(press(23, 2), AREA);
    app.on_mouse(drag(50, 2), AREA);
    assert_eq!(
        app.on_mouse(release(50, 2), AREA),
        vec![Effect::Copy {
            text: "kisa".into()
        }],
        "one row selected past its end"
    );
    app.on_mouse(press(23, 2), AREA);
    app.on_mouse(drag(50, 3), AREA);
    assert_eq!(
        app.on_mouse(release(50, 3), AREA),
        vec![Effect::Copy {
            text: "kisa\niki".into()
        }]
    );
}

fn right(col: u16, row: u16) -> MouseEvent {
    ev(MouseKind::Press(MouseButton::Right), col, row)
}

fn menu(app: &App) -> &overlay::Panel {
    match &app.overlay {
        Some(Overlay::Panel(panel)) => panel,
        other => panic!("no menu: {other:?}"),
    }
}

/// Clicks the item of the open menu that does `action`.
fn choose(app: &mut App, action: &Action) -> Vec<Effect> {
    let panel = menu(app);
    let index = panel.items.iter().position(|i| i.action == *action);
    let index = index.unwrap_or_else(|| panic!("no {action:?} in {panel:?}"));
    let rects = panel.rects(app.window_area(AREA));
    let (col, row) = center(rects.items[index].0);
    app.a_while_later(AREA);
    click(app, col, row)
}

#[test]
fn right_click_opens_the_panes_menu_with_paste_first() {
    let (mut app, left, _) = split_app();
    assert!(app.on_mouse(right(30, 6), AREA).is_empty());
    assert_eq!(app.focused_pane(), Some(left));
    assert_eq!(menu(&app).items[0].action, Action::Paste(sid('a')));
    assert_eq!(
        choose(&mut app, &Action::Paste(sid('a'))),
        vec![Effect::Paste { session: sid('a') }]
    );
    assert!(app.overlay.is_none());
}

#[test]
fn nothing_typed_reaches_the_session_while_a_menu_is_open() {
    let (mut app, left, _) = split_app();
    app.layout.tabs[0].focus = left;
    // The command key and more input in one read: the rest already belongs to the menu.
    assert!(app.on_keys(b"\x02mrm -rf\x1b[B", AREA).is_empty());
    assert_eq!(menu(&app).selected, 1);
    assert!(app.on_keys(b"\x02c", AREA).is_empty(), "no commands either");
    assert_eq!(app.layout.tabs.len(), 1);
    assert!(app.on_keys(b"\x1b", AREA).is_empty());
    assert!(app.on_idle(AREA).is_empty());
    assert!(app.overlay.is_none(), "Esc closes it");
    assert_eq!(
        app.on_keys(b"x", AREA),
        vec![Effect::Input {
            session: sid('a'),
            bytes: b"x".to_vec()
        }]
    );
}

#[test]
fn a_click_outside_closes_the_menu_and_does_nothing_else() {
    let (mut app, left, _) = split_app();
    app.on_mouse(right(30, 6), AREA);
    assert!(click(&mut app, 90, 20).is_empty());
    assert!(app.overlay.is_none());
    assert_eq!(app.focused_pane(), Some(left), "the click only closed it");
}

#[test]
fn a_program_with_the_mouse_gets_right_clicks_but_its_border_opens_the_menu() {
    let (mut app, _, _) = split_app();
    app.on_output(&sid('a'), b"\x1b[?1000h\x1b[?1006h");
    assert!(matches!(
        app.on_mouse(right(30, 6), AREA).as_slice(),
        [Effect::Input { .. }]
    ));
    assert!(app.overlay.is_none());
    app.on_mouse(ev(MouseKind::Release(MouseButton::Right), 30, 6), AREA);
    assert!(app.on_mouse(right(30, 1), AREA).is_empty());
    assert!(app.overlay.is_some());
}

#[test]
fn right_click_opens_the_menu_over_an_agent_that_has_the_mouse() {
    let (mut app, _, _) = split_app();
    app.on_output(&sid('a'), b"\x1b[?1000h\x1b[?1006h");
    let idle = weavr_types::Stage::Idle;
    app.agents.observe(vec![super::super::watch::Sample {
        session: sid('a').to_string(),
        workspace: "proje".into(),
        stage: Some(idle),
        ..Default::default()
    }]);
    assert!(app.on_mouse(right(30, 6), AREA).is_empty());
    assert_eq!(menu(&app).items[0].action, Action::Paste(sid('a')));
    // Its other clicks still reach it.
    app.overlay = None;
    app.a_while_later(AREA);
    assert!(matches!(
        app.on_mouse(press(30, 6), AREA).as_slice(),
        [Effect::Input { .. }]
    ));
}

#[test]
fn a_tab_is_ended_with_its_sessions_from_its_menu_after_a_question() {
    let (mut app, _, second) = split_app();
    app.add_session(sid('b'), "web".into(), 40, 24);
    app.layout.assign(second, sid('b'));
    let (col, row) = center(place(&app, Target::Tab(0)));
    app.on_mouse(right(col, row), AREA);
    let both = vec![sid('a'), sid('b')];
    assert!(choose(&mut app, &Action::AskTerminateTab(0)).is_empty());
    let lines = menu(&app).lines.join(" ");
    assert!(lines.contains("api") && lines.contains("web"), "{lines}");
    assert_eq!(
        menu(&app).items[menu(&app).selected].action,
        Action::Dismiss
    );
    assert_eq!(
        choose(&mut app, &Action::TerminateTab(0, both)),
        vec![
            Effect::Terminate { session: sid('a') },
            Effect::Terminate { session: sid('b') },
            Effect::SaveLayout
        ]
    );
    assert!(app.layout.tabs.is_empty());
}

#[test]
fn a_tab_that_changed_meanwhile_is_not_ended() {
    let (mut app, _, _) = split_app();
    app.act(Action::AskTerminateTab(0), AREA, &mut Vec::new());
    app.layout.new_tab("yeni");
    app.layout.close_tab(0);
    let effects = choose(&mut app, &Action::TerminateTab(0, vec![sid('a')]));
    assert!(effects.is_empty(), "{effects:?}");
    assert_eq!(app.layout.tabs.len(), 1);
}

#[test]
fn a_tab_is_shared_from_its_menu() {
    let (mut app, left, _) = split_app();
    app.layout.tabs[0].focus = left;
    let (col, row) = center(place(&app, Target::Tab(0)));
    app.on_mouse(right(col, row), AREA);
    let share = menu(&app).items.iter().find_map(|i| match &i.action {
        Action::OpenShare(places) => Some(places[0].1.clone()),
        _ => None,
    });
    assert_eq!(share.as_deref(), Some("api"));
}

#[test]
fn a_tab_is_renamed_and_closed_from_its_menu() {
    let (mut app, _, _) = split_app();
    let open = |app: &mut App| {
        let (col, row) = center(place(app, Target::Tab(0)));
        app.on_mouse(ev(MouseKind::Press(MouseButton::Right), col, row), AREA);
    };
    open(&mut app);
    choose(&mut app, &Action::RenameTab(0));
    assert_eq!(
        app.on_keys("ön yüz\r".as_bytes(), AREA),
        vec![Effect::SaveLayout, renamed('a', "ön-yüz")]
    );
    assert_eq!(app.tab_label(0), "ön yüz");
    open(&mut app);
    assert_eq!(
        choose(&mut app, &Action::CloseTab(0)),
        vec![Effect::SaveLayout]
    );
    assert!(app.layout.tabs.is_empty());
    assert_eq!(app.hidden_sessions(), vec![sid('a')], "its session runs on");
}

fn rename_tab(app: &mut App, name: &str) -> Vec<Effect> {
    app.act(Action::RenameTab(0), AREA, &mut Vec::new());
    app.on_keys(format!("{name}\r").as_bytes(), AREA)
}

fn renamed(session: char, alias: &str) -> Effect {
    Effect::RenameSession {
        session: sid(session),
        alias: alias.into(),
    }
}

/// Teammates see the terminal's name, never the tab's: naming the tab names both.
#[test]
fn a_tab_with_one_terminal_names_that_terminal_too() {
    let mut app = app_with_one_session();
    assert_eq!(
        rename_tab(&mut app, "ön yüz @web/1"),
        vec![Effect::SaveLayout, renamed('a', "ön-yüz-web-1")]
    );
    assert_eq!(app.tab_label(0), "ön yüz @web/1");
    // Nothing of it can be a name: the tab has it, the terminal keeps its own.
    app.layout.tabs[0].title = None;
    assert_eq!(rename_tab(&mut app, "@ /"), vec![Effect::SaveLayout]);
}

/// With several terminals only those nobody named follow the tab, each with its own name.
#[test]
fn a_tab_with_several_terminals_names_those_nobody_named() {
    let (mut app, _, right) = split_app();
    let shell = weavr_types::default_name().to_string();
    app.assign(right, sid('b'), format!("{shell}-2"), 40, 20);
    let more = app.layout.split(right, SplitDir::Stacked).unwrap();
    app.assign(more, sid('c'), shell, 40, 20);
    assert_eq!(
        rename_tab(&mut app, "Arka"),
        vec![
            Effect::SaveLayout,
            renamed('b', "Arka"),
            renamed('c', "Arka-2")
        ],
        "`api` was named by its owner"
    );
    app.assign(right, sid('b'), "Arka".into(), 40, 20);
    app.assign(more, sid('c'), "Arka-2".into(), 40, 20);
    assert_eq!(
        rename_tab(&mut app, "\x7f\x7f\x7f\x7fOrta"),
        vec![
            Effect::SaveLayout,
            renamed('b', "Orta"),
            renamed('c', "Orta-2")
        ],
        "names that came from the tab follow it"
    );
}

#[test]
fn a_new_terminal_in_a_named_tab_is_named_after_it() {
    let (mut app, left, right) = split_app();
    assert_eq!(app.name_for(right), None);
    app.layout.tabs[0].title = Some("Arka uç".into());
    assert_eq!(app.name_for(right).as_deref(), Some("Arka-uç"));
    app.assign(left, sid('a'), "Arka-uç".into(), 40, 20);
    assert_eq!(app.name_for(right).as_deref(), Some("Arka-uç-2"));
}

#[test]
fn a_session_name_that_is_not_allowed_keeps_the_window_open() {
    let (mut app, left, _) = split_app();
    app.layout.tabs[0].focus = left;
    app.act(Action::RenameSession(sid('a')), AREA, &mut Vec::new());
    assert!(app.on_keys(b"\x1b[F x\r", AREA).is_empty());
    let Some(Overlay::Input(input)) = &app.overlay else {
        panic!("closed")
    };
    assert!(input.error.is_some());
    assert_eq!(
        app.on_keys(b"\x7f\x7f2\r", AREA),
        vec![Effect::RenameSession {
            session: sid('a'),
            alias: "api2".into()
        }]
    );
    assert!(app.overlay.is_none());
}

/// `session-5` K-2: the field opens with what is there; an empty one takes it back.
#[test]
fn a_session_is_described_from_its_menu() {
    let (mut app, left, _) = split_app();
    app.layout.tabs[0].focus = left;
    app.descriptions.insert(sid('a'), "Ödeme".into());
    app.overlay = Some(app.pane_menu(left, (5, 5)));
    assert!(choose(&mut app, &Action::DescribeSession(sid('a'))).is_empty());
    let said = |description: &str| {
        vec![Effect::DescribeSession {
            session: sid('a'),
            description: description.into(),
        }]
    };
    assert_eq!(
        app.on_keys("\x1b[F servisi\r".as_bytes(), AREA),
        said("Ödeme servisi")
    );
    assert!(app.overlay.is_none());

    let open = |app: &mut App| {
        app.act(Action::DescribeSession(sid('a')), AREA, &mut Vec::new());
    };
    open(&mut app);
    assert!(
        app.on_keys(format!("{}\r", "x".repeat(161)).as_bytes(), AREA)
            .is_empty()
    );
    let Some(Overlay::Input(input)) = &app.overlay else {
        panic!("closed")
    };
    assert!(input.error.is_some());
    app.overlay = None;
    open(&mut app);
    assert_eq!(app.on_keys(b"\x7f\x7f\x7f\x7f\x7f\r", AREA), said(""));
}

fn with_workspaces(app: &mut App, paths: &[&str]) {
    app.set_workspaces(
        paths
            .iter()
            .map(|p| Workspace {
                path: PathBuf::from(p),
                title: None,
                place: None,
            })
            .collect(),
    );
}

#[test]
fn workspaces_are_listed_by_name_and_same_names_are_told_apart() {
    let (mut app, _, _) = split_app();
    with_workspaces(&mut app, &["C:/z/web", "C:/proje", "C:/a/web", "C:/Api"]);
    let names: Vec<String> = (0..4).map(|i| app.workspace_name(i)).collect();
    assert_eq!(names, vec!["Api", "proje", "web (a)", "web (z)"]);
    assert_eq!(app.open_workspace(), 1);
    with_workspaces(&mut app, &["C:/Api"]);
    assert_eq!(app.workspaces().len(), 2, "the open one is always listed");
}

#[test]
fn a_click_on_a_workspace_opens_it_and_its_own_row_does_nothing() {
    let (mut app, _, _) = split_app();
    with_workspaces(&mut app, &["C:/proje", "C:/web"]);
    assert!(click_on(&mut app, Target::Workspace(0)).is_empty());
    assert_eq!(
        click_on(&mut app, Target::Workspace(1)),
        vec![Effect::OpenWorkspace {
            path: "C:/web".into()
        }]
    );
    app.switch("C:/web".into(), Layout::new(Some(sid('b'))));
    app.add_session(sid('b'), "web".into(), 80, 24);
    assert_eq!(app.open_workspace(), 1);
    assert!(!app.sessions.contains_key(&sid('a')));
    assert!(
        matches!(app.fit_sessions(AREA).as_slice(), [Effect::Resize { session, .. }] if *session == sid('b'))
    );
}

#[test]
fn the_only_workspace_cannot_be_taken_off_the_list() {
    let (mut app, _, _) = split_app();
    let forget = Action::ForgetWorkspace("C:/proje".into());
    let has = |app: &App| menu(app).items.iter().any(|i| i.action == forget);
    let (col, row) = center(place(&app, Target::Workspace(0)));
    app.on_mouse(ev(MouseKind::Press(MouseButton::Right), col, row), AREA);
    assert!(!has(&app));
    app.overlay = None;
    app.a_while_later(AREA);
    with_workspaces(&mut app, &["C:/proje", "C:/web"]);
    app.on_mouse(ev(MouseKind::Press(MouseButton::Right), col, row), AREA);
    assert!(has(&app));
}

#[test]
fn a_folder_that_does_not_exist_keeps_the_window_open() {
    let (mut app, _, _) = split_app();
    click_on(&mut app, Target::NewWorkspace);
    let effects = app.on_keys(b"yok\r", AREA);
    let [Effect::OpenFolder { text }] = effects.as_slice() else {
        panic!("{effects:?}")
    };
    assert!(text.ends_with("yok"), "{text}");
    app.input_error("no such folder".into());
    assert!(matches!(
        &app.overlay,
        Some(Overlay::Input(i)) if i.error.as_deref() == Some("no such folder")
    ));
}

fn folder_field(app: &App) -> &Input {
    let Some(Overlay::Input(input)) = &app.overlay else {
        panic!("{:?}", app.overlay)
    };
    input
}

fn open_folder_field(app: &mut App) {
    let effects = click_on(app, Target::NewWorkspace);
    assert!(effects.contains(&Effect::FindProjects), "{effects:?}");
    let projects = ["C:/kod/api", "C:/kod/web", "C:/proje"];
    app.projects_found(projects.map(PathBuf::from).to_vec(), None);
    app.a_while_later(AREA);
}

#[test]
fn a_typed_path_still_opens_with_projects_listed() {
    let (mut app, _, _) = split_app();
    open_folder_field(&mut app);
    let effects = app.on_keys(b"api\r", AREA);
    let [Effect::OpenFolder { text }] = effects.as_slice() else {
        panic!("{effects:?}")
    };
    assert!(text.ends_with("api") && text != "C:/kod/api", "{text}");
    app.on_keys(b"\x1b", AREA);
    app.on_idle(AREA);
    assert_eq!(app.overlay, None);
    // A search that ends after the window closed opens nothing.
    app.projects_found(vec!["C:/kod/api".into()], None);
    assert_eq!(app.overlay, None);
}

#[test]
fn a_project_is_opened_with_the_arrows_or_a_click() {
    let (mut app, _, _) = split_app();
    open_folder_field(&mut app);
    let open = |path: &str| vec![Effect::OpenFolder { text: path.into() }];
    // The open workspace is not offered: the second row down is the other project.
    assert_eq!(app.on_keys(b"\x1b[B\x1b[B\r", AREA), open("C:/kod/web"));

    let screen = drawn(&app);
    let row = screen.iter().position(|l| l.contains("web  ")).unwrap();
    let col = screen[row].split("web  ").next().unwrap().chars().count();
    let at = (col as u16, row as u16);
    let effects = app.on_mouse(ev(MouseKind::Press(MouseButton::Left), at.0, at.1), AREA);
    assert_eq!(effects, open("C:/kod/web"));
}

fn drawn(app: &App) -> Vec<String> {
    let backend = ratatui::backend::TestBackend::new(AREA.width, AREA.height);
    let mut terminal = ratatui::Terminal::new(backend).unwrap();
    let overlay = app.overlay.as_ref().unwrap();
    terminal
        .draw(|f| overlay.render(f, app.window_area(AREA), &app.theme))
        .unwrap();
    let cells = terminal.backend().buffer().content();
    cells
        .chunks(usize::from(AREA.width))
        .map(|row| row.iter().map(|c| c.symbol()).collect())
        .collect()
}

#[test]
fn a_click_goes_from_folder_to_folder_and_the_button_opens() {
    let (mut app, _, _) = split_app();
    open_folder_field(&mut app);
    let of = app.folder_wanted().unwrap();
    assert_eq!(app.folder_wanted(), None);
    let root = if cfg!(windows) { "D:/" } else { "/" };
    let see = |app: &mut App, of: &str, names: &[&str]| {
        let folder = |n: &&str| ((*n).to_owned(), PathBuf::from(format!("{of}{n}")));
        app.folder_seen(Inside {
            of: of.into(),
            up: Some(root.into()),
            folders: names.iter().map(folder).collect(),
            projects: Default::default(),
        });
    };
    see(&mut app, &of, &["shop-api", "shop-web"]);
    let click = |app: &mut App, text: &str| {
        let screen = drawn(app);
        let row = screen.iter().position(|l| l.contains(text)).unwrap();
        let col = screen[row].split(text).next().unwrap().chars().count();
        let press = ev(MouseKind::Press(MouseButton::Left), col as u16, row as u16);
        app.a_while_later(AREA);
        app.on_mouse(press, AREA)
    };
    assert_eq!(click(&mut app, "shop-web"), vec![]);
    let inside = folder_field(&app).value();
    assert!(
        inside.starts_with(&of) && inside.contains("shop-web"),
        "{inside}"
    );
    assert_eq!(app.folder_wanted(), Some(inside.clone()));
    see(&mut app, &inside, &["src"]);
    assert_eq!(click(&mut app, &format!("..  {root}")), vec![]);
    assert_eq!(folder_field(&app).value(), root);
    let open = app.texts.get("tui.input.folder_ok");
    let effects = click(&mut app, &open);
    assert_eq!(effects, vec![Effect::OpenFolder { text: root.into() }]);
}

#[test]
fn tab_asks_for_completion_and_a_late_answer_is_dropped() {
    let (mut app, _, _) = split_app();
    open_folder_field(&mut app);
    let effects = app.on_keys(b"we\t\r", AREA);
    let [Effect::CompleteFolder { text }] = effects.as_slice() else {
        panic!("{effects:?}")
    };
    let typed = text.clone();
    let done = |text: &str| Completion {
        text: text.into(),
        candidates: Vec::new(),
    };
    app.folder_completed("something else", done("C:/yanlis/"));
    assert_eq!(folder_field(&app).value(), typed);
    app.folder_completed(&typed, done("C:/dogru/"));
    assert_eq!(folder_field(&app).value(), "C:/dogru/");
}

#[test]
fn right_click_with_a_selection_copies_it_instead() {
    let (mut app, _, _) = split_app();
    write_lines(&mut app, &sid('a'), &["kopya metni"]);
    app.on_mouse(press(23, 2), AREA);
    app.on_mouse(drag(27, 2), AREA);
    app.on_mouse(release(27, 2), AREA);
    assert_eq!(
        app.on_mouse(right(30, 6), AREA),
        vec![Effect::Copy {
            text: "kopya".into()
        }]
    );
    assert!(
        app.selection.is_none(),
        "the selection is cleared after copying"
    );
}

#[test]
fn pasted_text_uses_enter_for_line_breaks_and_bracketed_paste_when_asked() {
    let (mut app, _, _) = split_app();
    assert_eq!(
        app.paste_bytes(&sid('a'), "bir\r\niki\nüç"),
        "bir\riki\rüç".as_bytes().to_vec()
    );
    app.on_output(&sid('a'), b"\x1b[?2004h");
    assert_eq!(
        app.paste_bytes(&sid('a'), "a\nb"),
        b"\x1b[200~a\rb\x1b[201~".to_vec()
    );
    assert_eq!(
        app.paste_bytes(&sid('a'), "x\x1b[201~y"),
        b"\x1b[200~x[201~y\x1b[201~".to_vec(),
        "a pasted end marker cannot end the paste early"
    );
}

#[test]
fn a_closed_panes_session_is_listed_and_a_click_brings_it_back() {
    let (mut app, left, right) = split_app();
    app.set_workspaces(Vec::new());
    app.assign(right, sid('b'), "web".into(), 40, 20);
    app.layout.tabs[0].focus = left;
    app.on_keys(b"\x02x", AREA);
    assert_eq!(app.hidden_sessions(), vec![sid('a')]);
    // Below what still has a pane.
    let effects = click_on(&mut app, Target::Terminal(1));
    assert!(effects.contains(&Effect::SaveLayout));
    assert!(app.hidden_sessions().is_empty());
    let shown = app.focused_pane().unwrap();
    assert_ne!(shown, right);
    assert_eq!((app.layout.tabs.len(), app.layout.active_tab), (2, 1));
    assert_eq!(app.session_in(shown), Some(&sid('a')));
}

#[test]
fn ended_sessions_are_not_listed_as_background() {
    let (mut app, left, _) = split_app();
    app.layout.tabs[0].focus = left;
    app.on_keys(b"\x02x", AREA);
    app.on_ended(&sid('a'), Some(0));
    assert!(app.hidden_sessions().is_empty());
}

fn click_at_time(app: &mut App, col: u16, row: u16, at: std::time::Instant) -> Vec<Effect> {
    let mut effects = app.on_mouse_at(press(col, row), AREA, at);
    effects.extend(app.on_mouse_at(release(col, row), AREA, at));
    effects
}

#[test]
fn double_click_copies_a_word_and_triple_click_the_line() {
    let (mut app, _, _) = split_app();
    write_lines(
        &mut app,
        &sid('a'),
        &["cd C:\\proje\\ön-yüz && ls", "(src/main.rs:12) tamam"],
    );
    let t0 = std::time::Instant::now();
    let ms = |n| t0 + std::time::Duration::from_millis(n);
    // Inner area starts at (23, 2); column 23 + 6 is inside "C:\proje\ön-yüz".
    assert!(click_at_time(&mut app, 29, 2, ms(0)).is_empty());
    assert_eq!(
        click_at_time(&mut app, 29, 2, ms(200)),
        vec![Effect::Copy {
            text: "C:\\proje\\ön-yüz".into()
        }]
    );
    assert_eq!(
        click_at_time(&mut app, 29, 2, ms(350)),
        vec![Effect::Copy {
            text: "cd C:\\proje\\ön-yüz && ls".into()
        }]
    );
    // Inside the parentheses the word stops at them.
    assert!(click_at_time(&mut app, 26, 3, ms(2000)).is_empty());
    assert_eq!(
        click_at_time(&mut app, 26, 3, ms(2100)),
        vec![Effect::Copy {
            text: "src/main.rs:12".into()
        }]
    );
}

#[test]
fn a_slow_second_click_is_a_new_single_click() {
    let (mut app, _, _) = split_app();
    write_lines(&mut app, &sid('a'), &["kelime"]);
    let t0 = std::time::Instant::now();
    assert!(click_at_time(&mut app, 24, 2, t0).is_empty());
    assert!(click_at_time(&mut app, 24, 2, t0 + std::time::Duration::from_millis(900)).is_empty());
    assert!(app.selection.is_none());
}

// --- review fixes (session-3) ---

#[test]
fn a_selection_does_not_survive_its_pane_shrinking() {
    let (mut app, _, _) = split_app();
    write_lines(
        &mut app,
        &sid('a'),
        &["uzun bir satir burada", "ikinci", "ucuncu"],
    );
    app.on_mouse(press(50, 2), AREA);
    app.on_mouse(drag(55, 4), AREA);
    app.on_mouse(release(55, 4), AREA);
    assert!(app.selection.is_some());
    let narrow = Rect { width: 60, ..AREA };
    app.fit_sessions(narrow);
    assert!(
        app.selection.is_none(),
        "a resize drops the selection of that session"
    );
    let effects = app.on_mouse(right(30, 6), narrow);
    assert!(effects.is_empty() && app.overlay.is_some(), "{effects:?}");
}

#[test]
fn selection_text_never_reads_outside_the_screen() {
    let (mut app, _, _) = split_app();
    write_lines(&mut app, &sid('a'), &["metin"]);
    app.selection = Some(Selection {
        session: sid('a'),
        inner: Rect::new(23, 1, 80, 40),
        anchor: (0, 60),
        head: (35, 70),
    });
    let _ = app.selection_text();
}

#[test]
fn a_double_click_on_blank_space_leaves_the_clipboard_alone() {
    let (mut app, _, _) = split_app();
    write_lines(&mut app, &sid('a'), &["a"]);
    let t0 = std::time::Instant::now();
    let ms = |n| t0 + std::time::Duration::from_millis(n);
    click_at_time(&mut app, 40, 11, ms(0));
    assert!(click_at_time(&mut app, 40, 11, ms(100)).is_empty());
    assert!(
        click_at_time(&mut app, 40, 11, ms(200)).is_empty(),
        "triple click on an empty line"
    );
    assert!(app.notice.is_none());
}

#[test]
fn clicks_are_timed_when_they_arrive_not_when_handled() {
    let (mut app, _, _) = split_app();
    write_lines(&mut app, &sid('a'), &["kelime"]);
    let t0 = std::time::Instant::now();
    app.on_keys_at(b"\x1b[<0;25;3M\x1b[<0;25;3m", AREA, t0);
    let effects = app.on_keys_at(
        b"\x1b[<0;25;3M\x1b[<0;25;3m",
        AREA,
        t0 + std::time::Duration::from_millis(150),
    );
    assert_eq!(
        effects,
        vec![Effect::Copy {
            text: "kelime".into()
        }]
    );
}

#[test]
fn a_waiting_escape_has_a_fixed_deadline() {
    let (mut app, _, _) = split_app();
    let t0 = std::time::Instant::now();
    assert!(app.escape_due().is_none());
    app.on_keys_at(b"\x1b", AREA, t0);
    let due = app.escape_due().unwrap();
    assert_eq!(due, t0 + ESCAPE_WAIT);
    app.on_output(&sid('a'), b"busy output");
    app.on_keys_at(b"", AREA, t0 + std::time::Duration::from_millis(10));
    assert_eq!(
        app.escape_due(),
        Some(due),
        "other activity does not move the deadline"
    );
    app.on_idle(AREA);
    assert!(app.escape_due().is_none());
}

#[test]
fn a_border_grabbed_on_either_side_follows_the_mouse_exactly() {
    for grab in [60, 61] {
        let (mut app, _, _) = split_app();
        app.on_mouse(press(grab, 11), AREA);
        app.on_mouse(drag(grab + 10, 11), AREA);
        app.on_mouse(release(grab + 10, 11), AREA);
        let rects = pane_rects(
            app.layout.active().unwrap(),
            model_rect(panes_area(AREA, false)),
        );
        assert_eq!(
            rects[1].1.x, 71,
            "grabbed at {grab}: the border moved 10 cells"
        );
    }
}

#[test]
fn a_selection_starting_on_the_right_half_of_a_wide_character_keeps_it() {
    let (mut app, _, _) = split_app();
    app.on_output(&sid('a'), "ab\u{4e2d}\u{6587}cd".as_bytes());
    // Columns: a=0 b=1, the first wide character takes 2-3, the second 4-5, c=6.
    app.on_mouse(press(23 + 3, 2), AREA);
    app.on_mouse(drag(23 + 6, 2), AREA);
    assert_eq!(
        app.on_mouse(release(23 + 6, 2), AREA),
        vec![Effect::Copy {
            text: "\u{4e2d}\u{6587}c".into()
        }]
    );
}

#[test]
fn right_click_does_not_copy_a_selection_that_is_no_longer_shown() {
    let (mut app, left, _) = split_app();
    write_lines(&mut app, &sid('a'), &["gizli metin"]);
    app.on_mouse(press(23, 2), AREA);
    app.on_mouse(drag(27, 2), AREA);
    app.on_mouse(release(27, 2), AREA);
    app.layout.tabs[0].focus = left;
    app.on_mouse(press(23, 2), AREA);
    app.on_mouse(drag(27, 2), AREA);
    app.on_mouse(release(27, 2), AREA);
    app.command(TuiCommand::ClosePane, AREA, &mut Vec::new());
    let effects = app.on_mouse(right(80, 11), AREA);
    assert!(
        !effects.iter().any(|e| matches!(e, Effect::Copy { .. })),
        "{effects:?}"
    );
}

#[test]
fn utf8_mouse_encoding_sends_large_coordinates_as_utf8() {
    let (mut app, _, _) = split_app();
    app.on_output(&sid('a'), b"\x1b[?1000h\x1b[?1005h");
    let narrow = MouseEvent {
        kind: MouseKind::Press(MouseButton::Left),
        col: 30,
        row: 5,
        mods: 0,
    };
    let bytes = encode_mouse(
        narrow,
        120,
        5,
        MouseProtocolMode::PressRelease,
        MouseProtocolEncoding::Utf8,
    )
    .unwrap();
    let text = String::from_utf8(bytes).expect("valid UTF-8");
    assert_eq!(
        text,
        format!(
            "\x1b[M{}{}{}",
            char::from(32),
            char::from_u32(32 + 121).unwrap(),
            char::from(32 + 6)
        )
    );
}

#[test]
fn x10_mode_gets_plain_presses_only() {
    let press = |kind, mods| MouseEvent {
        kind,
        col: 1,
        row: 1,
        mods,
    };
    let enc = |e| {
        encode_mouse(
            e,
            1,
            1,
            MouseProtocolMode::Press,
            MouseProtocolEncoding::Default,
        )
    };
    assert!(
        enc(press(MouseKind::WheelUp, 0)).is_none(),
        "X10 has no wheel"
    );
    assert_eq!(
        enc(press(MouseKind::Press(MouseButton::Left), 4)),
        Some(vec![0x1b, b'[', b'M', 32, 34, 34]),
        "X10 reports no modifiers"
    );
}

#[test]
fn a_session_is_attached_at_the_size_of_its_pane_in_any_tab() {
    let (mut app, _, _) = split_app();
    // The left pane (22,1,39,28) shows 37x26 inside its border.
    assert_eq!(app.view_size(&sid('a'), AREA), Some((37, 26)));
    let tab = app.layout.new_tab("2");
    app.layout.assign(tab, sid('b'));
    app.layout.active_tab = 0;
    assert_eq!(
        app.view_size(&sid('b'), AREA),
        Some((76, 26)),
        "a pane in another tab"
    );
    assert!(
        app.fit_sessions(AREA)
            .iter()
            .all(|e| !matches!(e, Effect::Resize { session, .. } if *session == sid('a'))),
        "no second resize for a session attached at its pane size"
    );
}

#[test]
fn sessions_from_elsewhere_are_listed_but_attached_only_when_brought_back() {
    let (mut app, _, _) = split_app();
    app.set_workspaces(Vec::new());
    app.add_unattached(sid('c'), "disari".into());
    assert_eq!(app.hidden_sessions(), vec![sid('c')]);
    assert!(
        !app.sessions.contains_key(&sid('c')),
        "not attached, so not resized"
    );
    assert_eq!(
        app.alias_of(&sid('c')),
        Some("disari"),
        "its name is known for the list"
    );
    let effects = click_on(&mut app, Target::Terminal(1));
    assert!(
        effects.contains(&Effect::Attach {
            session: sid('c'),
            alias: "disari".into()
        }),
        "{effects:?}"
    );
    assert!(app.hidden_sessions().is_empty());
    assert_eq!(app.session_in(app.focused_pane().unwrap()), Some(&sid('c')));
}

fn running(list: &[(char, &str)]) -> Vec<(SessionId, String)> {
    list.iter()
        .map(|(id, alias)| (sid(*id), (*alias).to_owned()))
        .collect()
}

/// A terminal opened from the browser, or with `weavr session start`, gets a tab of its own
/// and is brought to the front.
#[test]
fn a_session_started_elsewhere_opens_in_front_in_its_own_tab() {
    let (mut app, _, _) = split_app();
    let known = [('a', "api")];
    assert_eq!(app.sync_running(running(&known)), vec![]);
    let now = [('a', "api"), ('c', "yeni")];
    let effects = app.sync_running(running(&now));
    let attach = Effect::Attach {
        session: sid('c'),
        alias: "yeni".into(),
    };
    assert_eq!(effects, vec![attach, Effect::SaveLayout]);
    assert_eq!(app.layout.tabs.len(), 2);
    assert_eq!(app.session_in(app.focused_pane().unwrap()), Some(&sid('c')));
    assert!(app.hidden_sessions().is_empty());
    assert_eq!(app.sync_running(running(&now)), vec![], "only once");
}

/// What is typed must not land in a terminal that has just come to the front.
#[test]
fn a_new_tab_waits_behind_while_the_person_types_or_a_window_is_open() {
    let (mut app, _, _) = split_app();
    app.sync_running(running(&[('a', "api")]));
    app.on_keys(b"l", AREA);
    app.sync_running(running(&[('a', "api"), ('c', "yeni")]));
    assert_eq!((app.layout.tabs.len(), app.layout.active_tab), (2, 0));

    let (mut app, _, _) = split_app();
    app.sync_running(running(&[('a', "api")]));
    app.show_text("x".into());
    app.sync_running(running(&[('a', "api"), ('c', "yeni")]));
    assert_eq!((app.layout.tabs.len(), app.layout.active_tab), (2, 0));
}

/// Opening a workspace shows the tab that was open, with what was started meanwhile beside.
#[test]
fn what_was_started_while_the_interface_was_closed_has_a_tab_too() {
    let (mut app, _, _) = split_app();
    let effects = app.sync_running(running(&[('a', "api"), ('c', "yeni")]));
    assert_eq!(effects.len(), 2, "{effects:?}");
    assert_eq!((app.layout.tabs.len(), app.layout.active_tab), (2, 0));
}

#[test]
fn a_session_whose_pane_was_closed_stays_in_the_background_list() {
    let (mut app, left, _) = split_app();
    app.focus(left);
    app.command(TuiCommand::ClosePane, AREA, &mut Vec::new());
    let hidden = app.hidden_sessions();
    assert_eq!(hidden.len(), 1);
    // The interface was closed and opened again: only listed, not attached.
    app.sessions.remove(&hidden[0]);
    let effects = app.sync_running(running(&[('a', "api")]));
    assert_eq!((effects, app.layout.tabs.len()), (vec![], 1));
    assert_eq!(app.hidden_sessions(), hidden);
    app.sync_running(running(&[]));
    assert!(
        app.hidden_sessions().is_empty(),
        "ended ones leave the list"
    );
}
