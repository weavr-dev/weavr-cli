//! `weavr grant`, `weavr grants`, `weavr revoke` (`policy-1` §8). Making and taking back grants
//! goes through the local service, which owns the sessions and checks that a person asks
//! (OQ-19), and asks the relay for the lists.

use std::path::PathBuf;

use serde_json::Value;
use weavr_client::Held;
use weavr_types::{ApprovalMode, Capability, Scope};

use crate::commands::{
    EXIT_REFUSED, EXIT_UNEXPECTED, EXIT_UNREACHABLE, EXIT_USAGE, Failure, Outcome, account_failure,
    account_here, ambiguous, call, confirmed, failure, interactive, logged_in, not_found,
    print_json, printable, remote_failure, text_field, unexpected,
};
use crate::ipc::{Connection, Request, Response, ShareWhat};
use crate::messages::Messages;
use crate::output::{iso8601_utc, now_ms};
use crate::paths::StatePaths;

/// Default grant length when none is given (`policy-1` §5).
const DEFAULT_SECS: i64 = 3600;

/// Stands for the whole team where a login goes; the login itself is written `@everyone`.
const EVERYONE: &str = "everyone";

/// What an owner can keep for themselves when they let somebody ask (`policy-3`), the most first,
/// with its name in the command. A new grant starts with the second.
pub(crate) const APPROVALS: [(&str, ApprovalMode); 4] = [
    ("both", ApprovalMode::ManualBoth),
    ("questions", ApprovalMode::Manual),
    ("answers", ApprovalMode::AutoIntake),
    ("nothing", ApprovalMode::Auto),
];

/// What the owner approves, in a few words.
pub(crate) fn approves(m: &Messages, mode: ApprovalMode) -> String {
    m.get(&format!("grant.approve.{}", mode.as_str()))
}

/// What that means, said before it is saved.
pub(crate) fn approval_means(m: &Messages, mode: ApprovalMode) -> String {
    m.get(&format!("grant.means.{}", mode.as_str()))
}

/// What a command names: a session, a workspace's folder, or with neither the whole computer.
pub(crate) fn what(session: Option<String>, workspace: Option<PathBuf>) -> ShareWhat {
    match (session, workspace) {
        (Some(session), _) => ShareWhat::Session(session),
        (None, Some(folder)) => {
            ShareWhat::Workspace(std::path::absolute(&folder).unwrap_or(folder))
        }
        (None, None) => ShareWhat::Device,
    }
}

pub(crate) struct Wanted {
    /// `@login`, or [`EVERYONE`].
    pub grantee: String,
    pub what: ShareWhat,
    pub ask: bool,
    pub capabilities: Vec<String>,
    pub duration: Option<String>,
    /// At which of the two steps its owner is asked: a name of [`APPROVALS`].
    pub approve: Option<String>,
    pub team: Option<String>,
    pub yes: bool,
    pub json: bool,
}

/// The service's refusal codes as this surface says them.
pub(crate) fn service_failure(m: &Messages, target: &str, reply: Response) -> Failure {
    let code = match reply {
        Response::NotFound => {
            return not_found(m, target);
        }
        Response::Ambiguous { candidates } => return ambiguous(m, target, &candidates),
        Response::Error { code } => code,
        other => return unexpected(m, format!("{other:?}")),
    };
    let (exit, key) = match code.as_str() {
        "refused_from_session" => (EXIT_REFUSED, "error.refused_from_session"),
        "caller_unverified" => (EXIT_REFUSED, "error.caller_unverified"),
        "invalid_request" | "unsupported_request" => (EXIT_UNEXPECTED, "error.older_service"),
        "not_logged_in" => (EXIT_USAGE, "error.login_needed"),
        "credential_missing" => (EXIT_USAGE, "error.credential_missing"),
        "server:not_teammate" => (EXIT_REFUSED, "error.grant_not_teammate"),
        "server:team_required" => (EXIT_USAGE, "error.grant_team_required"),
        "server:capability_unavailable" => (EXIT_REFUSED, "error.grant_unavailable"),
        "server:team_policy_denied" => (EXIT_REFUSED, "error.grant_team_policy"),
        "server:invalid_duration" => (EXIT_USAGE, "error.grant_duration"),
        "server:not_found" => (EXIT_UNREACHABLE, "error.grant_not_found"),
        "server:unauthenticated" | "server:device_only" => (EXIT_REFUSED, "error.device_removed"),
        "server:unsupported" => (EXIT_USAGE, "error.grant_server_old"),
        "earlier_grant_kept" => (EXIT_UNREACHABLE, "error.grant_earlier_kept"),
        "server:unreachable" => (EXIT_UNREACHABLE, "error.grant_unreachable"),
        "server:unanswered" => (EXIT_UNREACHABLE, "error.server_unanswered"),
        "server:invalid_request" => (EXIT_USAGE, "error.grant_invalid"),
        _ => return unexpected(m, code),
    };
    failure(exit, m.fmt(key, &[("login", target)]))
}

