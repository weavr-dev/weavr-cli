//! `weavr remote …` (`remote-1` §4.1), and how every surface names browsers and what they do.
//! The rules live in the local service; this surface says them.

use std::io::Write;
use std::time::Duration;

use crate::account;
use crate::commands::{
    EXIT_REFUSED, EXIT_TIMED_OUT, EXIT_UNEXPECTED, EXIT_UNREACHABLE, EXIT_USAGE, Failure, Outcome,
    call, confirmed, failure, interactive, logged_in, print_json, printable, unexpected,
};
use crate::ipc::{Connection, PairState, RemoteCut, RemoteStatus, Request, Response};
use crate::messages::Messages;
use crate::output::{iso8601_utc, now_ms};
use crate::paths::StatePaths;

/// How often a waiting `weavr remote pair` looks for the browser.
const POLL: Duration = Duration::from_millis(500);

/// A browser as people see it: its name, or its id if it gave none.
pub(crate) fn shown(label: &str, id: &str) -> String {
    let name = printable(label);
    if name.trim().is_empty() {
        printable(id)
    } else {
        name
    }
}

/// Tells a surface when to ring.
#[derive(Default)]
pub(crate) struct Arrivals(Option<i64>);

impl Arrivals {
    /// Whether a browser came since the last time; `last` is [`RemoteStatus::last_arrival`].
    /// One that is there when a surface opens is on its screen at once.
    pub(crate) fn news(&mut self, last: i64) -> bool {
        let before = self.0.replace(last);
        last != 0 && before.is_some_and(|before| before != last)
    }
}

/// How long something has lasted, in words that need no time zone.
pub(crate) fn lasted(m: &Messages, ms: i64) -> String {
    let minutes = ms.max(0) / 60_000;
    let (hours, days) = (minutes / 60, minutes / (24 * 60));
    let text = |key: &str, count: i64, rest: i64| {
        let (count, rest) = (count.to_string(), rest.to_string());
        m.fmt(key, &[("count", &count), ("rest", &rest)])
    };
    match (days, hours, minutes) {
        (0, 0, 0) => m.get("remote.lasted.moment"),
        (0, 0, n) => text("remote.lasted.minutes", n, 0),
        (0, n, _) if minutes % 60 == 0 => text("remote.lasted.hours", n, 0),
        (0, n, _) => text("remote.lasted.hours_minutes", n, minutes % 60),
        (n, _, _) => text("remote.lasted.days", n, 0),
    }
}

/// The service's refusal codes as every surface says them.
pub(crate) fn reply_failure(m: &Messages, paths: &StatePaths, reply: Response) -> Failure {
    let code = match reply {
        Response::NotFound => {
            return failure(EXIT_UNREACHABLE, m.get("error.remote_browser_gone"));
        }
        Response::Error { code } => code,
        other => return unexpected(m, format!("{other:?}")),
    };
    let (exit, key) = match code.as_str() {
        "refused_from_session" => (EXIT_REFUSED, "error.refused_from_session"),
        "caller_unverified" => (EXIT_REFUSED, "error.caller_unverified"),
        "invalid_request" | "unsupported_request" => (EXIT_UNEXPECTED, "error.older_service"),
        "not_logged_in" => (EXIT_USAGE, "error.login_needed"),
        "credential_missing" => (EXIT_USAGE, "error.credential_missing"),
        "remote_off" => (EXIT_USAGE, "error.remote_off"),
        "remote_on_failed" => (EXIT_UNEXPECTED, "error.remote_on_failed"),
        _ => return unexpected(m, code),
    };
    failure(exit, m.fmt(key, &[("file", &settings_file(paths))]))
}

async fn status_now(
    conn: &mut Connection,
    paths: &StatePaths,
    m: &Messages,
) -> Result<RemoteStatus, Failure> {
    // This command goes away again: it is no marker (`remote-1` §3.1).
    let request = Request::RemoteStatus {};
    match call(conn, m, request).await? {
        Response::Remote(status) => Ok(*status),
        other => Err(reply_failure(m, paths, other)),
    }
}

