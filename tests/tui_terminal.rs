//! `weavr workspace open` inside a real pseudo terminal (Windows). Stands in for the manual
//! check of PR-5: typing, splitting, leaving and reopening the same layout.
#![cfg(windows)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "support/screen.rs"]
mod screen;
mod support;

use std::path::Path;
use std::time::Duration;

use screen::*;
use support::terminal::Terminal;
use support::*;
use weavr_cli::tui::tree::sidebar_width;
use weavr_types::SESSION_MARKER_ENV;

fn open_in_terminal(home: &TestHome, work: &Path) -> Terminal {
    let work = work.display().to_string();
    run_in_terminal(home, home.path(), &["workspace", "open", &work], &[])
}

/// Leaves the interface; its sessions go on.
fn leave(view: &Terminal) {
    view.write_input(b"\x02d").unwrap();
    let left = view.wait_exit(Duration::from_secs(10)).is_some();
    assert!(left, "it is still open:\n{}", view.screen_text());
}

#[test]
fn tui_in_a_real_terminal_types_splits_detaches_and_reopens() {
    let home = TestHome::new();
    let work = home.path().join("proje");
    std::fs::create_dir_all(&work).unwrap();

    let view = open_in_terminal(&home, &work);
    let screen = || view.screen_text();
    assert!(
        wait_until(Duration::from_secs(20), || screen().contains("1 running")),
        "screen:\n{}",
        screen()
    );
    std::thread::sleep(Duration::from_secs(1));
    view.write_input("echo tuiden-gelen çğış\r".as_bytes())
        .unwrap();
    assert!(
        wait_until(Duration::from_secs(15), || screen()
            .matches("tuiden-gelen çğış")
            .count()
            >= 2),
        "screen:\n{}",
        screen()
    );

    view.write_input(b"\x02%").unwrap();
    assert!(
        wait_until(Duration::from_secs(20), || screen().contains("2 running")),
        "screen:\n{}",
        screen()
    );
    assert_eq!(home.sessions_json().len(), 2);

    view.write_input(b"\x02d").unwrap();
    assert!(
        view.wait_exit(Duration::from_secs(10)) == Some(0),
        "screen:\n{}",
        screen()
    );

    let again = open_in_terminal(&home, &work);
    let screen = || again.screen_text();
    assert!(
        wait_until(Duration::from_secs(20), || screen().contains("2 running")),
        "screen:\n{}",
        screen()
    );
    assert_eq!(
        home.sessions_json().len(),
        2,
        "reopening must not start new sessions"
    );
    leave(&again);
}

#[test]
fn mouse_clicks_split_open_tabs_and_leave_in_a_real_terminal() {
    use ratatui::layout::Rect;
    use weavr_cli::messages::Messages;
    use weavr_cli::tui::hits::{Labels, Target, status_button_rects};

    let home = TestHome::new();
    let work = home.path().join("fare");
    std::fs::create_dir_all(&work).unwrap();
    let view = open_in_terminal(&home, &work);
    let screen = || view.screen_text();
    assert!(
        wait_until(Duration::from_secs(20), || screen().contains("1 running")),
        "screen:\n{}",
        screen()
    );
    assert!(screen().contains("[Leave]"), "screen:\n{}", screen());
    std::thread::sleep(Duration::from_secs(1));

    // The terminal is 120x32. The pane is split from the menu behind its button.
    let labels = Labels::from_messages(&Messages::for_language("en"));
    let whole = Rect::new(0, 0, 120, 32);
    click_text(&view, "[≡]");
    click_text_when(&view, "Split side by side");
    assert!(
        wait_until(Duration::from_secs(20), || screen().contains("2 running")),
        "the menu splits the pane:\n{}",
        screen()
    );

    click_text(&view, "[+ New]");
    click_text_when(&view, "1  Shell");
    assert!(
        wait_until(Duration::from_secs(20), || screen().contains("3 running")),
        "clicking the new-tab button opens a tab:\n{}",
        screen()
    );

    // Mouse reports never reach the shell as typed text.
    view.write_input("echo fareden-sonra\r".as_bytes()).unwrap();
    assert!(
        wait_until(Duration::from_secs(15), || screen()
            .matches("fareden-sonra")
            .count()
            >= 2),
        "screen:\n{}",
        screen()
    );
    assert!(!screen().contains("[<0;"), "screen:\n{}", screen());

    let leave = status_button_rects(whole, &labels)
        .into_iter()
        .find(|(_, t)| *t == Target::Quit)
        .unwrap()
        .0;
    view.write_input(&click_at(leave.x + 1, leave.y)).unwrap();
    assert!(
        view.wait_exit(Duration::from_secs(10)) == Some(0),
        "clicking [Leave] leaves the interface:\n{}",
        screen()
    );
    assert_eq!(home.sessions_json().len(), 3, "the sessions keep running");
}

fn read_clipboard() -> String {
    use std::os::windows::process::CommandExt;
    let out = std::process::Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-Command",
            "[Console]::OutputEncoding=[Text.Encoding]::UTF8; Get-Clipboard -Raw",
        ])
        .creation_flags(0x0800_0000)
        .output()
        .unwrap();
    String::from_utf8(out.stdout)
        .unwrap()
        .trim_end_matches(['\r', '\n'])
        .to_owned()
}