fn capability_text(m: &Messages, c: Capability) -> String {
    m.get(&format!("capability.{}", c.as_str()))
}

/// What the grant will hold: the `--ask` bundle and/or single capabilities.
fn wanted_capabilities(m: &Messages, w: &Wanted) -> Result<Vec<Capability>, Failure> {
    let mut caps = Vec::new();
    if w.ask {
        caps.extend(weavr_types::bundle("ask").unwrap_or_default());
    }
    for name in &w.capabilities {
        match Capability::parse(name) {
            Some(c) => caps.push(c),
            None => {
                return Err(failure(
                    EXIT_USAGE,
                    m.fmt("error.capability_unknown", &[("name", &printable(name))]),
                ));
            }
        }
    }
    if caps.is_empty() {
        return Err(failure(EXIT_USAGE, m.get("error.grant_what")));
    }
    Ok(weavr_types::normalize(&caps))
}

fn human_duration(secs: i64) -> String {
    match secs {
        s if s % 86_400 == 0 => format!("{}d", s / 86_400),
        s if s % 3600 == 0 => format!("{}h", s / 3600),
        s if s % 60 == 0 => format!("{}m", s / 60),
        s => format!("{s}s"),
    }
}

/// What a wide or lasting grant means, said before it is saved (P-5): sessions and people that
/// come later, and no end.
pub(crate) fn consequences(
    m: &Messages,
    everyone: bool,
    what: &ShareWhat,
    unlimited: bool,
) -> Vec<String> {
    let mut lines = Vec::new();
    match what {
        ShareWhat::Session(_) => {}
        ShareWhat::Workspace(_) => lines.push(m.get("grant.means_workspace")),
        ShareWhat::Device => lines.push(m.get("grant.means_device")),
    }
    if everyone {
        lines.push(m.get("grant.means_everyone"));
    }
    if unlimited {
        lines.push(m.get("grant.means_unlimited"));
    }
    lines
}

