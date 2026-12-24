//! The help and command line errors as the program prints them (WR-UI-08).
#![cfg(windows)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod support;

use support::*;

/// Runs `weavr` in the language its settings name, or in the one of `WEAVR_LANG`.
fn run(home: &TestHome, args: &[&str], language: Option<&str>) -> (Option<i32>, String, String) {
    let mut command = home.command(args);
    match language {
        Some(language) => command.env("WEAVR_LANG", language),
        None => command.env_remove("WEAVR_LANG"),
    };
    let out = command.output().unwrap();
    (out.status.code(), text(&out.stdout), text(&out.stderr))
}

#[test]
fn wr_ui_08_the_help_speaks_the_language_of_weavr() {
    let home = TestHome::new();
    let (code, english, errors) = run(&home, &["--help"], None);
    assert_eq!((code, errors.as_str()), (Some(0), ""));
    assert!(english.contains("Usage: weavr [COMMAND]"), "{english}");

    let settings = r#"{"welcomed":true,"language":"tr"}"#;
    std::fs::write(home.path().join("settings.json"), settings).unwrap();
    let (code, turkish, _) = run(&home, &["--help"], None);
    assert_eq!(code, Some(0));
    assert!(turkish.contains("Kullanım: weavr [KOMUT]"), "{turkish}");
    let (_, chosen, _) = run(&home, &["--help"], Some("en"));
    assert_eq!(chosen, english, "WEAVR_LANG comes before the setting");
    let alone = run(&home, &[], None);
    assert_eq!(alone, (Some(2), String::new(), turkish), "for a script");
    assert!(!home.path().join("daemon.json").exists(), "nothing started");
}

#[test]
fn a_wrong_command_line_ends_with_2_and_says_so_on_the_error_stream() {
    let home = TestHome::new();
    for (args, english, turkish) in [
        (&["sesions"][..], "No such command", "Böyle bir komut yok"),
        (&["ask", "api"], "Missing: <QUESTION>", "Eksik: <SORU>"),
        (
            &["sessions", "--jsn"],
            "No such option",
            "Böyle bir seçenek yok",
        ),
        (
            &["session"],
            "Usage: weavr session",
            "Kullanım: weavr session",
        ),
    ] {
        for (language, expected) in [("en", english), ("tr", turkish)] {
            let (code, printed, errors) = run(&home, args, Some(language));
            assert_eq!((code, printed.as_str()), (Some(2), ""), "{args:?}");
            assert!(errors.contains(expected), "{args:?}: {errors}");
        }
    }
    assert!(!home.path().join("daemon.json").exists(), "nothing started");
}