/// The founder's report: selecting in one pane also selected the next one. Writes the real
/// clipboard, so it runs only on request (`-- --ignored`); the previous text is put back.
#[test]
#[ignore = "changes the user's clipboard"]
fn dragging_across_panes_copies_only_the_pane_where_it_started() {
    let home = TestHome::new();
    let work = home.path().join("secim");
    std::fs::create_dir_all(&work).unwrap();
    let view = open_in_terminal(&home, &work);
    let screen = || view.screen_text();
    assert!(wait_until(Duration::from_secs(20), || screen().contains("1 running")));
    std::thread::sleep(Duration::from_secs(1));
    view.write_input(b"\x02%").unwrap();
    assert!(wait_until(Duration::from_secs(20), || screen().contains("2 running")));
    std::thread::sleep(Duration::from_secs(1));
    // The left pane begins beside the column: click inside it, then type there.
    view.write_input(&click_at(40, 15)).unwrap();
    view.write_input(b"echo SOLPANEL-METNI\r").unwrap();
    let row_of_output = || {
        rows(&screen()).iter().position(|row| {
            row.chars()
                .skip(usize::from(sidebar_width(120)) + 1)
                .collect::<String>()
                .starts_with("SOLPANEL-METNI ")
        })
    };
    assert!(
        wait_until(Duration::from_secs(15), || row_of_output().is_some()),
        "{}",
        screen()
    );
    view.write_input(b"\x02%").unwrap(); // something different in the right pane's neighbourhood
    assert!(wait_until(Duration::from_secs(20), || screen().contains("3 running")));
    std::thread::sleep(Duration::from_secs(1));
    let row = u16::try_from(row_of_output().unwrap()).unwrap();

    let before = read_clipboard();
    let drag = format!(
        "\x1b[<0;24;{r}M\x1b[<32;60;{r}M\x1b[<32;110;{r}M\x1b[<0;110;{r}m",
        r = row + 1
    );
    view.write_input(drag.as_bytes()).unwrap();
    let copied = wait_until(Duration::from_secs(10), || {
        screen().contains("Copied 14 characters.")
    });
    if !copied {
        for (i, r) in rows(&screen()).iter().enumerate() {
            eprintln!("DBG {i:02} {r}");
        }
        eprintln!("DBG row={row} clipboard={:?}", read_clipboard());
    }
    let clipboard = read_clipboard();
    use std::io::Write;
    let mut restore = std::process::Command::new("clip.exe")
        .stdin(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let units: Vec<u8> = before.encode_utf16().flat_map(u16::to_le_bytes).collect();
    restore.stdin.take().unwrap().write_all(&units).unwrap();
    restore.wait().unwrap();
    view.write_input(b"\x02d").unwrap();
    let _ = view.wait_exit(Duration::from_secs(10));

    assert!(copied, "{}", screen());
    assert_eq!(clipboard, "SOLPANEL-METNI");
}

/// Right click pastes the clipboard into the pane. Writes the real clipboard, so it runs
/// only on request (`-- --ignored`); the previous text is put back.
#[test]
#[ignore = "changes the user's clipboard"]
fn right_click_pastes_the_clipboard_into_the_pane() {
    let home = TestHome::new();
    let work = home.path().join("sagtik");
    std::fs::create_dir_all(&work).unwrap();
    let view = open_in_terminal(&home, &work);
    let screen = || view.screen_text();
    assert!(wait_until(Duration::from_secs(20), || screen().contains("1 running")));
    std::thread::sleep(Duration::from_secs(1));

    let before = read_clipboard();
    let set = |text: &str| {
        use std::io::Write;
        let mut clip = std::process::Command::new("clip.exe")
            .stdin(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let units: Vec<u8> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
        clip.stdin.take().unwrap().write_all(&units).unwrap();
        clip.wait().unwrap();
    };
    set("echo SAGTIK-YAPISTIR\r\n");
    view.write_input(&right_click_at(60, 15)).unwrap();
    let menu = wait_until(Duration::from_secs(5), || screen().contains("Paste"));
    assert!(menu, "{}", screen());
    click_text(&view, "Paste");
    let pasted = wait_until(Duration::from_secs(15), || {
        screen().matches("SAGTIK-YAPISTIR").count() >= 2
    });
    set(&before);
    view.write_input(b"\x02d").unwrap();
    let _ = view.wait_exit(Duration::from_secs(10));
    assert!(pasted, "{}", screen());
}

#[test]
fn a_closed_pane_can_be_brought_back_from_the_sidebar() {
    let home = TestHome::new();
    let work = home.path().join("geri");
    std::fs::create_dir_all(&work).unwrap();
    let view = open_in_terminal(&home, &work);
    let screen = || view.screen_text();
    assert!(wait_until(Duration::from_secs(20), || screen().contains("1 running")));
    std::thread::sleep(Duration::from_secs(1));
    view.write_input(b"\x02%").unwrap();
    assert!(wait_until(Duration::from_secs(20), || screen().contains("2 running")));
    std::thread::sleep(Duration::from_secs(1));
    view.write_input("echo arka-plan-oturumu\r".as_bytes())
        .unwrap();
    assert!(wait_until(Duration::from_secs(15), || screen()
        .matches("arka-plan-oturumu")
        .count()
        >= 2));
    view.write_input(b"\x02x").unwrap();
    assert!(
        wait_until(Duration::from_secs(10), || !screen()
            .contains("arka-plan-oturumu")
            && screen().contains("· cmd-2")
            && screen().contains("2 running")),
        "it still runs, so it still counts:\n{}",
        screen()
    );
    click_text(&view, "· cmd-2");
    assert!(
        wait_until(Duration::from_secs(10), || screen().contains("2 running")
            && screen().matches("arka-plan-oturumu").count() >= 2),
        "the session comes back with its screen:\n{}",
        screen()
    );
    assert_eq!(home.sessions_json().len(), 2, "no new session was started");
    leave(&view);
}

#[test]
fn sessions_started_elsewhere_in_the_folder_have_a_tab() {
    let home = TestHome::new();
    let work = home.path().join("disari");
    std::fs::create_dir_all(&work).unwrap();
    let other = home.path().join("baska");
    std::fs::create_dir_all(&other).unwrap();
    let start = |name: &str, cwd: &std::path::Path| {
        let out = home.weavr(&[
            "session",
            "start",
            "--name",
            name,
            "--cwd",
            &cwd.display().to_string(),
        ]);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    start("cli-oturumu", &work);
    start("baska-klasor", &other);

    let view = open_in_terminal(&home, &work);
    let screen = || view.screen_text();
    assert!(
        wait_until(Duration::from_secs(20), || screen().contains("2 running")
            && screen().contains("2 cli-oturumu")),
        "{}",
        screen()
    );
    let all = rows(&screen());
    assert!(
        !all[0].contains("baska-klasor"),
        "only this folder's sessions have a tab:\n{}",
        screen()
    );
    // Each terminal has one row, those of the other folder below it.
    let left = |row: &String| row.chars().take(27).collect::<String>();
    let column = all[..29].iter().map(left);
    let listed: Vec<String> = column.filter(|row| row.contains('·')).collect();
    assert_eq!(listed.len(), 3, "{}", screen());
    assert!(listed[0].contains("baska-klasor"), "{listed:?}");
    leave(&view);
}

/// A second `weavr` opens a tab in the same workspace: that one is in front there, not here.
#[test]
fn a_line_arrives_whole_while_another_surface_opens_a_tab() {
    let home = TestHome::new();
    let work = home.path().join("iki-yuzey");
    std::fs::create_dir_all(&work).unwrap();
    let ready = |view: &Terminal, count: &str| {
        let seen = || view.screen_text().contains(count);
        let ready = wait_until(Duration::from_secs(20), seen);
        assert!(ready, "no {count}:\n{}", view.screen_text());
    };
    let first = open_in_terminal(&home, &work);
    ready(&first, "1 running");
    let second = open_in_terminal(&home, &work);
    ready(&second, "1 running");
    std::thread::sleep(Duration::from_secs(1));

    first.write_input(b"echo yarim-").unwrap();
    ready(&first, "yarim-");
    second.write_input(b"\x02c").unwrap();
    ready(&second, "2 running");
    ready(&first, "2 running");
    // The layout of the other one has arrived.
    std::thread::sleep(Duration::from_secs(3));
    first.write_input(b"satir\r").unwrap();
    let whole = || first.screen_text().matches("yarim-satir").count() >= 2;
    let whole = wait_until(Duration::from_secs(10), whole);
    assert!(whole, "{}", first.screen_text());
    leave(&second);
    leave(&first);
}

/// The other one changed a name, which nobody hears of. The new tab is refused for that, and
/// what was typed ahead is still for the new terminal.
#[test]
fn what_is_typed_ahead_goes_to_the_terminal_that_was_started() {
    let home = TestHome::new();
    let work = home.path().join("yeni-sekme");
    std::fs::create_dir_all(&work).unwrap();
    let ready = |view: &Terminal, text: &str| {
        let seen = || view.screen_text().contains(text);
        let ready = wait_until(Duration::from_secs(20), seen);
        assert!(ready, "no {text}:\n{}", view.screen_text());
    };
    let first = open_in_terminal(&home, &work);
    ready(&first, "1 running");
    let second = open_in_terminal(&home, &work);
    ready(&second, "1 running");
    std::thread::sleep(Duration::from_secs(1));
    second.write_input(b"\x02,").unwrap();
    std::thread::sleep(Duration::from_millis(600));
    second.write_input(b"\x15sunucu\r").unwrap();
    ready(&second, "1 sunucu");

    first.write_input(b"\x02c").unwrap();
    first.write_input(b"echo onden\r").unwrap();
    ready(&first, "1 sunucu");
    ready(&first, "2 running");
    std::thread::sleep(Duration::from_secs(2));
    // In front, and not the one that was there before.
    let text = first.screen_text();
    assert!(text.contains("2 cmd ") && text.contains("┏ cmd "), "{text}");
    assert!(text.matches("onden").count() >= 2, "{text}");
    leave(&second);
    leave(&first);
}

#[test]
fn reopening_a_workspace_brings_the_history_back_for_the_wheel() {
    let home = TestHome::new();
    let work = home.path().join("gecmis");
    std::fs::create_dir_all(&work).unwrap();
    let view = open_in_terminal(&home, &work);
    let screen = || view.screen_text();
    assert!(wait_until(Duration::from_secs(20), || screen().contains("1 running")));
    std::thread::sleep(Duration::from_secs(1));
    view.write_input(b"for /L %i in (1,1,80) do @echo satir-%i\r")
        .unwrap();
    assert!(
        wait_until(Duration::from_secs(20), || screen().contains("satir-80")),
        "{}",
        screen()
    );
    leave(&view);

    let again = open_in_terminal(&home, &work);
    let screen = || again.screen_text();
    assert!(
        wait_until(Duration::from_secs(20), || screen().contains("satir-80")),
        "{}",
        screen()
    );
    std::thread::sleep(Duration::from_millis(500));
    for _ in 0..25 {
        again.write_input(b"\x1b[<64;60;15M").unwrap();
    }
    assert!(
        wait_until(Duration::from_secs(10), || screen().contains("satir-2 ")),
        "the oldest lines are in the reopened pane's history:\n{}",
        screen()
    );
    // Scrolled back so that history and screen meet inside the pane: the numbered lines
    // must follow each other with no blank row between them.
    for _ in 0..25 {
        again.write_input(b"\x1b[<65;60;15M").unwrap();
    }
    std::thread::sleep(Duration::from_millis(300));
    again
        .write_input(b"\x1b[<64;60;15M\x1b[<64;60;15M\x1b[<64;60;15M")
        .unwrap();
    std::thread::sleep(Duration::from_millis(500));
    let pane: Vec<String> = rows(&screen())
        .iter()
        .map(|row| {
            row.chars()
                .skip(usize::from(sidebar_width(120)) + 1)
                .take(90)
                .collect::<String>()
                .trim()
                .to_owned()
        })
        .collect();
    let numbered: Vec<usize> = pane
        .iter()
        .enumerate()
        .filter(|(_, l)| l.starts_with("satir-"))
        .map(|(i, _)| i)
        .collect();
    assert!(numbered.len() > 3, "{pane:#?}");
    let (first, last) = (numbered[0], *numbered.last().unwrap());
    assert_eq!(
        last - first + 1,
        numbered.len(),
        "a gap between history and screen:\n{pane:#?}"
    );
    leave(&again);
}

#[test]
fn a_session_started_while_the_interface_is_open_comes_to_the_front() {
    let home = TestHome::new();
    let work = home.path().join("canli");
    std::fs::create_dir_all(&work).unwrap();
    let view = open_in_terminal(&home, &work);
    let screen = || view.screen_text();
    assert!(wait_until(Duration::from_secs(20), || screen().contains("1 running")));
    let out = home.weavr(&[
        "session",
        "start",
        "--name",
        "sonradan",
        "--cwd",
        &work.display().to_string(),
    ]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        wait_until(Duration::from_secs(10), || screen().contains("2 running")
            && screen().contains("┏ sonradan")),
        "{}",
        screen()
    );
    leave(&view);
}

#[test]
fn a_plain_weavr_opens_the_interface_and_workspaces_are_switched_with_the_mouse() {
    let home = TestHome::new();
    let first = home.path().join("birinci");
    let second = home.path().join("ikinci");
    std::fs::create_dir_all(&first).unwrap();
    std::fs::create_dir_all(&second).unwrap();
    let view = run_in_terminal(&home, &first, &[], &[]);
    let screen = || view.screen_text();
    let shows = |text: &str| {
        assert!(
            wait_until(Duration::from_secs(20), || screen().contains(text)),
            "no {text:?} in:\n{}",
            screen()
        );
    };
    shows("1 running");
    shows("► birinci");
    std::thread::sleep(Duration::from_secs(1));
    view.write_input(b"echo birinci-alan\r").unwrap();
    shows("birinci-alan");

    // A folder that is not there keeps the window open and says so.
    click_text(&view, "[+ Workspace]");
    shows("New workspace");
    view.write_input(b"yok\r").unwrap();
    shows("There is no such folder.");
    view.write_input(b"\x7f\x7f\x7fikinci\r").unwrap();
    shows("► ikinci");
    assert!(
        wait_until(Duration::from_secs(20), || home.sessions_json().len() == 2
            && screen().contains("1 running")),
        "{}",
        screen()
    );
    std::thread::sleep(Duration::from_secs(1));

    // Nothing typed into a menu reaches the shell; the tab gets the name typed in the window.
    let (col, row) = find(&screen(), "[+ New]").unwrap();
    view.write_input(&right_click_at(col - 4, row)).unwrap();
    shows("Rename the tab");
    view.write_input(b"exit\r").unwrap();
    std::thread::sleep(Duration::from_millis(500));
    view.write_input(&right_click_at(col - 4, row)).unwrap();
    shows("Rename the tab");
    click_text(&view, "Rename the tab");
    shows("Tab name");
    view.write_input("sunucu günlüğü\r".as_bytes()).unwrap();
    shows("sunucu günlüğü ");

    // Back to the first: its session never stopped and its screen comes back.
    click_text(&view, "  birinci");
    shows("► birinci");
    shows("birinci-alan");
    let running = |v: &serde_json::Value| v["state"] == "running";
    assert!(home.sessions_json().iter().filter(|s| running(s)).count() >= 2);

    // A workspace whose sessions run stays on the list, with the reason.
    let (col, row) = find(&screen(), "  ikinci").unwrap();
    view.write_input(&right_click_at(col + 3, row)).unwrap();
    shows("Take off the list");
    click_text(&view, "Take off the list");
    shows("Terminals still run in this workspace.");
    view.write_input(b"\r").unwrap();
    leave(&view);
}

#[test]
fn a_plain_weavr_inside_a_session_does_not_nest() {
    let home = TestHome::new();
    let view = run_in_terminal(&home, home.path(), &[], &[(SESSION_MARKER_ENV, "1")]);
    assert!(view.wait_exit(Duration::from_secs(10)) == Some(2));
    assert!(
        view.screen_text().contains("already inside Weavr"),
        "{}",
        view.screen_text()
    );
}

#[test]
fn a_plain_weavr_without_a_terminal_prints_the_help() {
    let home = TestHome::new();
    let out = home.weavr(&[]);
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("Usage: weavr"));
    assert!(!home.path().join("daemon.json").exists(), "nothing started");
}

/// A relay that knows one account: its login is confirmed once `confirmed` is set. The
/// address it gives has no scheme, so no browser opens. `hits` counts every request.
async fn small_relay(
    confirmed: std::sync::Arc<std::sync::atomic::AtomicBool>,
    hits: std::sync::Arc<std::sync::atomic::AtomicUsize>,
) -> String {
    use axum::Json;
    use axum::routing::{get, post};
    use serde_json::json;
    use std::sync::atomic::Ordering;
    use std::sync::{Arc, Mutex};
    let teams = Arc::new(Mutex::new(Vec::<serde_json::Value>::new()));
    let (listed, made) = (teams.clone(), teams);
    let app = axum::Router::new()
        .route(
            "/api/login/start",
            post(|| async {
                Json(json!({"login_id": "l1", "user_code": "ABCD-1234",
                    "verification_uri": "ornek.test/cihaz", "interval": 0, "expires_in": 60}))
            }),
        )
        .route(
            "/api/login/poll",
            post(move || async move {
                Json(if confirmed.load(Ordering::SeqCst) {
                    json!({"status": "done", "account_id": "acc_1", "login": "elif",
                        "device_id": "dev_1", "credential": "deneme"})
                } else {
                    json!({"status": "pending"})
                })
            }),
        )
        .route(
            "/api/teams",
            get(move || async move { Json(listed.lock().unwrap().clone()) }).post(
                move |Json(body): Json<serde_json::Value>| async move {
                    let team = json!({"id": "t1", "name": body["name"], "role": "owner"});
                    made.lock().unwrap().push(team.clone());
                    Json(team)
                },
            ),
        )
        .route(
            "/api/teams/t1/members",
            get(|| async { Json(json!([{"login": "elif", "role": "owner"}])) }),
        )
        .layer(axum::middleware::from_fn(
            move |request: axum::extract::Request, next: axum::middleware::Next| {
                hits.fetch_add(1, Ordering::SeqCst);
                next.run(request)
            },
        ));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await });
    format!("http://{address}")
}

