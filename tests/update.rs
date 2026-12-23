//! `weavr update` (`update-1`). The programs under test are never replaced: they were built by
//! hand, or, built by the release machine, their releases cannot be reached. A whole update is
//! tested in `weavr-update`.
#![cfg(windows)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod support;

use support::*;

/// Asks again while another update runs, as the words for that advise: the tests share the
/// folder of the programs, and a released service that cannot start looks for an update itself.
fn asked(home: &TestHome, words: &[&str]) -> (i32, serde_json::Value, String) {
    let since = std::time::Instant::now();
    loop {
        let out = home.weavr(&[&["update", "--json"], words].concat());
        let said: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap_or_default();
        let busy = said["problem"] == "update_busy";
        if !busy || since.elapsed() > std::time::Duration::from_secs(30) {
            return (out.status.code().unwrap(), said, text(&out.stderr));
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
}

#[test]
fn updates_come_by_themselves_until_turned_off() {
    let home = TestHome::new();
    let (code, off, said) = asked(&home, &["--off"]);
    assert_eq!((code, &off["automatic"]), (0, &false.into()), "{said}");
    // Kept over a restart of the service.
    assert!(home.weavr(&["daemon", "stop", "--yes"]).status.success());
    let (_, look, _) = asked(&home, &["--check"]);
    assert_eq!(look["automatic"], false);
    let (code, on, said) = asked(&home, &["--on"]);
    assert_eq!((code, &on["automatic"]), (0, &true.into()), "{said}");
    assert!(on["checked_at"].is_null(), "neither of them looked");
}

#[test]
fn an_update_that_cannot_be_made_says_why_and_changes_nothing() {
    let home = TestHome::new();
    for words in [&[][..], &["--check"]] {
        let (code, said, why) = asked(&home, words);
        let released = said["running"].as_str().unwrap().contains('+');
        let (problem, exit) = match released {
            true => ("update_unreachable", 4),
            false => ("update_not_a_release", 3),
        };
        assert_eq!((said["problem"].as_str(), code), (Some(problem), exit));
        assert!(said["installed"].is_null() && said["available"].is_null());
        assert!(!why.contains(problem), "the code has words: {why}");
    }
    assert!(home.weavr(&["sessions"]).status.success());
}

#[test]
fn only_one_thing_is_asked_at_a_time() {
    let home = TestHome::new();
    let out = home.weavr(&["update", "--on", "--off"]);
    assert_eq!(out.status.code(), Some(2));
}

/// A release whose service does not start must not be the last one a computer ever gets.
#[test]
fn without_a_service_an_update_still_works() {
    let home = TestHome::new();
    assert!(home.weavr(&["sessions"]).status.success());
    assert!(home.weavr(&["daemon", "stop", "--yes"]).status.success());
    let state = home.path().join("weavr.db");
    assert!(state.is_file(), "the name of the database changed");
    std::fs::write(
        &state,
        "not a database, and long enough to be looked at".repeat(40),
    )
    .unwrap();

    let (code, said, why) = asked(&home, &[]);
    let released = said["running"].as_str().unwrap_or_else(|| panic!("{why}"));
    let (problem, exit) = match released.contains('+') {
        true => ("update_unreachable", 4),
        false => ("update_not_a_release", 3),
    };
    assert_eq!(
        (said["problem"].as_str(), code),
        (Some(problem), exit),
        "{why}"
    );

    // Everything else still says that there is no service, and what helps.
    let out = home.weavr(&["sessions"]);
    assert_eq!(out.status.code(), Some(4));
    assert!(
        text(&out.stderr).contains("weavr update"),
        "{}",
        text(&out.stderr)
    );
}
