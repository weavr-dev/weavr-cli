//! `weavr sessions`, `weavr session …`, the list of workspaces and the end of the service.

use weavr_types::SessionState;

use super::{
    DEFAULT_SIZE, EXIT_REFUSED, EXIT_UNEXPECTED, EXIT_USAGE, Outcome, bad_alias, call, confirm,
    connect_failure, failure, not_found, print_json, resolve_target, start_failure, stop_service,
    unexpected,
};
use crate::ipc::{self, ConnectError, Connection, Request, Response, SessionView};
use crate::messages::Messages;
use crate::output::{SessionJson, ago, aligned, iso8601_utc, now_ms, sessions_table};
use crate::paths::StatePaths;

pub(super) async fn list(conn: &mut Connection, m: &Messages, json: bool) -> Outcome {
    let Response::Sessions { sessions } = call(conn, m, Request::ListSessions).await? else {
        return Err(unexpected(m, "unexpected reply"));
    };
    if json {
        return print_json(
            &sessions.iter().map(SessionJson::from).collect::<Vec<_>>(),
            m,
        );
    }
    println!("{}", sessions_table(&sessions, m, now_ms()));
    Ok(())
}

pub(super) async fn start(
    conn: &mut Connection,
    m: &Messages,
    name: Option<String>,
    cwd: Option<std::path::PathBuf>,
    json: bool,
    command: Vec<String>,
) -> Outcome {
    let cwd = match cwd {
        Some(dir) => std::path::absolute(dir),
        None => std::env::current_dir(),
    }
    .map_err(|e| unexpected(m, e))?;
    let mut words = command.into_iter();
    let program = words.next();
    let (named, folder) = (program.clone(), cwd.clone());
    let request = Request::StartSession {
        alias: name.clone(),
        program,
        args: words.collect(),
        cwd,
        cols: DEFAULT_SIZE.0,
        rows: DEFAULT_SIZE.1,
    };
    match call(conn, m, request).await? {
        Response::Session { session } => said_started(m, &session, json),
        Response::Error { code } if code == "invalid_alias" => {
            Err(bad_alias(m, name.as_deref().unwrap_or_default()))
        }
        Response::Error { code } => {
            let program = named.unwrap_or_default();
            Err(start_failure(m, &code, &program, &folder))
        }
        other => Err(unexpected(m, format!("{other:?}"))),
    }
}

pub(super) fn said_started(m: &Messages, session: &SessionView, json: bool) -> Outcome {
    if json {
        return print_json(&SessionJson::from(session), m);
    }
    let values = [("alias", &*session.alias), ("id", &*session.id)];
    println!("{}", m.fmt("session.started", &values));
    Ok(())
}

pub(super) async fn terminate(
    conn: &mut Connection,
    m: &Messages,
    target: &str,
    yes: bool,
) -> Outcome {
    let session = resolve_target(conn, m, target).await?;
    let ended = session.state != SessionState::Running;
    let texts = ("error.confirm_terminate", "prompt.terminate");
    confirm(m, yes || ended, texts, &[("alias", &session.alias)])?;
    match call(
        conn,
        m,
        Request::Terminate {
            target: session.id.clone(),
        },
    )
    .await?
    {
        Response::Session { session } => {
            println!(
                "{}",
                m.fmt(
                    "session.terminated",
                    &[("alias", &session.alias), ("id", &session.id)]
                )
            );
            Ok(())
        }
        Response::NotFound => Err(not_found(m, target)),
        _ => Err(failure(EXIT_UNEXPECTED, m.get("error.terminate_failed"))),
    }
}

pub(super) async fn rename(
    conn: &mut Connection,
    m: &Messages,
    target: &str,
    alias: &str,
) -> Outcome {
    let session = resolve_target(conn, m, target).await?;
    match call(
        conn,
        m,
        Request::Rename {
            target: session.id.clone(),
            alias: alias.to_owned(),
        },
    )
    .await?
    {
        Response::Session { session } => {
            println!(
                "{}",
                m.fmt(
                    "session.renamed",
                    &[("id", &session.id), ("alias", &session.alias)]
                )
            );
            Ok(())
        }
        Response::Error { code } if code == "invalid_alias" => Err(failure(
            EXIT_USAGE,
            m.fmt("error.invalid_alias", &[("alias", alias)]),
        )),
        Response::NotFound => Err(not_found(m, target)),
        other => Err(unexpected(m, format!("{other:?}"))),
    }
}