#[tokio::test(flavor = "multi_thread")]
async fn a_team_is_connected_and_created_without_leaving_the_interface() {
    let confirmed = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let hits = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let server = small_relay(confirmed.clone(), hits.clone()).await;
    let steps = tokio::task::spawn_blocking(move || {
        let home = TestHome::new();
        let work = home.path().join("ekip");
        std::fs::create_dir_all(&work).unwrap();
        let credential = home.path().join("credential.test").display().to_string();
        let env = [
            ("WEAVR_SERVER", server.as_str()),
            ("WEAVR_CREDENTIAL_FILE", credential.as_str()),
        ];
        let view = run_in_terminal(&home, &work, &[], &env);
        let screen = || view.screen_text();
        let shows = |text: &str| {
            assert!(
                wait_until(Duration::from_secs(20), || screen().contains(text)),
                "no {text:?} in:\n{}",
                screen()
            );
        };
        shows("1 running");
        std::thread::sleep(Duration::from_secs(1));
        // Looking around, longer than the interface's own refresh, reaches no server
        // (WR-PRD-01).
        click_text(&view, "[Settings]");
        click_text_when(&view, "AI tools and");
        std::thread::sleep(Duration::from_millis(2500));
        view.write_input(b"\x1b").unwrap();
        std::thread::sleep(Duration::from_millis(300));
        click_text(&view, "Connect a team");
        shows("Connect with GitHub");
        std::thread::sleep(Duration::from_millis(2500));
        let seen = || hits.load(std::sync::atomic::Ordering::SeqCst);
        assert_eq!(seen(), 0, "local use asked the server for something");
        click_text(&view, "Connect with GitHub");
        shows("ABCD-1234");
        assert!(seen() > 0);
        // Giving up goes back to the start, and one can begin again.
        click_text(&view, "Stop waiting");
        click_text_when(&view, "Connect with GitHub");
        shows("ABCD-1234");
        // The wait goes on with the window closed, and the shell still answers meanwhile.
        view.write_input(b"\x1b").unwrap();
        std::thread::sleep(Duration::from_millis(300));
        view.write_input(b"echo beklerken-calisir\r").unwrap();
        assert!(
            wait_until(Duration::from_secs(10), || screen()
                .matches("beklerken-calisir")
                .count()
                >= 2),
            "{}",
            screen()
        );
        shows("Waiting for you");
        view.write_input(b"\x02t").unwrap();
        shows("ABCD-1234");
        confirmed.store(true, std::sync::atomic::Ordering::SeqCst);
        // The open window moves on by itself.
        click_text_when(&view, "Create a team");
        shows("Team name");
        view.write_input("Ödeme ekibi\r".as_bytes()).unwrap();
        shows("Ödeme ekibi");
        shows("@elif");
        shows("Invite a teammate");
        view.write_input(b"\x1b").unwrap();
        std::thread::sleep(Duration::from_millis(300));
        leave(&view);
    });
    steps.await.unwrap();
}