pub async fn grant(conn: &mut Connection, paths: &StatePaths, m: &Messages, w: Wanted) -> Outcome {
    logged_in(conn, paths, m).await?;
    let capabilities = wanted_capabilities(m, &w)?;
    let asks = capabilities.contains(&Capability::Ask);
    let mode = match w.approve.as_deref() {
        None => APPROVALS[1].1,
        Some(name) => {
            let known = APPROVALS.iter().find(|(known, _)| *known == name);
            let unknown = || m.fmt("error.approve_unknown", &[("name", &printable(name))]);
            known.ok_or_else(|| failure(EXIT_USAGE, unknown()))?.1
        }
    };
    // Who may not ask gives nothing to approve.
    let mode = if asks { mode } else { ApprovalMode::Manual };
    let duration_secs = match w.duration.as_deref() {
        None => Some(DEFAULT_SECS),
        Some("unlimited") => None,
        Some(text) => Some(crate::team::duration(m, text)?),
    };
    // What it names, as the preview says it; the service looks it up again when it saves.
    let (what, name) = match &w.what {
        ShareWhat::Session(target) => {
            let target = target.clone();
            match call(
                conn,
                m,
                Request::Resolve {
                    target: target.clone(),
                },
            )
            .await?
            {
                Response::Session { session } => {
                    let name = format!("\"{}\"", printable(&session.alias));
                    (ShareWhat::Session(session.id), name)
                }
                other => return Err(service_failure(m, &target, other)),
            }
        }
        ShareWhat::Workspace(folder) => {
            let folder = printable(&folder.display().to_string());
            (
                w.what.clone(),
                m.fmt("grant.workspace", &[("name", &folder)]),
            )
        }
        ShareWhat::Device => (ShareWhat::Device, m.get("grant.device")),
    };
    let everyone = w.grantee == EVERYONE;
    // A whole team is named before it is let in, and so is the team a person is let in through
    // where there are several.
    let team = match (&w.team, everyone) {
        (None, false) => crate::team::shared_with(paths, m, &w.grantee).await?,
        (wanted, _) => Some(crate::team::chosen(paths, m, wanted.as_deref()).await?),
    };
    let who = match &team {
        Some((_, name)) if everyone => m.fmt("grant.everyone", &[("team", &printable(name))]),
        _ => format!("@{}", printable(w.grantee.trim_start_matches('@'))),
    };
    let through = team
        .as_ref()
        .filter(|_| !everyone)
        .map(|(_, name)| m.fmt("grant.team", &[("team", &printable(name))]));
    // The preview says what will and will not be possible before anything is saved (AC-10).
    let preview = weavr_types::preview(&capabilities);
    let mut lines = vec![m.fmt("grant.preview_can", &[("login", &who), ("alias", &name)])];
    for c in &preview.can {
        lines.push(format!("  ✓ {}", capability_text(m, *c)));
    }
    lines.push(m.get("grant.preview_cannot"));
    for c in &preview.cannot {
        lines.push(format!("  ✗ {}", capability_text(m, *c)));
    }
    lines.extend(through.clone());
    lines.extend(asks.then(|| approval_means(m, mode)));
    lines.extend(consequences(m, everyone, &what, duration_secs.is_none()));
    if let Some(secs) = duration_secs {
        let duration = human_duration(secs);
        lines.push(m.fmt("grant.preview_until", &[("duration", &duration)]));
    }
    let preview_text = lines.join("\n");
    if !w.yes {
        if !interactive() {
            println!("{preview_text}");
            return Err(failure(EXIT_USAGE, m.get("error.confirm_grant")));
        }
        eprintln!("{preview_text}");
        if !confirmed(&m.get("prompt.grant")) {
            return Err(failure(EXIT_USAGE, m.get("error.cancelled")));
        }
    }
    let request = Request::Grant {
        grantee: (!everyone).then(|| w.grantee.trim_start_matches('@').to_owned()),
        what: what.clone(),
        capabilities,
        duration_secs,
        mode,
        team: team.map(|(id, _)| id),
    };
    match call(conn, m, request).await? {
        // Making a grant never answers "not found" on a relay that has grants: an older one.
        Response::Error { code } if code == "server:not_found" => {
            let server = crate::account::load(paths)
                .map(|a| a.server)
                .unwrap_or_default();
            Err(failure(
                EXIT_USAGE,
                m.fmt("error.server_unsupported", &[("server", &server)]),
            ))
        }
        Response::NotFound if matches!(what, ShareWhat::Workspace(_)) => Err(failure(
            EXIT_UNREACHABLE,
            m.fmt("error.workspace_unknown", &[("name", &name)]),
        )),
        Response::Json { value } => {
            if w.json {
                return print_json(&value, m);
            }
            let until = until(m, &value);
            println!(
                "{}",
                m.fmt(
                    "grant.saved",
                    &[("login", &who), ("alias", &name), ("until", &until)]
                )
            );
            if let Some(through) = through {
                println!("{through}");
            }
            Ok(())
        }
        other => Err(service_failure(m, &who, other)),
    }
}

fn until(m: &Messages, grant: &Value) -> String {
    match grant["expires_at"].as_str() {
        Some(end) => m.fmt("grant.until", &[("time", &printable(end))]),
        None => m.get("grant.no_end"),
    }
}

/// The shared session, workspace or computer of a listed grant.
fn place(m: &Messages, grant: &Value) -> String {
    let name = printable(&text_field(grant, "session_alias"));
    match grant["scope"]["kind"].as_str() {
        Some("workspace") => m.fmt("grant.workspace", &[("name", &name)]),
        Some("device") => m.get("grant.device"),
        _ => name,
    }
}