async fn change(
    conn: &mut Connection,
    paths: &StatePaths,
    m: &Messages,
    request: Request,
) -> Outcome {
    match call(conn, m, request).await? {
        Response::Saved => Ok(()),
        other => Err(reply_failure(m, paths, other)),
    }
}

/// What all of these commands need, without asking the secure store.
fn account_needed(paths: &StatePaths, m: &Messages) -> Outcome {
    match account::load(paths) {
        Some(_) => Ok(()),
        None => Err(failure(EXIT_USAGE, m.get("error.login_needed"))),
    }
}

/// `weavr remote`.
pub(crate) async fn status(
    conn: &mut Connection,
    paths: &StatePaths,
    m: &Messages,
    json: bool,
) -> Outcome {
    account_needed(paths, m)?;
    let status = status_now(conn, paths, m).await?;
    if json {
        let connected = status.connected.iter().map(|c| {
            serde_json::json!({
                "browser_id": c.browser_id,
                "label": c.label,
                "since": iso8601_utc(c.since_ms),
            })
        });
        let browsers = status.browsers.iter().map(|b| {
            serde_json::json!({
                "id": b.id,
                "label": b.label,
                "paired_at": iso8601_utc(b.paired_at_ms),
                "last_used_at": iso8601_utc(b.last_used_at_ms),
            })
        });
        let out = serde_json::json!({
            "on": status.on,
            "connected": connected.collect::<Vec<_>>(),
            "browsers": browsers.collect::<Vec<_>>(),
        });
        return print_json(&out, m);
    }
    println!(
        "{}",
        m.get(if status.on { "remote.on" } else { "remote.off" })
    );
    for c in &status.connected {
        let (name, time) = (
            shown(&c.label, &c.browser_id),
            lasted(m, now_ms() - c.since_ms),
        );
        let args = [("browser", name.as_str()), ("time", &time)];
        println!("{}", m.fmt("remote.connected", &args));
    }
    if status.browsers.is_empty() {
        println!("{}", m.get("remote.none_paired"));
        return Ok(());
    }
    println!("{}", m.get("remote.browsers_header"));
    for b in &status.browsers {
        println!(
            "{}\t{}\t{}",
            shown(&b.label, &b.id),
            printable(&b.id),
            iso8601_utc(b.last_used_at_ms)
        );
    }
    Ok(())
}

/// `weavr remote on` and `off`.
pub(crate) async fn set(
    conn: &mut Connection,
    paths: &StatePaths,
    m: &Messages,
    on: bool,
) -> Outcome {
    account_needed(paths, m)?;
    if on {
        // Without the credential no browser could reach this computer.
        logged_in(conn, paths, m).await?;
    }
    if on {
        change(conn, paths, m, Request::RemoteSet { on }).await?;
        println!("{}\n{}", m.get("remote.on"), m.get("remote.allows"));
        println!("{}", m.get("remote.on_next"));
        return Ok(());
    }
    match call(conn, m, Request::RemoteSet { on }).await? {
        Response::RemoteOff(done) => say_cut(cut(m, paths, &done, usize::MAX), done.saved),
        other => Err(reply_failure(m, paths, other)),
    }
}

/// How many names a text for a small window holds.
pub(crate) const FEW: usize = 6;

/// What turning remote access off did, for the person who did it, with at most `most` names.
pub(crate) fn cut(m: &Messages, paths: &StatePaths, cut: &RemoteCut, most: usize) -> String {
    let done = if cut.saved {
        m.get("remote.turned_off")
    } else {
        let file = settings_file(paths);
        m.fmt("error.remote_off_unsaved", &[("file", &file)])
    };
    with_rest(m, done, cut, most)
}

/// The same for a browser that was forgotten.
pub(crate) fn forgotten(
    m: &Messages,
    paths: &StatePaths,
    browser: &str,
    cut: &RemoteCut,
    most: usize,
) -> String {
    let done = if cut.saved {
        m.fmt("remote.forgotten", &[("browser", browser)])
    } else {
        let file = settings_file(paths);
        m.fmt("error.remote_forget_unsaved", &[("file", &file)])
    };
    // Its last visit may be from before this service started.
    let used = RemoteCut {
        used: true,
        ..cut.clone()
    };
    with_rest(m, done, &used, most)
}