/// Logging in from a pane while the team window still offers to connect must not cost the new
/// account.
#[tokio::test(flavor = "multi_thread")]
async fn connecting_never_replaces_an_account_that_works() {
    let server = small_relay(Default::default(), Default::default()).await;
    let steps = tokio::task::spawn_blocking(move || {
        let home = TestHome::new();
        let work = home.path().join("hesap");
        std::fs::create_dir_all(&work).unwrap();
        let credential = home.path().join("credential.test");
        let credential_text = credential.display().to_string();
        let env = [
            ("WEAVR_SERVER", server.as_str()),
            ("WEAVR_CREDENTIAL_FILE", credential_text.as_str()),
        ];
        let view = run_in_terminal(&home, &work, &[], &env);
        click_text_when(&view, "Connect a team");
        assert!(wait_until(Duration::from_secs(20), || {
            view.screen_text().contains("Connect with GitHub")
        }));
        let account = serde_json::json!({"server": server, "account_id": "acc_1",
            "login": "elif", "device_id": "dev_1", "device_name": "pc"});
        std::fs::write(&credential, "deneme").unwrap();
        std::fs::write(home.path().join("account.json"), account.to_string()).unwrap();
        view.write_input(b"\r").unwrap();
        assert!(
            wait_until(Duration::from_secs(20), || view
                .screen_text()
                .contains("@elif ·")),
            "{}",
            view.screen_text()
        );
        assert_eq!(std::fs::read_to_string(&credential).unwrap(), "deneme");
        assert!(home.path().join("account.json").exists());
        view.write_input(b"\x1b").unwrap();
        std::thread::sleep(Duration::from_millis(300));
        leave(&view);
    });
    steps.await.unwrap();
}

