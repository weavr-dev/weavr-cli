//! `weavr update` (`update-1`). The local service looks, checks and installs; this surface
//! says what came of it.

use crate::commands::{
    EXIT_REFUSED, EXIT_UNEXPECTED, EXIT_UNREACHABLE, Failure, Outcome, call, failure, print_json,
    unexpected,
};
use crate::ipc::{Connection, Request, Response, UpdateView};
use crate::messages::Messages;
use crate::output::iso8601_utc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Ask {
    Now,
    Look,
    Automatic(bool),
}

impl Ask {
    pub(crate) fn of(check: bool, on: bool, off: bool) -> Ask {
        match (check, on, off) {
            (true, ..) => Ask::Look,
            (_, true, _) => Ask::Automatic(true),
            (_, _, true) => Ask::Automatic(false),
            _ => Ask::Now,
        }
    }
}

/// Why the service did not do it, by its code.
pub(crate) fn why_not(m: &Messages, code: &str) -> Failure {
    let exit = match code {
        "refused_from_session"
        | "caller_unverified"
        | "update_not_a_release"
        | "update_managed"
        | "update_busy" => EXIT_REFUSED,
        "update_unreachable" => EXIT_UNREACHABLE,
        "update_list_unreadable"
        | "update_no_build"
        | "update_checksum"
        | "update_broken"
        | "update_not_writable"
        | "update_not_saved" => EXIT_UNEXPECTED,
        _ => return unexpected(m, code),
    };
    failure(exit, m.get(&format!("error.{code}")))
}

pub(crate) async fn run(conn: &mut Connection, m: &Messages, ask: Ask, json: bool) -> Outcome {
    if ask == Ask::Now && !json {
        eprintln!("{}", m.get("update.looking"));
    }
    let request = match ask {
        Ask::Now => Request::UpdateNow,
        Ask::Look => Request::UpdateStatus { look: true },
        Ask::Automatic(on) => Request::UpdateAutomatic { on },
    };
    let view = match call(conn, m, request).await? {
        Response::Update(view) => *view,
        Response::Error { code } => return Err(why_not(m, &code)),
        other => return Err(unexpected(m, format!("{other:?}"))),
    };
    tell(m, ask, json, &view)
}

pub(crate) fn tell(m: &Messages, ask: Ask, json: bool, view: &UpdateView) -> Outcome {
    if json {
        print_json(&as_json(view), m)?;
    }
    // The switch works whatever the last look came to.
    let problem = view.problem.as_deref();
    match problem.filter(|_| !matches!(ask, Ask::Automatic(_))) {
        Some(code) => Err(why_not(m, code)),
        None if json => Ok(()),
        None => {
            println!("{}", said(m, ask, view));
            Ok(())
        }
    }
}

fn as_json(view: &UpdateView) -> serde_json::Value {
    let checked = (view.checked_at_ms > 0).then(|| iso8601_utc(view.checked_at_ms));
    serde_json::json!({
        "automatic": view.automatic,
        "running": view.running,
        "installed": view.installed,
        "available": view.available,
        "checked_at": checked,
        "problem": view.problem,
        "app": view.app,
        "app_available": view.app_available,
    })
}

fn said(m: &Messages, ask: Ask, view: &UpdateView) -> String {
    let with = |key: &str, build: &str| m.fmt(key, &[("build", weavr_client::number(build))]);
    let ours = match (ask, &view.available, &view.installed) {
        (Ask::Automatic(true), ..) => m.get("update.on"),
        (Ask::Automatic(false), ..) => m.get("update.off"),
        (_, Some(build), _) => with("update.available", build),
        (_, None, Some(build)) => with("update.installed", build),
        (_, None, None) => with("update.current", &view.running),
    };
    match (&view.app, &view.app_available) {
        (Some(build), _) => format!("{ours}\n{}", with("update.app", build)),
        (None, Some(build)) => format!("{ours}\n{}", with("update.app_available", build)),
        (None, None) => ours,
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn every_reason_has_words_in_both_languages() {
        for lang in ["en", "tr"] {
            let m = Messages::for_language(lang);
            for code in [
                "update_not_a_release",
                "update_managed",
                "update_busy",
                "update_unreachable",
                "update_list_unreadable",
                "update_no_build",
                "update_checksum",
                "update_broken",
                "update_not_writable",
                "update_not_saved",
            ] {
                let text = why_not(&m, code).message;
                assert!(!text.contains(code), "{lang} {text}");
            }
        }
    }

    #[test]
    fn what_was_found_is_said_first() {
        let m = Messages::for_language("en");
        let view = |available: Option<&str>, installed: Option<&str>| UpdateView {
            running: "1.0.1+aaaaaaa".into(),
            available: available.map(Into::into),
            installed: installed.map(Into::into),
            ..UpdateView::default()
        };
        let now = said(&m, Ask::Now, &view(None, Some("1.0.2+bbbbbbb")));
        assert!(now.contains("Weavr 1.0.2 is installed"), "{now}");
        let look = said(
            &m,
            Ask::Look,
            &view(Some("1.0.3+ccccccc"), Some("1.0.2+bbbbbbb")),
        );
        assert!(look.contains("Weavr: 1.0.3.") && look.contains("weavr update"));
        let mut app = view(None, None);
        app.app = Some("1.0.4+ddddddd".into());
        let both = said(&m, Ask::Now, &app);
        assert!(
            both.contains("(1.0.1)") && both.contains("app 1.0.4 is") && !both.contains("ddddddd")
        );
        let same = said(&m, Ask::Look, &view(None, None));
        assert!(same.contains("up to date (1.0.1)"), "{same}");
    }
}
