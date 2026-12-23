//! What a person meets who uses Weavr for the first time.
#![cfg(windows)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod support;

use support::*;

#[test]
fn a_folder_that_is_not_there_is_not_opened_and_nothing_starts_elsewhere() {
    let home = TestHome::new();
    let gone = home.path().join("gone");
    let gone = gone.to_str().unwrap();
    for words in [
        &["workspace", "open", gone][..],
        &["session", "start", "--cwd", gone],
    ] {
        let out = home.weavr(words);
        assert_eq!(out.status.code(), Some(2), "{words:?}");
        let said = text(&out.stderr);
        assert!(
            said.contains("There is no folder") && said.contains(gone),
            "{said}"
        );
    }
    assert_eq!(home.sessions_json().len(), 0);
}

#[test]
fn a_program_that_is_not_there_is_named_in_plain_words() {
    let home = TestHome::new();
    for program in ["nosuchprogram", "C:/no/such/program.exe"] {
        let out = home.weavr(&["session", "start", "--", program]);
        assert_eq!(out.status.code(), Some(2));
        let said = text(&out.stderr);
        assert!(
            said.contains(program) && !said.contains("os error"),
            "{said}"
        );
    }
}

#[test]
fn a_session_no_pane_shows_is_counted_in_its_workspace() {
    let home = TestHome::new();
    let work = home.path().join("shop");
    std::fs::create_dir(&work).unwrap();
    let work = work.to_str().unwrap();
    ok(&home, &["workspace", "open", work]);
    ok(
        &home,
        &["session", "start", "--cwd", work, "--name", "hidden"],
    );
    let list = json(&home, &["workspace", "list", "--json"]);
    assert_eq!(list[0]["sessions_running"], 2, "{list}");
}

#[test]
fn the_login_hint_is_a_command_that_works_as_it_stands() {
    let home = TestHome::new();
    let said = text(&home.weavr(&["grants"]).stderr);
    assert!(
        said.contains("weavr login") && !said.contains('<'),
        "{said}"
    );
}
