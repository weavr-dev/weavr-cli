//! Logging in and out, the devices of the account, and `weavr status`.

use super::{
    Failure, Outcome, account_failure, account_here, browser_url, call, confirm, open_browser,
    print_json, printable, remote_failure, text_field, unexpected,
};
use crate::ipc::{Connection, Request, Response};
use crate::messages::Messages;
use crate::output::iso8601_utc;
use crate::paths::StatePaths;
use crate::{account, login};

pub(super) async fn log_in(
    paths: &StatePaths,
    m: &Messages,
    server: Option<String>,
    name: Option<String>,
    dev: Option<String>,
) -> Outcome {
    let server = server.unwrap_or_else(login::default_server);
    let name = name.unwrap_or_else(login::computer_name);
    let start = login::begin(paths, m, server, name, dev.as_deref()).await?;
    let Some(pending) = start else {
        let existing = account_here(paths, m)?;
        let args = [
            ("login", existing.login.as_str()),
            ("server", existing.server.as_str()),
        ];
        println!("{}", m.fmt("login.already", &args));
        return Ok(());
    };
    if dev.is_none() {
        let (url, code) = (
            printable(&pending.start.verification_uri),
            printable(&pending.start.user_code),
        );
        println!(
            "{}",
            m.fmt(
                "login.open",
                &[("url", url.as_str()), ("code", code.as_str())]
            )
        );
        if let Some(safe) = browser_url(&pending.start.verification_uri) {
            open_browser(safe);
        }
    }
    let new = pending.finish(m, paths).await?;
    let args = [
        ("login", new.login.as_str()),
        ("name", new.device_name.as_str()),
    ];
    println!("{}", m.fmt("login.done", &args));
    Ok(())
}

/// Asks the service about the account or its devices; `about` is the device a person named.
async fn account_call(
    conn: &mut Connection,
    m: &Messages,
    server: &str,
    about: &str,
    request: Request,
) -> Result<Response, Failure> {
    match call(conn, m, request).await? {
        reply @ (Response::Error { .. } | Response::RelayRefused { .. }) => {
            Err(account_failure(m, server, about, remote_failure, reply))
        }
        reply => Ok(reply),
    }
}

pub(super) async fn logout(conn: &mut Connection, paths: &StatePaths, m: &Messages) -> Outcome {
    let Some(current) = account::load(paths) else {
        println!("{}", m.get("whoami.local"));
        return Ok(());
    };
    let reply = account_call(conn, m, &current.server, "", Request::Logout).await?;
    if let Response::LoggedOut { relay: Some(e) } = reply {
        eprintln!("{}", remote_failure(m, &current.server, e).message);
    }
    println!("{}", m.get("login.logged_out"));
    Ok(())
}

pub(super) async fn whoami(conn: &mut Connection, paths: &StatePaths, m: &Messages) -> Outcome {
    let Some(current) = account::load(paths) else {
        println!("{}", m.get("whoami.local"));
        return Ok(());
    };
    account_call(conn, m, &current.server, "", Request::AccountCheck).await?;
    let args = [
        ("login", current.login.as_str()),
        ("name", current.device_name.as_str()),
        ("server", current.server.as_str()),
    ];
    println!("{}", m.fmt("whoami.account", &args));
    Ok(())
}

pub(super) async fn devices_list(
    conn: &mut Connection,
    paths: &StatePaths,
    m: &Messages,
    json: bool,
) -> Outcome {
    let server = account_here(paths, m)?.server;
    let reply = account_call(conn, m, &server, "", Request::Devices).await?;
    let Response::Json { value: list } = reply else {
        return Err(unexpected(m, format!("{reply:?}")));
    };
    if json {
        return print_json(&list, m);
    }
    println!("{}", m.get("devices.header"));
    for d in list.as_array().into_iter().flatten() {
        let state = if d.get("connected").and_then(serde_json::Value::as_bool) == Some(true) {
            m.get("devices.connected")
        } else {
            m.fmt(
                "devices.last_seen",
                &[("time", &text_field(d, "last_seen_at"))],
            )
        };
        let here = if d.get("current").and_then(serde_json::Value::as_bool) == Some(true) {
            m.get("devices.this")
        } else {
            String::new()
        };
        println!(
            "{}\t{}\t{}\t{}",
            printable(&text_field(d, "name")),
            printable(&text_field(d, "os")),
            state,
            here
        );
    }
    Ok(())
}