/// What a browser had typed is with the terminals already, so it may go on (`remote-1` §3.1
/// item 7); and who could type could do anything.
fn with_rest(m: &Messages, mut text: String, cut: &RemoteCut, most: usize) -> String {
    let names = cut.typed_in.iter().take(most);
    let mut names = names.map(|n| printable(n)).collect::<Vec<_>>().join(", ");
    if let Some(more) = cut.typed_in.len().checked_sub(most).filter(|n| *n > 0) {
        names += &format!(" … +{more}");
    }
    if !names.is_empty() {
        text.push(' ');
        text += &m.fmt("remote.may_go_on", &[("names", &names)]);
    }
    if cut.used {
        text.push(' ');
        text += &m.get("remote.if_not_you");
    }
    text
}

fn settings_file(paths: &StatePaths) -> String {
    paths.root.join("remote.json").display().to_string()
}

/// `weavr remote pair`: says what it allows, shows a code and waits for the browser.
pub(crate) async fn pair(conn: &mut Connection, paths: &StatePaths, m: &Messages) -> Outcome {
    let account = logged_in(conn, paths, m).await?;
    // Refused from inside a session before anything is asked or shown.
    match call(conn, m, Request::PersonCheck).await? {
        Response::Json { .. } => {}
        other => return Err(reply_failure(m, paths, other)),
    }
    let on = status_now(conn, paths, m).await?.on;
    if !on && !interactive() {
        return Err(failure(EXIT_USAGE, m.get("error.remote_off")));
    }
    println!("{}", m.get("remote.allows"));
    if !on {
        if !confirmed(&m.get("prompt.remote_on")) {
            return Err(failure(EXIT_USAGE, m.get("error.cancelled")));
        }
        change(conn, paths, m, Request::RemoteSet { on: true }).await?;
    }
    let (code, offer, secs) = match call(conn, m, Request::RemotePair).await? {
        Response::RemoteCode {
            code,
            offer,
            expires_in_secs,
        } => (code, offer, expires_in_secs),
        other => return Err(reply_failure(m, paths, other)),
    };
    let minutes = secs.div_ceil(60).to_string();
    let server = printable(&account.server);
    let args = [("server", server.as_str()), ("name", &account.device_name)];
    println!(
        "\n{}\n\n    {}\n",
        m.fmt("remote.pair_where", &args),
        code.0
    );
    println!("{}", m.fmt("remote.pair_waits", &[("minutes", &minutes)]));
    let _ = std::io::stdout().flush();
    loop {
        tokio::time::sleep(POLL).await;
        let status = status_now(conn, paths, m).await?;
        if status.offer != offer {
            return Err(failure(EXIT_UNEXPECTED, m.get("error.pair_replaced")));
        }
        let (exit, key) = match status.pairing {
            PairState::Waiting { .. } => continue,
            PairState::Paired { browser_id, label } => {
                let name = shown(&label, &browser_id);
                println!("{}", m.fmt("remote.paired", &[("browser", &name)]));
                return Ok(());
            }
            PairState::Expired => (EXIT_TIMED_OUT, "error.pair_expired"),
            PairState::UsedUp => (EXIT_REFUSED, "error.pair_used_up"),
            PairState::NotSaved => (EXIT_UNEXPECTED, "error.pair_not_saved"),
            PairState::None | PairState::Withdrawn => (EXIT_UNEXPECTED, "error.pair_withdrawn"),
        };
        return Err(failure(exit, m.get(key)));
    }
}