async fn fetch(conn: &mut Connection, paths: &StatePaths, m: &Messages) -> Result<Value, Failure> {
    let server = account_here(paths, m)?.server;
    match call(conn, m, Request::Grants).await? {
        Response::Json { value } => Ok(value),
        other => Err(account_failure(m, &server, "", remote_failure, other)),
    }
}

/// This computer's own copy of the grants it made. A service from before it could be asked
/// keeps it in the same file.
pub(crate) async fn held(conn: &mut Connection, paths: &StatePaths) -> Vec<Held> {
    match conn.call(Request::SharesHere).await {
        Ok(Response::Shares { shares }) => shares,
        _ => weavr_client::held_grants(paths),
    }
}

/// The grants this computer's account gave, to find the one a person names. A service from
/// before it could list them still takes them back by id; the copy it keeps has this
/// computer's own.
async fn given(
    conn: &mut Connection,
    paths: &StatePaths,
    m: &Messages,
) -> Result<Vec<Value>, Failure> {
    let device = account_here(paths, m)?.device_name;
    let asked = conn.call(Request::Grants).await;
    if let Ok(Response::Error { code }) = &asked
        && crate::commands::unknown_to_service(code)
    {
        let listed = held(conn, paths).await.into_iter().map(|held| {
            let kind = held.scope().map(|s| match s {
                Scope::Session(_) => "session",
                Scope::Workspace(_) => "workspace",
                Scope::Device => "device",
            });
            serde_json::json!({
                "id": held.id, "grantee": held.grantee, "team": held.team,
                "scope": {"kind": kind}, "session_id": held.session_id,
                "session_alias": held.session_alias, "owner_device": device,
            })
        });
        return Ok(listed.collect());
    }
    let grants = fetch(conn, paths, m).await?;
    Ok(grants["given"].as_array().cloned().unwrap_or_default())
}

fn caps_of(m: &Messages, grant: &Value) -> String {
    grant["capabilities"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| c.as_str().and_then(Capability::parse))
        .map(|c| capability_text(m, c))
        .collect::<Vec<_>>()
        .join(", ")
}

pub async fn list(conn: &mut Connection, paths: &StatePaths, m: &Messages, json: bool) -> Outcome {
    let grants = fetch(conn, paths, m).await?;
    if json {
        return print_json(&grants, m);
    }
    let given = grants["given"].as_array().cloned().unwrap_or_default();
    let received = grants["received"].as_array().cloned().unwrap_or_default();
    println!("{}", m.get("grants.given"));
    if given.is_empty() {
        println!("  {}", m.get("grants.none"));
    }
    for g in &given {
        let who = match g["grantee"].as_str() {
            Some(login) => format!("@{}", printable(login)),
            None => m.fmt(
                "grant.everyone",
                &[("team", &printable(&text_field(g, "team")))],
            ),
        };
        let mode = ApprovalMode::parse(g["approval_mode"].as_str().unwrap_or_default());
        let asks = g["capabilities"].as_array();
        let asks = asks.is_some_and(|all| all.iter().any(|c| c == Capability::Ask.as_str()));
        let approve = match asks {
            true => format!(
                "\t{}",
                m.fmt("grant.approve", &[("what", &approves(m, mode))])
            ),
            false => String::new(),
        };
        let (place, caps, until) = (place(m, g), caps_of(m, g), until(m, g));
        println!("  {who}\t{place}\t{caps}\t{until}{approve}");
    }
    println!("{}", m.get("grants.received"));
    if received.is_empty() {
        println!("  {}", m.get("grants.none"));
    }
    for g in &received {
        // `@login/session` is how the session is asked; a wider grant has no such name.
        let gap = match g["scope"]["kind"].as_str() {
            Some("workspace" | "device") => "\t",
            _ => "/",
        };
        let owner = printable(&text_field(g, "owner"));
        let device = printable(&text_field(g, "owner_device"));
        let (place, caps, until) = (place(m, g), caps_of(m, g), until(m, g));
        println!("  @{owner}{gap}{place}\t{device}\t{caps}\t{until}");
    }
    Ok(())
}

/// What `weavr revoke` takes back.
pub(crate) struct Taken {
    pub targets: Vec<String>,
    /// A workspace or the whole computer instead of a session.
    pub wide: Option<ShareWhat>,
    pub capability: Option<String>,
    pub all: bool,
}