/// The id and name of the device named or identified by `wanted`.
async fn device(
    conn: &mut Connection,
    m: &Messages,
    server: &str,
    wanted: &str,
) -> Result<(String, String), Failure> {
    let request = Request::DeviceFind {
        device: wanted.to_owned(),
    };
    match account_call(conn, m, server, wanted, request).await? {
        Response::Json { value } => Ok((text_field(&value, "id"), text_field(&value, "name"))),
        other => Err(unexpected(m, format!("{other:?}"))),
    }
}

pub(super) async fn devices_rename(
    conn: &mut Connection,
    paths: &StatePaths,
    m: &Messages,
    wanted: &str,
    name: &str,
) -> Outcome {
    let server = account_here(paths, m)?.server;
    let (id, _) = device(conn, m, &server, wanted).await?;
    let request = Request::DeviceRename {
        device: id,
        name: name.to_owned(),
    };
    account_call(conn, m, &server, wanted, request).await?;
    println!("{}", m.fmt("devices.renamed", &[("name", name)]));
    Ok(())
}

pub(super) async fn devices_remove(
    conn: &mut Connection,
    paths: &StatePaths,
    m: &Messages,
    wanted: &str,
    yes: bool,
) -> Outcome {
    let server = account_here(paths, m)?.server;
    let (id, name) = device(conn, m, &server, wanted).await?;
    let texts = ("error.confirm_device_remove", "prompt.device_remove");
    confirm(m, yes, texts, &[("name", &name)])?;
    account_call(
        conn,
        m,
        &server,
        wanted,
        Request::DeviceRemove { device: id },
    )
    .await?;
    println!("{}", m.fmt("devices.removed", &[("name", &name)]));
    Ok(())
}

pub(super) async fn status(
    conn: &mut Connection,
    paths: &StatePaths,
    m: &Messages,
    json: bool,
) -> Outcome {
    let current = account::load(paths);
    let state = match call(conn, m, Request::LinkStatus).await? {
        Response::Link { state } => state,
        other => return Err(unexpected(m, format!("{other:?}"))),
    };
    if json {
        let out = serde_json::json!({
            "logged_in": current.is_some(),
            "login": current.as_ref().map(|a| a.login.clone()),
            "server": current.as_ref().map(|a| a.server.clone()),
            "link": state,
        });
        println!(
            "{}",
            serde_json::to_string_pretty(&out).map_err(|e| unexpected(m, e))?
        );
        return Ok(());
    }
    let Some(current) = current else {
        println!("{}", m.get("status.local"));
        return Ok(());
    };
    let server = current.server.as_str();
    let line = match state {
        crate::ipc::LinkState::Connected { since_ms } => {
            let since = iso8601_utc(since_ms);
            m.fmt(
                "status.connected",
                &[
                    ("login", current.login.as_str()),
                    ("server", server),
                    ("since", &since),
                ],
            )
        }
        crate::ipc::LinkState::Disconnected {
            retry_in_secs,
            detail,
        } => {
            let seconds = retry_in_secs.to_string();
            m.fmt(
                "status.disconnected",
                &[
                    ("server", server),
                    ("seconds", &seconds),
                    ("detail", &detail),
                ],
            )
        }
        crate::ipc::LinkState::Removed => m.get("status.removed"),
        crate::ipc::LinkState::CredentialMissing => m.get("status.credential_missing"),
        crate::ipc::LinkState::Connecting | crate::ipc::LinkState::Local => {
            m.fmt("status.connecting", &[("server", server)])
        }
    };
    println!("{line}");
    Ok(())
}
