//! `weavr` on a pseudo terminal of its own, for tests that look at the screen and click.
#![allow(dead_code)]

use std::path::Path;
use std::time::Duration;

use weavr_types::SESSION_MARKER_ENV;

use super::support::terminal::Terminal;
use super::support::{TestHome, wait_until};

/// Runs `weavr` with `command` in `cwd` on a terminal of its own. Whoever runs the tests may do
/// so inside a Weavr session; its mark is taken off unless `env` sets it.
pub fn run_in_terminal(
    home: &TestHome,
    cwd: &Path,
    command: &[&str],
    env: &[(&str, &str)],
) -> Terminal {
    let root = home.path().display().to_string();
    let credential = home.path().join("credential.test").display().to_string();
    let base = [
        ("WEAVR_LANG", "en"),
        // No test looks for releases on the internet.
        ("WEAVR_RELEASES_URL", "http://127.0.0.1:9"),
        ("WEAVR_HOME", root.as_str()),
        ("WEAVR_CREDENTIAL_FILE", credential.as_str()),
        (SESSION_MARKER_ENV, ""),
    ];
    let mut args = vec!["/d".to_owned(), "/c".to_owned()];
    for (name, value) in base.iter().chain(env) {
        args.extend(["set".to_owned(), format!("{name}={value}&&")]);
    }
    args.push(env!("CARGO_BIN_EXE_weavr").to_owned());
    args.extend(command.iter().map(|s| (*s).to_owned()));
    Terminal::spawn("cmd.exe", &args, cwd, 120, 32)
}

/// The rows of the 120-column screen. Its text has a line break only after a row that is not
/// full; full rows follow each other without one.
pub fn rows(screen: &str) -> Vec<String> {
    let mut rows = Vec::new();
    for line in screen.split('\n') {
        let cells: Vec<char> = line.chars().collect();
        if cells.is_empty() {
            rows.push(String::new());
        }
        rows.extend(cells.chunks(120).map(|r| r.iter().collect::<String>()));
    }
    rows
}

/// Where `text` is on the screen, as (col, row).
pub fn find(screen: &str, text: &str) -> Option<(u16, u16)> {
    rows(screen).iter().enumerate().find_map(|(row, line)| {
        let col = line[..line.find(text)?].chars().count();
        Some((u16::try_from(col).ok()?, u16::try_from(row).ok()?))
    })
}

/// Clicks `text` as a person does: a window that has just changed takes no press yet.
pub fn click_text(view: &Terminal, text: &str) {
    std::thread::sleep(Duration::from_millis(600));
    let (col, row) = find(&view.screen_text(), text)
        .unwrap_or_else(|| panic!("no {text:?} in:\n{}", view.screen_text()));
    view.write_input(&click_at(col + 1, row)).unwrap();
}

/// Clicks `text` once it is on the screen.
pub fn click_text_when(view: &Terminal, text: &str) {
    assert!(
        wait_until(Duration::from_secs(20), || view
            .screen_text()
            .contains(text)),
        "no {text:?} in:\n{}",
        view.screen_text()
    );
    click_text(view, text);
}

pub fn right_click_at(col: u16, row: u16) -> Vec<u8> {
    format!("\x1b[<2;{c};{r}M\x1b[<2;{c};{r}m", c = col + 1, r = row + 1).into_bytes()
}

/// SGR mouse report for a left click at 0-based (`col`, `row`), as Windows Terminal sends it.
pub fn click_at(col: u16, row: u16) -> Vec<u8> {
    format!("\x1b[<0;{c};{r}M\x1b[<0;{c};{r}m", c = col + 1, r = row + 1).into_bytes()
}