#[test]
fn theme_and_language_are_chosen_in_settings_and_kept() {
    let home = TestHome::new();
    let work = home.path().join("ayar");
    std::fs::create_dir_all(&work).unwrap();
    // No language from the environment: the settings decide.
    let view = run_in_terminal(&home, &work, &[], &[("WEAVR_LANG", "")]);
    assert!(wait_until(Duration::from_secs(20), || {
        view.screen_text().contains("1 running")
    }));
    click_text(&view, "[Settings]");
    click_text_when(&view, "AI tools and");
    click_text_when(&view, "claude mcp add weavr -- weavr mcp");
    click_text_when(&view, "Back");
    // The colours are chosen from their list; a value without one changes where it stands.
    click_text_when(&view, "Automatic");
    click_text_when(&view, "Night");
    assert!(wait_until(Duration::from_secs(5), || {
        !view.screen_text().contains("High contrast")
    }));
    click_text(&view, "[Settings]");
    assert!(wait_until(Duration::from_secs(5), || {
        view.screen_text().contains("‹ Night ›")
    }));
    click_text_when(&view, "English");
    let turkish = |view: &Terminal| {
        assert!(
            wait_until(Duration::from_secs(20), || view
                .screen_text()
                .contains("[+ Çalışma alanı]")),
            "{}",
            view.screen_text()
        );
    };
    turkish(&view);
    view.write_input(b"\x1b").unwrap();
    std::thread::sleep(Duration::from_millis(300));
    leave(&view);
    let saved = std::fs::read_to_string(home.path().join("settings.json")).unwrap();
    assert!(saved.contains("night") && saved.contains("tr"), "{saved}");
    let again = run_in_terminal(&home, &work, &[], &[("WEAVR_LANG", "")]);
    turkish(&again);
    leave(&again);
}

#[test]
fn the_first_run_greets_once_and_leaves_the_keyboard_to_the_shell() {
    let home = TestHome::fresh();
    let work = home.path().join("proje");
    std::fs::create_dir_all(&work).unwrap();
    let see = |view: &Terminal, wanted: &str| {
        let seen = wait_until(Duration::from_secs(20), || {
            view.screen_text().contains(wanted)
        });
        assert!(seen, "never {wanted}:\n{}", view.screen_text());
    };
    let view = open_in_terminal(&home, &work);
    see(&view, "1 running");
    see(&view, "Welcome to Weavr");
    std::thread::sleep(Duration::from_secs(1));
    view.write_input(b"echo go-%OS%\r").unwrap();
    see(&view, "go-Windows_NT");
    see(&view, "Welcome to Weavr");
    click_text(&view, "[Got it]");
    let gone = || !view.screen_text().contains("Welcome to Weavr");
    assert!(wait_until(Duration::from_secs(5), gone));
    leave(&view);
    let view = open_in_terminal(&home, &work);
    see(&view, "go-Windows_NT");
    assert!(!view.screen_text().contains("Welcome to Weavr"));
    // A program that ended is replaced with one key.
    view.write_input(b"exit\r").unwrap();
    see(&view, "[Start again]");
    // An Enter in the same moment would have been meant for the program.
    std::thread::sleep(Duration::from_secs(1));
    view.write_input(b"\r").unwrap();
    see(&view, "1 running");
    leave(&view);
}