/// `weavr remote forget`: `wanted` is an id or a name, whatever its case.
pub(crate) async fn forget(
    conn: &mut Connection,
    paths: &StatePaths,
    m: &Messages,
    wanted: &str,
) -> Outcome {
    account_needed(paths, m)?;
    let browsers = status_now(conn, paths, m).await?.browsers;
    let name = wanted.to_lowercase();
    let mut found = browsers
        .iter()
        .filter(|b| b.id == wanted || b.label.to_lowercase() == name);
    let browser = match (found.next(), found.next()) {
        (Some(one), None) => one,
        (None, _) => {
            let args = [("browser", wanted)];
            return Err(failure(
                EXIT_UNREACHABLE,
                m.fmt("error.remote_browser_unknown", &args),
            ));
        }
        (Some(first), Some(second)) => {
            let ids = [first, second].into_iter().chain(found);
            let ids: Vec<String> = ids.map(|b| printable(&b.id)).collect();
            let args = [("browser", wanted), ("ids", &ids.join(", "))];
            return Err(failure(
                EXIT_USAGE,
                m.fmt("error.remote_browser_ambiguous", &args),
            ));
        }
    };
    let request = Request::RemoteForget {
        browser: browser.id.clone(),
    };
    match call(conn, m, request).await? {
        Response::RemoteForgotten(done) => {
            let name = shown(&browser.label, &browser.id);
            let text = forgotten(m, paths, &name, &done, usize::MAX);
            say_cut(text, done.saved)
        }
        other => Err(reply_failure(m, paths, other)),
    }
}

fn say_cut(text: String, saved: bool) -> Outcome {
    if !saved {
        return Err(failure(EXIT_UNEXPECTED, text));
    }
    println!("{text}");
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use super::*;

    #[test]
    fn time_is_said_in_words_of_the_language() {
        const MINUTE: i64 = 60_000;
        let (en, tr) = (Messages::for_language("en"), Messages::for_language("tr"));
        for (ms, english, turkish) in [
            (-5, "for less than a minute", "1 dakikadan kısa süredir"),
            (
                MINUTE - 1,
                "for less than a minute",
                "1 dakikadan kısa süredir",
            ),
            (MINUTE, "for 1 min", "1 dakikadır"),
            (59 * MINUTE, "for 59 min", "59 dakikadır"),
            (60 * MINUTE, "for 1 h", "1 saattir"),
            (65 * MINUTE, "for 1 h 5 min", "1 saat 5 dakikadır"),
            (24 * 60 * MINUTE, "for 1 d", "1 gündür"),
        ] {
            assert_eq!(lasted(&en, ms), english);
            assert_eq!(lasted(&tr, ms), turkish);
        }
    }

    /// Who can type here can do anything here, so nothing else is promised.
    #[test]
    fn a_cut_names_what_goes_on_and_promises_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let paths = StatePaths::at(dir.path());
        let done = RemoteCut {
            saved: true,
            used: true,
            typed_in: (1..=8).map(|n| format!("is-{n}")).collect(),
        };
        for (language, yours, code) in [
            ("en", "treat this computer as compromised", "code"),
            ("tr", "bu bilgisayarı ele geçirilmiş say", "kod"),
        ] {
            let m = Messages::for_language(language);
            let all = [
                cut(&m, &paths, &done, FEW),
                forgotten(&m, &paths, "Chrome", &done, FEW),
                forgotten(&m, &paths, "Chrome", &RemoteCut::default(), FEW),
                m.fmt("tui.browsers.ask", &[("browser", "Chrome")]),
            ];
            for text in &all {
                assert!(text.contains(yours), "{text}");
                assert!(!text.contains(code), "{text}");
            }
            assert!(all[0].contains("is-6 … +2") && !all[0].contains("is-7"));
            assert!(cut(&m, &paths, &done, usize::MAX).contains("is-8"));
            let nobody = RemoteCut {
                saved: true,
                ..RemoteCut::default()
            };
            assert_eq!(cut(&m, &paths, &nobody, FEW), m.get("remote.turned_off"));
        }
    }

    #[test]
    fn a_browser_without_a_name_is_shown_by_its_id() {
        assert_eq!(shown("Chrome · Android", "rbr_1"), "Chrome · Android");
        assert_eq!(shown("", "rbr_1"), "rbr_1");
        assert_eq!(shown(" \u{7} ", "rbr_1"), "rbr_1");
    }
}
