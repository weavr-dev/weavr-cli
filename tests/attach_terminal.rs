//! `weavr session attach` inside a real pseudo terminal: typing, Turkish text, Ctrl+B d (Windows).
//! Stands in for the manual check of PR-3; written after the command, not test-first.
#![cfg(windows)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "support/screen.rs"]
mod screen;
mod support;

use std::time::Duration;

use support::terminal::Terminal;
use support::*;

#[test]
fn cli_attach_prints_what_an_ended_session_said_last() {
    let home = TestHome::new();
    let run = ["session", "start", "--name", "derleme", "--"];
    let program = ["cmd.exe", "/d", "/c", "echo son-soz& exit 7"];
    ok(&home, &[&run[..], &program].concat());
    assert!(wait_until(Duration::from_secs(15), || {
        home.sessions_json()[0]["state"] == "exited"
    }));
    let attach = ["session", "attach", "derleme"];
    let view = screen::run_in_terminal(&home, home.path(), &attach, &[]);
    assert!(wait_until(Duration::from_secs(20), || view
        .screen_text()
        .contains("derleme ended (exit code 7).")));
    let shown = view.screen_text();
    let place = |text: &str| shown.find(text).unwrap_or_else(|| panic!("{shown}"));
    assert!(place("son-soz") < place("derleme ended"), "{shown}");
}

#[test]
fn cli_attach_in_a_real_terminal_types_and_detaches() {
    let home = TestHome::new();
    home.start_shell("api", None);
    let words = [
        "/d".to_owned(),
        "/c".to_owned(),
        "set".to_owned(),
        "WEAVR_LANG=en&&".to_owned(),
        "set".to_owned(),
        format!("WEAVR_HOME={}&&", home.path().display()),
        env!("CARGO_BIN_EXE_weavr").to_owned(),
        "session".to_owned(),
        "attach".to_owned(),
        "api".to_owned(),
    ];
    let view = Terminal::spawn("cmd.exe", &words, home.path(), 100, 30);
    let screen = || view.screen_text();

    std::thread::sleep(Duration::from_secs(2));
    view.write_input("echo ekrandan-gelen çğış\r".as_bytes())
        .unwrap();
    assert!(
        wait_until(Duration::from_secs(15), || screen()
            .matches("ekrandan-gelen çğış")
            .count()
            >= 2),
        "screen:\n{}",
        screen()
    );

    view.write_input(&[0x02, b'd']).unwrap();
    assert!(
        view.wait_exit(Duration::from_secs(10)) == Some(0),
        "screen:\n{}",
        screen()
    );
    assert!(
        wait_until(Duration::from_secs(5), || screen()
            .contains("Detached from api")),
        "screen:\n{}",
        screen()
    );
    assert_eq!(home.sessions_json()[0]["state"], "running");
}