/// This device's grants for exactly that workspace, or for the whole computer, among those
/// the relay lists. The local copy only tells which folder a workspace's id stands for; when it
/// is lost, the name the workspace was shared under finds the grant, so it can always be ended.
fn wide_grants(paths: &StatePaths, copy: &[Held], given: &[Value], what: &ShareWhat) -> Vec<Value> {
    let device = crate::account::load(paths).map(|a| a.device_name);
    let known = |g: &Value| copy.iter().find(|h| g["id"] == h.id.as_str());
    let here = |g: &&Value| {
        g["scope"]["kind"] == what.kind() && device.as_deref() == g["owner_device"].as_str()
    };
    let same = |g: &&Value| match (what, known(g)) {
        (ShareWhat::Workspace(folder), Some(held)) => {
            held.workspace.as_deref() == Some(weavr_types::workspace_key(folder).as_str())
        }
        (ShareWhat::Workspace(folder), None) => folder
            .file_name()
            .is_some_and(|name| name.to_string_lossy() == text_field(g, "session_alias")),
        _ => true,
    };
    given.iter().filter(here).filter(same).cloned().collect()
}

/// Whom a grant is for, as `weavr revoke` names them.
fn is_for(grantee: Option<&str>, wanted: &str) -> bool {
    match grantee {
        None => wanted == EVERYONE,
        Some(login) => {
            wanted != EVERYONE && login.eq_ignore_ascii_case(wanted.trim_start_matches('@'))
        }
    }
}

/// How a sentence names them; `None` is everyone, as `weavr revoke --all` means it.
fn who_text(m: &Messages, who: Option<&str>) -> String {
    match who {
        Some(EVERYONE) | None => m.get("grant.everyone_short"),
        Some(login) => format!("@{}", printable(login.trim_start_matches('@'))),
    }
}

/// Whether a grant of the session, for `grantee`, still matters to whoever took back `who`'s:
/// the one for everyone lets that person in too, and one person's outlasts everyone's.
fn beside(grantee: Option<&str>, who: Option<&str>) -> bool {
    who.is_some_and(|who| grantee.is_some() == (who == EVERYONE))
}

/// The grants `who` has for the one terminal that `named` means, by id or name. Several
/// terminals of that name are refused with their ids, as `weavr ask` does: nobody may take one
/// for private while it was another that was meant.
fn grants_named<'a>(
    m: &Messages,
    given: &'a [Value],
    who: &str,
    named: &str,
) -> Result<Vec<&'a Value>, Failure> {
    let theirs = |key: &str| -> Vec<&'a Value> {
        let is = |g: &&Value| g["session_id"].is_string() && text_field(g, key) == named;
        let here = given.iter().filter(is);
        here.filter(|g| is_for(g["grantee"].as_str(), who))
            .collect()
    };
    // An id is only ever one terminal, whatever another one is called.
    let mut found = theirs("session_id");
    if found.is_empty() {
        found = theirs("session_alias");
    }
    let mut terminals: Vec<(String, String)> = found
        .iter()
        .map(|g| (text_field(g, "session_id"), text_field(g, "owner_device")))
        .collect();
    terminals.sort();
    terminals.dedup();
    if terminals.len() < 2 {
        return Ok(found);
    }
    let (login, alias) = (who_text(m, Some(who)), printable(named));
    let mut lines = vec![m.fmt(
        "error.revoke_ambiguous",
        &[("login", &login), ("alias", &alias)],
    )];
    let line =
        |(id, device): &(String, String)| format!("  {}  {}", printable(id), printable(device));
    lines.extend(terminals.iter().map(line));
    Err(failure(EXIT_USAGE, lines.join("\n")))
}