/// Nothing is told by colour alone: without any, bold, reversed and signs are left.
#[test]
fn no_color_draws_no_colour_and_keeps_everything_apart() {
    let home = TestHome::new();
    let work = home.path().join("renksiz");
    std::fs::create_dir_all(&work).unwrap();
    std::fs::write(home.path().join("settings.json"), r#"{"theme":"night"}"#).unwrap();
    let view = run_in_terminal(&home, &work, &[], &[("NO_COLOR", "1")]);
    let screen = || view.screen_text();
    assert!(wait_until(Duration::from_secs(20), || screen().contains("1 running")));
    view.write_input(b"\x02w").unwrap();
    assert!(
        wait_until(Duration::from_secs(10), || screen().contains("› renksiz")
            || screen().contains("›•renksiz")),
        "{}",
        screen()
    );
    let size = |n| std::num::NonZeroU16::new(n).unwrap();
    let mut parser = vt100::Parser::new(size(32), size(120), 0);
    parser.process(&view.snapshot());
    let drawn = parser.screen();
    let cell = |(col, row): (u16, u16)| drawn.cell(row, col).unwrap().clone();
    for row in 0..32 {
        for col in 0..120 {
            let cell = cell((col, row));
            let plain = vt100::Color::Default;
            assert_eq!(
                (cell.fgcolor(), cell.bgcolor()),
                (plain, plain),
                "{col},{row}"
            );
        }
    }
    let chosen = find(&screen(), "› renksiz").or_else(|| find(&screen(), "›•renksiz"));
    let chosen = cell(chosen.unwrap());
    let tab = cell(find(&screen(), " 1 cmd ").unwrap());
    assert!(chosen.inverse() && chosen.bold(), "the selected row");
    assert!(tab.inverse() && tab.bold(), "the open tab");
    assert!(screen().contains('┏'), "the focused pane");
    let saved = std::fs::read_to_string(home.path().join("settings.json")).unwrap();
    assert!(saved.contains("night"), "{saved}");
    view.write_input(b"\x1b").unwrap();
    std::thread::sleep(Duration::from_millis(300));
    leave(&view);
}

#[test]
fn an_agents_stage_is_followed_on_screen_and_the_bell_rings_when_it_finishes() {
    let home = TestHome::new();
    let work = home.path().join("proje");
    std::fs::create_dir_all(&work).unwrap();
    let agent = home.path().join("claude.exe");
    let fake = fake_agent();
    std::fs::copy(fake, &agent).unwrap();
    let view = open_in_terminal(&home, &work);
    assert!(wait_until(Duration::from_secs(20), || {
        view.screen_text().contains("1 running")
    }));
    let mut output = view.subscribe();
    let command = format!(
        "\"{}\" --fake-stages \"*~Pondering~(1s~-~thinking)|esc~to~interrupt\" \"~~⎿~okuyor|esc~to~interrupt\" \"Bitti.\"\r",
        agent.display()
    );
    view.write_input(command.as_bytes()).unwrap();
    for stage in ["· thinking", "· running a tool", "· finished"] {
        assert!(
            wait_until(Duration::from_secs(20), || view
                .screen_text()
                .contains(stage)),
            "never {stage}:\n{}",
            view.screen_text()
        );
    }
    let mut rang = false;
    while let Ok(bytes) = output.try_recv() {
        rang |= bytes.contains(&7);
    }
    assert!(rang, "the terminal's bell was never rung");
    view.write_input(b"\x02d").unwrap();
}

/// A turn that left a shell running has not finished until the shell ends.
#[test]
fn an_agent_whose_shell_still_runs_has_not_finished() {
    let home = TestHome::new();
    let work = home.path().join("proje");
    std::fs::create_dir_all(&work).unwrap();
    let agent = home.path().join("claude.exe");
    let fake = fake_agent();
    std::fs::copy(fake, &agent).unwrap();
    let view = open_in_terminal(&home, &work);
    let sees = |wanted: &str| {
        assert!(
            wait_until(Duration::from_secs(20), || view
                .screen_text()
                .contains(wanted)),
            "never {wanted}:\n{}",
            view.screen_text()
        );
    };
    sees("1 running");
    let mut output = view.subscribe();
    let mut rang = || {
        let mut rings = 0;
        while let Ok(bytes) = output.try_recv() {
            rings += bytes.iter().filter(|b| **b == 7).count();
        }
        rings
    };
    let row = "────────|❯~|────────|~~⏵⏵~auto~mode~on";
    let shell = format!("Bitti.|{row}~·~1~shell~·~↓~to~manage");
    let command = format!(
        "\"{}\" --fake-stages \"*~Pondering~(1s)|esc~to~interrupt\" \"{shell}\" \"{shell}\" \"Bitti.|{row}\"\r",
        agent.display()
    );
    view.write_input(command.as_bytes()).unwrap();
    sees("· background work");
    sees("└─ $ shell");
    assert_eq!(rang(), 0, "it has not finished yet");
    assert!(!view.screen_text().contains("· finished"));
    sees("· finished");
    assert!(!view.screen_text().contains("$ shell"));
    std::thread::sleep(Duration::from_secs(4));
    assert_eq!(rang(), 1, "it finished once");
    view.write_input(b"\x02d").unwrap();
}

/// The way to an agent leads through its workspace, from the keyboard alone.
/// A tool that was installed as a script starts from the window, is known by its name, and
/// leaves a shell when it ends.
#[test]
fn a_tool_installed_as_a_script_starts_and_leaves_a_shell() {
    let home = TestHome::new();
    let [work, tools, bin] = ["proje", "araclar", "bin"].map(|name| {
        let folder = home.path().join(name);
        std::fs::create_dir_all(&folder).unwrap();
        folder
    });
    let fake = fake_agent();
    let agent = tools.join("claude.exe");
    std::fs::copy(fake, &agent).unwrap();
    let works = "* Pondering (1s - thinking)|esc to interrupt";
    let script = format!(
        "@\"{}\" --fake-exit --fake-screen \"{works}\" %*\r\n",
        agent.display()
    );
    std::fs::write(bin.join("claude.cmd"), script).unwrap();
    // A file of the same name in the project is not what was chosen.
    std::fs::write(work.join("claude.cmd"), "@echo YANLIS-ARAC\r\n").unwrap();
    // Nothing else is on it: the tool of whoever runs this test must not start.
    // The service lists the programs that run with the last one.
    let system = "%SystemRoot%\\System32";
    let path = format!(
        "{};{system};{system}\\WindowsPowerShell\\v1.0",
        bin.display()
    );
    let exit = home.path().join("exit").display().to_string();
    let env = [("PATH", path.as_str()), ("FAKE_AGENT_EXIT", &exit)];
    let view = run_in_terminal(&home, &work, &[], &env);
    let sees = |wanted: &str| {
        assert!(
            wait_until(Duration::from_secs(20), || view
                .screen_text()
                .contains(wanted)),
            "never {wanted}:\n{}",
            view.screen_text()
        );
    };
    sees("1 running");
    click_text(&view, "[+ New]");
    sees("Claude Code");
    click_text(&view, "Claude Code");
    sees("2 running");
    // Its name and the tool's, in the column.
    sees("claude Claude Code");
    std::fs::write(home.path().join("exit"), "").unwrap();
    sees("· claude     ");
    assert!(!view.screen_text().contains("YANLIS-ARAC"));
    view.write_input(b"echo kabuk-kaldi\r").unwrap();
    assert!(
        wait_until(Duration::from_secs(15), || {
            view.screen_text().matches("kabuk-kaldi").count() >= 2
        }),
        "{}",
        view.screen_text()
    );
    view.write_input(b"\x02d").unwrap();
}

#[test]
fn the_list_of_agents_leads_to_one_in_another_workspace() {
    let home = TestHome::new();
    let [here, there] = ["proje", "sunucu"].map(|name| {
        let folder = home.path().join(name);
        std::fs::create_dir_all(&folder).unwrap();
        folder
    });
    let agent = home.path().join("claude.exe");
    let fake = fake_agent();
    std::fs::copy(fake, &agent).unwrap();
    let screen = "BURADAYIM|────────|❯~|────────|~~⏵⏵~auto~mode~on~·~2~shells";
    let program = agent.display().to_string();
    let start = ["session", "start", "--name", "api", "--"];
    let start = [&start[..], &[&program, "--fake-stages", screen]].concat();
    let out = home.command(&start).current_dir(&there).output().unwrap();
    assert!(out.status.success(), "{}", text(&out.stderr));
    let view = open_in_terminal(&home, &here);
    let sees = |wanted: &str| {
        assert!(
            wait_until(Duration::from_secs(20), || view
                .screen_text()
                .contains(wanted)),
            "never {wanted}:\n{}",
            view.screen_text()
        );
    };
    sees("& api");
    sees("► proje");
    assert!(!view.screen_text().contains("BURADAYIM"));
    view.write_input(b"\x02a").unwrap();
    sees("api · Claude Code · background work running · sunucu");
    view.write_input(b"\r").unwrap();
    sees("► sunucu");
    sees("BURADAYIM");
    sees("┏ api · background work");
    view.write_input(b"\x02d").unwrap();
}

/// Started on the command line and over before the interface was opened: it has a tab like one
/// that ended while the interface was there, until that is closed.
#[test]
fn a_program_that_ended_before_the_interface_was_opened_has_a_tab() {
    let home = TestHome::new();
    let work = home.path().join("shop-api");
    std::fs::create_dir_all(&work).unwrap();
    let folder = work.display().to_string();
    let out = home.weavr(&[
        "session",
        "start",
        "--name",
        "migrate",
        "--cwd",
        &folder,
        "--",
        "cmd.exe",
        "/d",
        "/c",
        "echo 3 tables changed& exit 4",
    ]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    let ended = || home.sessions_json()[0]["state"] == "exited";
    assert!(wait_until(Duration::from_secs(20), ended));

    let view = open_in_terminal(&home, &work);
    let screen = || view.screen_text();
    let shows = |text: &str| wait_until(Duration::from_secs(20), || screen().contains(text));
    assert!(shows("2 migrate"), "{}", screen());
    click_text(&view, "2 migrate");
    assert!(shows("3 tables changed"), "{}", screen());
    assert!(shows("Ended, exit code 4"), "{}", screen());
    std::thread::sleep(Duration::from_secs(1));
    click_text(&view, "[Close]");
    let gone = || !screen().contains("migrate");
    assert!(wait_until(Duration::from_secs(20), gone), "{}", screen());
    view.write_input(b"\x02d").unwrap();
    assert!(view.wait_exit(Duration::from_secs(10)).is_some());

    let view = open_in_terminal(&home, &work);
    // Longer than it takes to look for new ones.
    std::thread::sleep(Duration::from_secs(4));
    let screen = view.screen_text();
    assert!(
        screen.contains("1 running") && !screen.contains("migrate"),
        "{screen}"
    );
    view.write_input(b"\x02d").unwrap();
    assert!(view.wait_exit(Duration::from_secs(10)).is_some());
}

/// After the service was stopped, as with every restart of the computer, each tab still says
/// what was there and starts it again: a program with its arguments in its folder, or a shell.
#[test]
fn after_the_service_stopped_every_tab_keeps_its_name_and_starts_again() {
    let home = TestHome::new();
    let work = home.path().join("shop-api");
    std::fs::create_dir_all(&work).unwrap();
    let folder = work.display().to_string();
    let script = "echo run>>runs.txt& echo ready& pause>nul";
    let out = home.weavr(&[
        "session", "start", "--name", "deploy", "--cwd", &folder, "--", "cmd.exe", "/d", "/c",
        script,
    ]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    let names = || {
        let list = home.sessions_json();
        let running = list.iter().filter(|s| s["state"] == "running");
        let names = running.map(|s| s["alias"].as_str().unwrap_or_default().to_owned());
        let mut names: Vec<String> = names.collect();
        names.sort();
        names
    };
    let view = open_in_terminal(&home, &work);
    let screen = || view.screen_text();
    let shows = |text: &str| wait_until(Duration::from_secs(20), || screen().contains(text));
    assert!(shows("2 deploy"), "{}", screen());
    let before = names();
    assert_eq!(before.len(), 2, "{before:?}");
    view.write_input(b"\x02d").unwrap();
    assert!(view.wait_exit(Duration::from_secs(10)).is_some());
    assert!(home.weavr(&["daemon", "stop", "--yes"]).status.success());

    let view = open_in_terminal(&home, &work);
    let screen = || view.screen_text();
    let shows = |text: &str| wait_until(Duration::from_secs(20), || screen().contains(text));
    assert!(shows("2 deploy"), "{}", screen());
    // The shell in front.
    assert!(shows("Stopped with Weavr"), "{}", screen());
    assert!(names().is_empty(), "nothing starts by itself");
    std::thread::sleep(Duration::from_secs(1));
    click_text(&view, "[Start again]");
    let running = |count| wait_until(Duration::from_secs(20), || names().len() == count);
    assert!(running(1), "{}", screen());
    click_text(&view, "2 deploy");
    assert!(shows("Stopped with Weavr"), "{}", screen());
    std::thread::sleep(Duration::from_secs(1));
    click_text(&view, "[Start again]");
    assert!(shows("ready"), "{}", screen());
    assert!(running(2), "{}", screen());
    let runs = std::fs::read_to_string(work.join("runs.txt")).unwrap();
    assert_eq!(runs.lines().count(), 2);
    assert_eq!(names(), before);
    view.write_input(b"\x02d").unwrap();
    assert!(view.wait_exit(Duration::from_secs(10)).is_some());
}

/// What a program said last is there after leaving and coming back, and it starts again with
/// what it was started with, in its folder.
#[test]
fn a_program_that_ended_keeps_its_last_screen_and_starts_again() {
    let home = TestHome::new();
    let work = home.path().join("shop-api");
    std::fs::create_dir_all(&work).unwrap();
    let start = |name: &str, script: &str, folder: &Path| {
        let folder = folder.display().to_string();
        let out = home.weavr(&[
            "session", "start", "--name", name, "--cwd", &folder, "--", "cmd.exe", "/d", "/c",
            script,
        ]);
        assert!(out.status.success());
    };
    // Each run adds a line; it goes on until a key is pressed.
    let script = "echo run>>runs.txt& echo refused& pause>nul& exit 3";
    start("deploy", script, &work);
    let view = open_in_terminal(&home, &work);
    let screen = || view.screen_text();
    let shows = |text: &str| wait_until(Duration::from_secs(20), || screen().contains(text));
    assert!(shows("2 deploy"), "{}", screen());
    click_text(&view, "2 deploy");
    assert!(shows("refused"), "{}", screen());
    view.write_input(b" ").unwrap();
    assert!(shows("Ended, exit code 3"), "{}", screen());
    leave(&view);

    let view = open_in_terminal(&home, &work);
    let screen = || view.screen_text();
    let shows = |text: &str| wait_until(Duration::from_secs(20), || screen().contains(text));
    assert!(shows("Ended, exit code 3"), "{}", screen());
    assert!(screen().contains("refused"), "{}", screen());
    std::thread::sleep(Duration::from_secs(1));
    click_text(&view, "[Start again]");
    let runs = || std::fs::read_to_string(work.join("runs.txt")).unwrap_or_default();
    assert!(
        wait_until(Duration::from_secs(20), || runs().lines().count() == 2
            && !screen().contains("Ended")),
        "{}\n{}",
        runs(),
        screen()
    );
    let sessions = home.sessions_json();
    let running = sessions.iter().filter(|s| s["state"] == "running");
    let names: Vec<_> = running.map(|s| s["alias"].clone()).collect();
    assert_eq!(names.iter().filter(|n| *n == "deploy").count(), 1);

    // One that fails in another folder is a sign in the column that leads to its last screen.
    let other = home.path().join("handbook");
    std::fs::create_dir_all(&other).unwrap();
    let out = home.weavr(&["workspace", "open", &other.display().to_string()]);
    assert!(out.status.success());
    start(
        "build",
        "echo broken& ping -n 9 127.0.0.1>nul& exit 2",
        &other,
    );
    assert!(shows("· build"), "{}", screen());
    assert!(shows("✗ build"), "{}", screen());
    click_text(&view, "✗ build");
    assert!(
        shows("broken") && shows("Ended, exit code 2"),
        "{}",
        screen()
    );
    leave(&view);
}

/// The service keeps last screens only while it runs. A pane that lost its own says so; one of
/// a program that wrote nothing is just empty.
#[test]
fn a_last_screen_that_went_with_the_service_is_told_as_gone() {
    const GONE: &str = "Its last screen is gone";
    let home = TestHome::new();
    let work = home.path().join("shop-api");
    std::fs::create_dir_all(&work).unwrap();
    let folder = work.display().to_string();
    let out = home.weavr(&[
        "session",
        "start",
        "--name",
        "quiet",
        "--cwd",
        &folder,
        "--",
        "cmd.exe",
        "/d",
        "/c",
        "pause>nul& exit 3",
    ]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    let shows = |view: &Terminal, text: &str| {
        let there = wait_until(Duration::from_secs(20), || {
            view.screen_text().contains(text)
        });
        assert!(there, "{text}:\n{}", view.screen_text());
    };
    let view = open_in_terminal(&home, &work);
    shows(&view, "2 quiet");
    click_text(&view, "2 quiet");
    std::thread::sleep(Duration::from_secs(1));
    view.write_input(b" ").unwrap();
    shows(&view, "Ended, exit code 3");
    leave(&view);

    let view = open_in_terminal(&home, &work);
    shows(&view, "Ended, exit code 3");
    std::thread::sleep(Duration::from_secs(1));
    assert!(!view.screen_text().contains(GONE), "it wrote nothing");
    leave(&view);
    assert!(home.weavr(&["daemon", "stop", "--yes"]).status.success());

    // What ended before the service, and the shell that went with it.
    let view = open_in_terminal(&home, &work);
    shows(&view, "Ended, exit code 3");
    shows(&view, GONE);
    click_text(&view, "1 ");
    shows(&view, "Stopped with Weavr");
    shows(&view, GONE);
    std::thread::sleep(Duration::from_secs(1));
    click_text(&view, "[Start again]");
    let left = || view.screen_text().contains(GONE);
    assert!(wait_until(Duration::from_secs(20), || !left()));
    leave(&view);
}

/// Two interfaces on one workspace: neither undoes what the other did.
#[test]
fn a_change_in_another_window_is_followed_and_not_undone() {
    let home = TestHome::new();
    let work = home.path().join("shop-api");
    std::fs::create_dir_all(&work).unwrap();
    let first = open_in_terminal(&home, &work);
    let running = |view: &Terminal, n: &str| {
        wait_until(Duration::from_secs(20), || view.screen_text().contains(n))
    };
    assert!(running(&first, "1 running"), "{}", first.screen_text());
    let second = open_in_terminal(&home, &work);
    assert!(running(&second, "1 running"), "{}", second.screen_text());
    first.write_input(b"\x02%").unwrap();
    assert!(running(&first, "2 running"), "{}", first.screen_text());
    assert!(running(&second, "2 running"), "{}", second.screen_text());
    std::thread::sleep(Duration::from_secs(1));
    // The second one's next change is made on a layout that is out of date.
    second.write_input(b"\x02,").unwrap();
    std::thread::sleep(Duration::from_millis(500));
    second.write_input(b"refunds\r").unwrap();
    std::thread::sleep(Duration::from_secs(3));
    for view in [&second, &first] {
        leave(view);
    }
    let out = home.weavr(&["workspace", "open", &work.display().to_string()]);
    let said = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(said.contains('2'), "{said}");
    assert_eq!(home.sessions_json().len(), 2);
    let last = open_in_terminal(&home, &work);
    let split = || {
        let rows = rows(&last.screen_text());
        rows.iter()
            .filter(|r| r.matches('┃').count() + r.matches('│').count() >= 3)
            .count()
            > 10
    };
    assert!(
        wait_until(Duration::from_secs(20), split),
        "{}",
        last.screen_text()
    );
    leave(&last);
}

/// Broken lines as the system's own pseudo terminal reports them, and as they come back after
/// the interface was left. Nothing is opened: that would start this computer's browser.
#[test]
fn a_line_broken_at_the_pane_edge_is_one_in_a_real_terminal() {
    let home = TestHome::new();
    let work = home.path().join("proje");
    std::fs::create_dir_all(&work).unwrap();
    let view = open_in_terminal(&home, &work);
    let screen = || view.screen_text();
    let sees = |view: &Terminal, text: &str| {
        // On a busy computer the 60 rows below take their time.
        let seen = wait_until(Duration::from_secs(60), || {
            view.screen_text().contains(text)
        });
        assert!(seen, "no {text:?} on:\n{}", view.screen_text());
    };
    let gone = |view: &Terminal, text: &str| {
        let gone = wait_until(Duration::from_secs(20), || {
            !view.screen_text().contains(text)
        });
        assert!(gone, "still {text:?} on:\n{}", view.screen_text());
    };
    let prompts = |n| {
        let ready = wait_until(Duration::from_secs(20), || {
            screen().matches("proje>").count() >= n
        });
        assert!(ready, "not {n} prompts on:\n{}", screen());
    };
    sees(&view, "1 running");
    view.write_input(b"\x02%").unwrap();
    sees(&view, "2 running");
    prompts(2);
    let address = "https://example.com/orders/2026/december/overview/page";
    view.write_input(format!("echo {address}\r").as_bytes())
        .unwrap();
    prompts(3);
    assert!(!screen().contains(address), "it is broken:\n{}", screen());
    view.write_input(b"\x02m").unwrap();
    sees(&view, &format!("Open {address}"));
    view.write_input(b"\x1b").unwrap();
    gone(&view, &format!("Open {address}"));

    // Far up in the history, seen again by a new view.
    view.write_input(b"cmd /c \"for /l %i in (1,1,60) do @echo row %i\"\r")
        .unwrap();
    sees(&view, "row 60");
    leave(&view);
    let again = open_in_terminal(&home, &work);
    sees(&again, "row 60");
    again.write_input(b"\x02f").unwrap();
    again.write_input(address.as_bytes()).unwrap();
    sees(&again, " of ");
    sees(&again, "history:");
    again.write_input(b"\x1b").unwrap();
    gone(&again, " of ");
    leave(&again);
}