pub(super) async fn describe(
    conn: &mut Connection,
    m: &Messages,
    target: &str,
    text: &str,
) -> Outcome {
    let session = resolve_target(conn, m, target).await?;
    let request = Request::Describe {
        target: session.id,
        description: text.to_owned(),
    };
    let refused = |key: &str| Err(failure(EXIT_REFUSED, m.get(key)));
    match call(conn, m, request).await? {
        Response::Session { session } => {
            let said = match &session.description {
                Some(description) => m.fmt(
                    "session.described",
                    &[("alias", &session.alias), ("description", description)],
                ),
                None => m.fmt("session.undescribed", &[("alias", &session.alias)]),
            };
            println!("{said}");
            Ok(())
        }
        Response::NotFound => Err(not_found(m, target)),
        Response::Error { code } => match code.as_str() {
            "invalid_description" => Err(failure(EXIT_USAGE, m.get("error.invalid_description"))),
            "refused_from_session" => refused("error.describe_from_session"),
            "caller_unverified" => refused("error.caller_unverified"),
            _ => Err(unexpected(m, code)),
        },
        other => Err(unexpected(m, format!("{other:?}"))),
    }
}

pub(super) async fn workspace_list(conn: &mut Connection, m: &Messages, json: bool) -> Outcome {
    let Response::Workspaces { workspaces } = call(conn, m, Request::ListWorkspaces).await? else {
        return Err(unexpected(m, "unexpected reply"));
    };
    if json {
        let rows: Vec<serde_json::Value> = workspaces
            .iter()
            .map(|w| {
                serde_json::json!({
                    "path": w.path.to_string_lossy(),
                    "tabs": w.tabs,
                    "sessions_running": w.sessions_running,
                    "updated_at": iso8601_utc(w.updated_at_ms),
                })
            })
            .collect();
        return print_json(&rows, m);
    }
    if workspaces.is_empty() {
        println!("{}", m.get("workspaces.empty"));
        return Ok(());
    }
    let mut lines = vec![m.get("workspaces.header")];
    for w in &workspaces {
        lines.push(format!(
            "{}\t{}\t{}\t{}",
            w.path.display(),
            w.tabs,
            w.sessions_running,
            ago(m, w.updated_at_ms, now_ms())
        ));
    }
    println!("{}", aligned(&lines.join("\n")));
    Ok(())
}

/// K-12: stops the service; never starts one just to stop it.
pub(super) async fn daemon_stop(paths: &StatePaths, m: &Messages, yes: bool) -> Outcome {
    let running = match ipc::connect(paths).await {
        Ok(mut conn) => match call(&mut conn, m, Request::ListSessions).await? {
            Response::Sessions { sessions } => Some(
                sessions
                    .iter()
                    .filter(|s| s.state == SessionState::Running)
                    .count(),
            ),
            other => return Err(unexpected(m, format!("{other:?}"))),
        },
        Err(ConnectError::NotRunning) => {
            println!("{}", m.get("daemon.not_running"));
            return Ok(());
        }
        // Another version cannot list its sessions to us, but it can still be stopped.
        Err(ConnectError::Incompatible { .. }) => None,
        Err(e) => return Err(connect_failure(m, paths, e)),
    };
    let texts = match running {
        Some(_) => ("error.confirm_daemon_stop", "prompt.daemon_stop"),
        None => (
            "error.confirm_daemon_stop_other_version",
            "prompt.daemon_stop_other_version",
        ),
    };
    let count = running.unwrap_or_default().to_string();
    confirm(m, yes || running == Some(0), texts, &[("count", &count)])?;
    stop_service(paths, m).await?;
    println!("{}", m.get("daemon.stopped"));
    Ok(())
}
