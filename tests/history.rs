//! The history of a pane whose view fell behind the output: a real service, a real program and
//! the interface's own state (session-3 F-19; Windows).
#![cfg(windows)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod support;

use std::time::Duration;

use support::*;
use weavr_cli::tui::app::App;
use weavr_client::{self as ipc, AttachEvent, Attached, StatePaths};
use weavr_types::{Layout, SessionId};

/// Gives the view's events to the interface until `done`; how many snapshots came.
async fn show(app: &mut App, id: &SessionId, view: &mut Attached, done: &str) -> usize {
    let mut snapshots = 0;
    let shown = tokio::time::timeout(Duration::from_secs(60), async {
        loop {
            match view.next_event().await.unwrap() {
                AttachEvent::Snapshot(bytes) => {
                    snapshots += 1;
                    app.on_snapshot(id, &bytes);
                }
                AttachEvent::Output(bytes) => app.on_output(id, &bytes),
                other => panic!("{other:?}"),
            }
            let screen = app.sessions[id].parser.screen();
            if screen.contents().contains(done) {
                return;
            }
        }
    });
    let shown = shown.await;
    let screen = app.sessions[id].parser.screen().contents();
    assert!(shown.is_ok(), "no {done:?} on:\n{screen}");
    snapshots
}

/// Every row of the terminal, the oldest first.
fn rows(app: &mut App, id: &SessionId) -> Vec<String> {
    let screen = app.sessions.get_mut(id).unwrap().parser.screen_mut();
    let mut rows = Vec::new();
    for up in (1..=screen.scrollback_len()).rev() {
        screen.set_scrollback(up);
        rows.extend(screen.rows(0, 80).next());
    }
    screen.set_scrollback(0);
    rows.extend(screen.rows(0, 80));
    rows
}

#[test]
fn a_view_that_fell_behind_keeps_the_history_it_had() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    // The program is on the whole screen when the view stops reading, and ends meanwhile.
    for (enter, leave) in [("", ""), ("echo \x1b[?1049h", "echo \x1b[?1049l")] {
        let home = TestHome::new();
        let script = format!(
            "@echo off\r\nfor /l %%i in (1,1,40) do echo early %%i.\r\n{enter}\r\necho ready\r\n\
             set /p go=\r\nfor /l %%i in (1,1,20000) do echo flood %%i.\r\n{leave}\r\n\
             for /l %%i in (1,1,30) do echo late %%i.\r\necho the-end\r\n\
             echo.>printed\r\n"
        );
        std::fs::write(home.path().join("flood.bat"), script).unwrap();
        let id = home.start_shell("build", Some(home.path()));
        let id = SessionId::parse(&id).unwrap();
        let layout = Layout::new(Some(id.clone()));
        let mut app = App::new(home.path().to_path_buf(), layout, Vec::new());
        app.add_session(id.clone(), "build".into(), 80, 24);
        runtime.block_on(async {
            let service = ipc::connect(&StatePaths::at(home.path())).await.unwrap();
            let mut view = service.attach(id.as_str(), 80, 24).await.unwrap();
            view.send_input(b".\\flood.bat\r").await.unwrap();
            assert_eq!(show(&mut app, &id, &mut view, "ready").await, 1);
            view.send_input(b"\r").await.unwrap();
            // Nobody reads until the service has all of it.
            let printed = || home.path().join("printed").exists();
            assert!(wait_until(Duration::from_secs(60), printed));
            tokio::time::sleep(Duration::from_secs(1)).await;
            let more = show(&mut app, &id, &mut view, "the-end").await;
            assert!(more >= 1, "it never fell behind");
        });
        let screen = app.sessions[&id].parser.screen();
        assert!(!screen.alternate_screen(), "the program has ended");
        let rows = rows(&mut app, &id);
        let has = |word: &str| rows.iter().filter(|r| r.contains(word)).count();
        println!("kept: {} flood, {} late", has("flood "), has("late "));
        // What stood on the view's own screen when it fell behind may be missing too.
        for word in ["early 1.", "early 10.", "late 30.", "the-end"] {
            assert_eq!(has(word), 1, "{word} in:\n{}", rows.join("\n"));
        }
        assert!(has("flood ") < 20000, "what was skipped is not made up");
    }
}