pub async fn revoke(
    conn: &mut Connection,
    paths: &StatePaths,
    m: &Messages,
    taken: Taken,
) -> Outcome {
    let Taken {
        targets,
        wide,
        capability,
        all,
    } = taken;
    if let Some(c) = capability.as_deref()
        && Capability::parse(c).is_none()
    {
        return Err(failure(
            EXIT_USAGE,
            m.fmt("error.capability_unknown", &[("name", &printable(c))]),
        ));
    }
    // The terminal the grants are for, where one is named.
    let mut terminal = None;
    let (who, what, ids): (Option<&str>, String, Vec<String>) =
        match (all, targets.as_slice(), &wide) {
            (true, [session], None) => {
                let request = Request::RevokeSession {
                    target: session.clone(),
                };
                return match call(conn, m, request).await? {
                    Response::Json { .. } => {
                        let alias = printable(session);
                        println!("{}", m.fmt("revoke.session", &[("alias", &alias)]));
                        say_what_still_reaches(conn, paths, m, None, session, session).await
                    }
                    other => Err(service_failure(m, session, other)),
                };
            }
            (false, [who, session], None) => {
                let given = given(conn, paths, m).await?;
                let grants = grants_named(m, &given, who, session)?;
                terminal = grants.first().map(|g| text_field(g, "session_id"));
                let ids = grants.iter().map(|g| text_field(g, "id")).collect();
                (Some(who), printable(session), ids)
            }
            (true, [], Some(wide)) | (false, [_], Some(wide)) => {
                let who = targets.first().map(String::as_str);
                let given = given(conn, paths, m).await?;
                let copy = held(conn, paths).await;
                let mut found = wide_grants(paths, &copy, &given, wide);
                found.retain(|g| who.is_none_or(|w| is_for(g["grantee"].as_str(), w)));
                let name = found.first().map(|g| place(m, g)).unwrap_or_default();
                let ids = found.iter().map(|g| text_field(g, "id")).collect();
                (who, name, ids)
            }
            _ => return Err(failure(EXIT_USAGE, m.get("error.revoke_usage"))),
        };
    if ids.is_empty() {
        return Err(failure(EXIT_UNREACHABLE, m.get("error.grant_not_found")));
    }
    for id in ids {
        let request = Request::Revoke {
            grant_id: id,
            capability: capability.clone(),
        };
        match call(conn, m, request).await? {
            Response::Json { .. } => {}
            other => return Err(service_failure(m, who.unwrap_or_default(), other)),
        }
    }
    let login = who_text(m, who);
    let gone = capability.as_deref().and_then(Capability::parse);
    let (key, gone) = match gone {
        Some(c) => ("revoke.capability", capability_text(m, c)),
        None => ("revoke.grant", String::new()),
    };
    let values = [
        ("login", login.as_str()),
        ("alias", &what),
        ("capability", &gone),
    ];
    println!("{}", m.fmt(key, &values));
    match (targets.as_slice(), terminal) {
        ([_, typed], Some(id)) => say_what_still_reaches(conn, paths, m, who, &id, typed).await,
        _ => Ok(()),
    }
}

/// After grants of a session are gone, others may still reach it: a workspace's or the
/// computer's, what everyone was given beside the one person `who`, or one person beside
/// everyone. Said, so that nobody takes it for private. The session is found by its id, or, if
/// it is on another computer, the one here that was `typed`.
async fn say_what_still_reaches(
    conn: &mut Connection,
    paths: &StatePaths,
    m: &Messages,
    who: Option<&str>,
    session: &str,
    typed: &str,
) -> Outcome {
    let terminal = printable(typed);
    let mut here = None;
    for target in [session, typed] {
        let target = target.to_owned();
        if let Response::Session { session } = call(conn, m, Request::Resolve { target }).await? {
            here = Some(session);
            break;
        }
    }
    let Some(session) = here else {
        return Ok(());
    };
    let key = weavr_types::workspace_key(&session.workspace);
    let now = iso8601_utc(now_ms());
    for g in held(conn, paths).await {
        let line = match g.scope() {
            Some(Scope::Workspace(_)) => "revoke.still_workspace",
            Some(Scope::Device) => "revoke.still_device",
            Some(Scope::Session(_)) if beside(g.grantee.as_deref(), who) => "revoke.still_terminal",
            _ => continue,
        };
        if g.holds(&now) && g.reaches(&session.id, &key) {
            let who = match &g.grantee {
                Some(login) => format!("@{}", printable(login)),
                None => m.fmt("grant.everyone", &[("team", &printable(&g.team))]),
            };
            let typed = g
                .grantee
                .as_ref()
                .map_or(EVERYONE.to_owned(), |_| who.clone());
            let args = [
                ("login", who.as_str()),
                ("typed", &typed),
                ("terminal", &terminal),
            ];
            println!("{}", m.fmt(line, &args));
        }
    }
    Ok(())
}
