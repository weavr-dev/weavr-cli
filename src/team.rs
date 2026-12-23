//! `weavr teams` and `weavr team …` (`team-1` §4). The rules (roles, invites, last owner) are the
//! relay's, and which team or member a name means is the service's; this only says them
//! (WR-ARC-02).

use std::path::Path;

use serde_json::Value;

use crate::TeamAction;
use crate::account::Account;
use crate::commands::{
    EXIT_REFUSED, EXIT_UNREACHABLE, EXIT_USAGE, Failure, Outcome, account_failure, account_here,
    ask, call, confirmed, connect_failure, failure, interactive, print_json, print_lost_notice,
    printable, remote_failure, text_field, unexpected, unknown_to_service,
};
use crate::ipc::{self, Connection, Request, Response};
use crate::messages::Messages;
use crate::paths::StatePaths;
use crate::remote::RemoteError;

/// The logged-in account and the service, which asks its relay.
struct Api {
    account: Account,
    conn: Connection,
}

/// A team or member as the service found it: by id, with the relay's own fields.
struct Found {
    id: String,
    team: Value,
    member: Value,
}

impl Api {
    /// `program`: starts the service if none runs. The interface always has one.
    async fn new(paths: &StatePaths, m: &Messages, program: Option<&Path>) -> Result<Api, Failure> {
        let account = account_here(paths, m)?;
        let conn = match program {
            Some(program) => crate::client::connect_or_start(paths, program).await,
            None => ipc::connect(paths).await,
        }
        .map_err(|e| connect_failure(m, paths, e))?;
        print_lost_notice(&conn, m);
        Ok(Api { account, conn })
    }

    /// Asks the service; `about` is the team a person named.
    async fn ask(
        &mut self,
        m: &Messages,
        about: &str,
        request: Request,
    ) -> Result<Response, Failure> {
        match call(&mut self.conn, m, request).await? {
            reply @ (Response::Error { .. } | Response::RelayRefused { .. }) => {
                let server = &self.account.server;
                Err(account_failure(m, server, about, team_failure, reply))
            }
            reply => Ok(reply),
        }
    }

    async fn value(&mut self, m: &Messages, request: Request) -> Result<Value, Failure> {
        match self.ask(m, "", request).await? {
            Response::Json { value } => Ok(value),
            other => Err(unexpected(m, format!("{other:?}"))),
        }
    }

    /// The account's teams, and the id of the one commands act on when none is named.
    async fn teams(&mut self, m: &Messages) -> Result<(Vec<Value>, Option<String>), Failure> {
        match self.ask(m, "", Request::Teams).await? {
            Response::Teams { teams, active } => Ok((teams, active)),
            other => Err(unexpected(m, format!("{other:?}"))),
        }
    }

    /// The team `wanted` names (name or id), or the active one, or the only one; and in it the
    /// member with a login (`@` optional).
    async fn find(
        &mut self,
        m: &Messages,
        wanted: Option<&str>,
        login: Option<&str>,
    ) -> Result<Found, Failure> {
        let request = Request::TeamFind {
            team: wanted.map(str::to_owned),
            member: login.map(str::to_owned),
        };
        let server = self.account.server.clone();
        match call(&mut self.conn, m, request).await? {
            Response::TeamFound { team, member } => Ok(Found {
                id: text_field(&team, "id"),
                team,
                member: member.unwrap_or_default(),
            }),
            Response::Error { code } if code == "member_not_found" => {
                let login = printable(login.unwrap_or_default());
                Err(failure(
                    EXIT_UNREACHABLE,
                    m.fmt("error.member_not_found", &[("login", &login)]),
                ))
            }
            other => {
                let wanted = wanted.unwrap_or_default();
                Err(account_failure(m, &server, wanted, team_failure, other))
            }
        }
    }
}

/// The one of the account's teams that `login` is on too, by id and name, where a grant names
/// none: several are refused, before anything is previewed. `None` leaves it to the relay, which
/// takes the only team both are on: with a single team, a login on none of them (it says so),
/// and a service from before it could be asked.
pub(crate) async fn shared_with(
    paths: &StatePaths,
    m: &Messages,
    login: &str,
) -> Result<Option<(String, String)>, Failure> {
    let mut api = Api::new(paths, m, None).await?;
    // Not through `call`, which gives up where the service does not know the question.
    let reply = api.conn.call(Request::Teams).await;
    let teams = match reply.map_err(|e| unexpected(m, e))? {
        Response::Teams { teams, .. } => teams,
        Response::Error { code } if unknown_to_service(&code) => return Ok(None),
        other => {
            let server = &api.account.server;
            return Err(account_failure(m, server, "", team_failure, other));
        }
    };
    if teams.len() < 2 {
        return Ok(None);
    }
    let login = login.trim_start_matches('@');
    let mut shared = Vec::new();
    for team in &teams {
        let id = text_field(team, "id");
        let request = Request::TeamMembers { team: id.clone() };
        let members = api.value(m, request).await?;
        let mut members = members.as_array().into_iter().flatten();
        if members.any(|p| text_field(p, "login").eq_ignore_ascii_case(login)) {
            shared.push((id, text_field(team, "name")));
        }
    }
    if shared.len() > 1 {
        let who = format!("@{}", printable(login));
        let several = m.fmt("error.grant_team_required", &[("login", &who)]);
        return Err(failure(EXIT_USAGE, several));
    }
    Ok(shared.pop())
}

/// The id and name of the team `wanted` names, or of the active or only one.
pub(crate) async fn chosen(
    paths: &StatePaths,
    m: &Messages,
    wanted: Option<&str>,
) -> Result<(String, String), Failure> {
    let found = Api::new(paths, m, None)
        .await?
        .find(m, wanted, None)
        .await?;
    Ok((found.id, text_field(&found.team, "name")))
}

/// The relay's stable codes as this surface says them (`team-1`, WR-CODE-17).
fn team_failure(m: &Messages, server: &str, e: RemoteError) -> Failure {
    match e {
        RemoteError::Failed(_, code) => {
            let (exit, key) = match code.as_str() {
                "forbidden" => (EXIT_REFUSED, "error.team_forbidden"),
                "not_found" => (EXIT_UNREACHABLE, "error.team_not_found"),
                "invite_invalid" => (EXIT_REFUSED, "error.invite_invalid"),
                "last_owner" => (EXIT_REFUSED, "error.last_owner"),
                "team_full" => (EXIT_REFUSED, "error.team_full"),
                "too_many_attempts" => (EXIT_REFUSED, "error.too_many_attempts"),
                "confirm_name_mismatch" => (EXIT_USAGE, "error.team_name_mismatch"),
                "invalid_request" => (EXIT_USAGE, "error.team_invalid"),
                _ => return unexpected(m, code),
            };
            failure(exit, m.get(key))
        }
        other => remote_failure(m, server, other),
    }
}

/// `24h`, `7d`, `30m`, `90s` → seconds.
pub(crate) fn duration_secs(text: &str) -> Option<i64> {
    let text = text.trim();
    // Split before the last character, whatever its width (review: "5ö" must not panic).
    let (at, unit) = text.char_indices().last()?;
    let n: i64 = text[..at].parse().ok().filter(|n| *n > 0)?;
    let scale = match unit {
        's' => 1,
        'm' => 60,
        'h' => 3600,
        'd' => 86_400,
        _ => return None,
    };
    n.checked_mul(scale)
}

fn role_text(m: &Messages, role: &str) -> String {
    m.get(&format!("team.role.{role}"))
}

pub async fn list(paths: &StatePaths, m: &Messages, json: bool, program: &Path) -> Outcome {
    let mut api = Api::new(paths, m, Some(program)).await?;
    let (teams, active) = api.teams(m).await?;
    if json {
        return print_json(&teams, m);
    }
    if teams.is_empty() {
        println!("{}", m.get("teams.none"));
        return Ok(());
    }
    println!("{}", m.get("teams.header"));
    for t in &teams {
        let mark = if active.as_deref() == Some(text_field(t, "id").as_str()) {
            "*"
        } else {
            " "
        };
        println!(
            "{mark} {}\t{}\t{}",
            printable(&text_field(t, "name")),
            role_text(m, &text_field(t, "role")),
            t.get("members").and_then(Value::as_i64).unwrap_or(0)
        );
    }
    Ok(())
}

/// Team changes are a person's decision (OQ-19, R-3). The service checks each of them; this asks
/// first, before the person is asked to confirm anything.
async fn person(conn: &mut Connection, m: &Messages) -> Outcome {
    match call(conn, m, Request::PersonCheck).await? {
        Response::Json { .. } => Ok(()),
        Response::Error { code } if code == "refused_from_session" => {
            Err(failure(EXIT_REFUSED, m.get("error.refused_from_session")))
        }
        _ => Err(failure(EXIT_REFUSED, m.get("error.caller_unverified"))),
    }
}

fn changes_the_team(action: &TeamAction) -> bool {
    !matches!(
        action,
        TeamAction::Members { .. }
            | TeamAction::Invites { .. }
            | TeamAction::Use { .. }
            | TeamAction::Sessions { .. }
    )
}

pub async fn run(paths: &StatePaths, m: &Messages, action: TeamAction, program: &Path) -> Outcome {
    let mut api = Api::new(paths, m, Some(program)).await?;
    if changes_the_team(&action) {
        person(&mut api.conn, m).await?;
    }
    match action {
        TeamAction::Create { name, json } => {
            let team = api.value(m, Request::TeamCreate { name }).await?;
            if json {
                return print_json(&team, m);
            }
            let name = printable(&text_field(&team, "name"));
            println!("{}", m.fmt("team.created", &[("team", &name)]));
            Ok(())
        }
        TeamAction::Sessions { json } => {
            let list = api.value(m, Request::TeamSessions).await?;
            if json {
                return print_json(&list, m);
            }
            print_sessions(m, &list);
            Ok(())
        }
        TeamAction::Use { team } => {
            let found = api.find(m, Some(&team), None).await?;
            api.ask(m, &team, Request::TeamUse { team: found.id })
                .await?;
            let name = printable(&text_field(&found.team, "name"));
            println!("{}", m.fmt("team.using", &[("team", &name)]));
            Ok(())
        }
        TeamAction::Members { team, json } => {
            let team = api.find(m, team.as_deref(), None).await?.id;
            let members = api.value(m, Request::TeamMembers { team }).await?;
            if json {
                return print_json(&members, m);
            }
            println!("{}", m.get("team.members_header"));
            for p in members.as_array().into_iter().flatten() {
                println!(
                    "@{}\t{}\t{}",
                    printable(&text_field(p, "login")),
                    role_text(m, &text_field(p, "role")),
                    printable(&text_field(p, "joined_at"))
                );
            }
            Ok(())
        }
        TeamAction::Invite {
            login,
            open,
            expires,
            team,
            json,
        } => invite(&mut api, m, login, open, expires, team, json).await,
        TeamAction::Invites { team, json } => {
            let team = api.find(m, team.as_deref(), None).await?.id;
            let list = api.value(m, Request::TeamInvites { team }).await?;
            if json {
                return print_json(&list, m);
            }
            print_invites(m, &list);
            Ok(())
        }
        TeamAction::Uninvite { invite, team } => {
            let found = api.find(m, team.as_deref(), None).await?;
            let name = printable(&text_field(&found.team, "name"));
            let team = found.id;
            api.ask(m, "", Request::TeamUninvite { team, invite })
                .await?;
            println!("{}", m.fmt("team.uninvited", &[("team", &name)]));
            Ok(())
        }
        TeamAction::Join { code } => {
            let joined = api.value(m, Request::TeamJoin { invite: code }).await?;
            let name = printable(&text_field(&joined, "team_name"));
            println!("{}", m.fmt("team.joined", &[("team", &name)]));
            Ok(())
        }
        TeamAction::Role { login, role, team } => {
            // Before the team is looked for, which could fail for another reason.
            if role != "admin" && role != "member" {
                return Err(failure(EXIT_USAGE, m.get("error.team_role")));
            }
            let found = api.find(m, team.as_deref(), Some(&login)).await?;
            let request = Request::TeamRole {
                team: found.id,
                member: text_field(&found.member, "account_id"),
                role: role.clone(),
            };
            api.ask(m, "", request).await?;
            let args = [
                ("login", printable(&text_field(&found.member, "login"))),
                ("role", role_text(m, &role)),
                ("team", printable(&text_field(&found.team, "name"))),
            ];
            println!("{}", fmt_owned(m, "team.role_set", &args));
            Ok(())
        }
        TeamAction::Remove { login, yes, team } => {
            let found = api.find(m, team.as_deref(), Some(&login)).await?;
            let who = printable(&text_field(&found.member, "login"));
            let name = printable(&text_field(&found.team, "name"));
            let args = [("login", who), ("team", name)];
            confirm(m, yes, &fmt_owned(m, "prompt.team_remove", &args))?;
            let request = Request::TeamRemove {
                team: found.id,
                member: text_field(&found.member, "account_id"),
            };
            api.ask(m, "", request).await?;
            println!("{}", fmt_owned(m, "team.removed", &args));
            Ok(())
        }
        TeamAction::Leave { yes, team } => {
            let found = api.find(m, team.as_deref(), None).await?;
            let name = printable(&text_field(&found.team, "name"));
            confirm(m, yes, &m.fmt("prompt.team_leave", &[("team", &name)]))?;
            api.ask(m, "", Request::TeamLeave { team: found.id })
                .await?;
            println!("{}", m.fmt("team.left", &[("team", &name)]));
            Ok(())
        }
        TeamAction::Transfer { login, yes, team } => {
            let found = api.find(m, team.as_deref(), Some(&login)).await?;
            let who = printable(&text_field(&found.member, "login"));
            let name = printable(&text_field(&found.team, "name"));
            let args = [("login", who), ("team", name)];
            confirm(m, yes, &fmt_owned(m, "prompt.team_transfer", &args))?;
            let request = Request::TeamTransfer {
                team: found.id,
                member: text_field(&found.member, "account_id"),
            };
            api.ask(m, "", request).await?;
            println!("{}", fmt_owned(m, "team.transferred", &args));
            Ok(())
        }
        TeamAction::Rename { name, team } => {
            let found = api.find(m, team.as_deref(), None).await?;
            let request = Request::TeamRename {
                team: found.id,
                name: name.clone(),
            };
            api.ask(m, "", request).await?;
            let args = [
                ("old", printable(&text_field(&found.team, "name"))),
                ("team", printable(&name)),
            ];
            println!("{}", fmt_owned(m, "team.renamed", &args));
            Ok(())
        }
        TeamAction::Delete {
            confirm: typed,
            team,
        } => {
            let found = api.find(m, team.as_deref(), None).await?;
            let name = printable(&text_field(&found.team, "name"));
            let confirm_name = match typed {
                Some(t) => t,
                None if interactive() => {
                    eprintln!("{}", m.get("team.delete_warning"));
                    ask(&m.fmt("prompt.team_delete", &[("team", &name)])).unwrap_or_default()
                }
                None => {
                    return Err(failure(
                        EXIT_USAGE,
                        m.fmt("error.confirm_team_delete", &[("team", &name)]),
                    ));
                }
            };
            let request = Request::TeamDelete {
                team: found.id,
                confirm_name,
            };
            api.ask(m, "", request).await?;
            println!("{}", m.fmt("team.deleted", &[("team", &name)]));
            Ok(())
        }
    }
}

fn print_sessions(m: &Messages, list: &Value) {
    let sessions = list.as_array().cloned().unwrap_or_default();
    if sessions.is_empty() {
        println!("{}", m.get("team.sessions_none"));
        return;
    }
    println!("{}", m.get("team.sessions_header"));
    for s in &sessions {
        println!(
            "@{}/{}\t{}\t{}\t{}\t{}",
            printable(&text_field(s, "owner")),
            printable(&text_field(s, "alias")),
            printable(&text_field(s, "device")),
            m.get(&format!("session_state.{}", shown_state(s))),
            printable(&text_field(s, "provider")),
            printable(&text_field(s, "description"))
        );
    }
}

fn print_invites(m: &Messages, list: &Value) {
    let invites = list.as_array().cloned().unwrap_or_default();
    if invites.is_empty() {
        println!("{}", m.get("team.invites_none"));
    }
    for i in &invites {
        let to = i.get("login").and_then(Value::as_str).map_or_else(
            || m.get("team.invite_open"),
            |l| format!("@{}", printable(l)),
        );
        println!(
            "{}\t{}\t{}",
            printable(&text_field(i, "id")),
            to,
            printable(&text_field(i, "expires_at"))
        );
    }
}

/// Creates an invite for `login`, or an open one, and gives it with its link.
async fn create_invite(
    api: &mut Api,
    m: &Messages,
    team: String,
    login: Option<String>,
    expires_in_secs: Option<i64>,
) -> Result<(Value, String), Failure> {
    let request = Request::TeamInvite {
        team,
        login,
        expires_in_secs,
    };
    match api.ask(m, "", request).await? {
        Response::TeamInvited { invite, link } => Ok((invite, link)),
        other => Err(unexpected(m, format!("{other:?}"))),
    }
}

/// The account's team as the interface shows it. Names come from the relay and are made safe
/// to print here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Overview {
    /// In no team yet.
    None,
    /// In several, none of them active.
    Choose { teams: Vec<(String, String)> },
    Team {
        id: String,
        name: String,
        /// The person's role lets them invite; the relay has the last word.
        invites: bool,
        /// Login and role of each member.
        members: Vec<(String, String)>,
        /// The person's other teams, by id and name.
        others: Vec<(String, String)>,
    },
}

pub(crate) async fn overview(paths: &StatePaths, m: &Messages) -> Result<Overview, Failure> {
    let mut api = Api::new(paths, m, None).await?;
    let (teams, active) = api.teams(m).await?;
    let named = |t: &Value| (text_field(t, "id"), printable(&text_field(t, "name")));
    if teams.is_empty() {
        return Ok(Overview::None);
    }
    let of_active = |t: &&Value| active.as_deref() == Some(text_field(t, "id").as_str());
    let Some(team) = teams.iter().find(of_active) else {
        return Ok(Overview::Choose {
            teams: teams.iter().map(named).collect(),
        });
    };
    let (id, name) = named(team);
    let request = Request::TeamMembers { team: id.clone() };
    let members = api.value(m, request).await?;
    let others = teams.iter().map(named).filter(|t| t.0 != id).collect();
    Ok(Overview::Team {
        id,
        name,
        invites: matches!(text_field(team, "role").as_str(), "owner" | "admin"),
        members: members
            .as_array()
            .into_iter()
            .flatten()
            .map(|p| {
                (
                    printable(&text_field(p, "login")),
                    printable(&text_field(p, "role")),
                )
            })
            .collect(),
        others,
    })
}

/// A shared session's state as in `session_state.…`. A terminal without an agent has no state
/// to know, and says so.
pub(crate) fn shown_state(session: &Value) -> &'static str {
    let state = text_field(session, "state");
    let known = ["busy", "idle", "blocked", "offline", "hidden"];
    match known.into_iter().find(|k| *k == state) {
        Some(state) => state,
        None if text_field(session, "provider").is_empty() => "no_agent",
        None => "unknown",
    }
}

/// A session a teammate shares with this person, ready to print.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TeamShare {
    pub owner: String,
    pub alias: String,
    pub device: String,
    /// As in `session_state.…`.
    pub state: String,
    pub session_id: String,
    /// Its agent may be asked, not only its state seen.
    pub asks: bool,
}

pub(crate) async fn shared_with_me(
    paths: &StatePaths,
    m: &Messages,
) -> Result<Vec<TeamShare>, Failure> {
    let mut api = Api::new(paths, m, None).await?;
    let list = api.value(m, Request::TeamSessions).await?;
    let share = |s: &Value| {
        let field = |key: &str| printable(&text_field(s, key));
        let mut may = s["capabilities"].as_array().into_iter().flatten();
        TeamShare {
            owner: field("owner"),
            alias: field("alias"),
            device: field("device"),
            state: shown_state(s).to_owned(),
            session_id: field("session_id"),
            asks: may.any(|c| c == "ask"),
        }
    };
    Ok(list.as_array().into_iter().flatten().map(share).collect())
}

/// A team as the window showed it when the person chose something there. Another one may be
/// active by the time it is asked for, or shown by the time it is done.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShownTeam {
    pub id: String,
    pub name: String,
}

/// A change to a team asked for in the interface. The service checks that a person asks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    Create(String),
    Join(String),
    /// Into that team, for one login or open to anyone with the code.
    Invite {
        team: ShownTeam,
        login: Option<String>,
    },
    Use(String),
}

/// What a change led to: a sentence for the person, and an invite's link.
pub(crate) async fn change(
    paths: &StatePaths,
    m: &Messages,
    change: Change,
) -> Result<(Option<String>, Option<String>), Failure> {
    let mut api = Api::new(paths, m, None).await?;
    match change {
        Change::Create(name) => {
            api.value(m, Request::TeamCreate { name }).await?;
            Ok((None, None))
        }
        Change::Join(code) => {
            let joined = api.value(m, Request::TeamJoin { invite: code }).await?;
            let name = printable(&text_field(&joined, "team_name"));
            Ok((Some(m.fmt("team.joined", &[("team", &name)])), None))
        }
        // By its id alone: the relay refuses a team that is no longer the person's.
        Change::Invite { team, login } => {
            let (_, link) = create_invite(&mut api, m, team.id, login, None).await?;
            let whose = m.fmt("tui.team.invited_to", &[("team", &team.name)]);
            Ok((Some(whose), Some(printable(&link))))
        }
        Change::Use(id) => {
            api.ask(m, "", Request::TeamUse { team: id }).await?;
            Ok((None, None))
        }
    }
}

async fn invite(
    api: &mut Api,
    m: &Messages,
    login: Option<String>,
    open: bool,
    expires: Option<String>,
    team: Option<String>,
    json: bool,
) -> Outcome {
    // A named invite is the default; an open one must be asked for (`team-1` D-3).
    if login.is_some() == open {
        return Err(failure(EXIT_USAGE, m.get("error.invite_who")));
    }
    let expires_in_secs = match expires.as_deref() {
        None => None,
        Some(text) => Some(duration_secs(text).ok_or_else(|| {
            failure(
                EXIT_USAGE,
                m.fmt("error.duration", &[("value", &printable(text))]),
            )
        })?),
    };
    let found = api.find(m, team.as_deref(), None).await?;
    let (created, link) = create_invite(api, m, found.id, login.clone(), expires_in_secs).await?;
    let code = text_field(&created, "code");
    if json {
        let mut out = created;
        out["link"] = Value::String(link);
        return print_json(&out, m);
    }
    let to = login.map_or_else(
        || m.get("team.invite_open"),
        |l| format!("@{}", printable(l.trim_start_matches('@'))),
    );
    let args = [
        ("to", to),
        ("team", printable(&text_field(&found.team, "name"))),
        ("expires", printable(&text_field(&created, "expires_at"))),
        ("code", code),
        ("link", link),
    ];
    println!("{}", fmt_owned(m, "team.invited", &args));
    Ok(())
}

fn fmt_owned(m: &Messages, key: &str, args: &[(&str, String)]) -> String {
    let borrowed: Vec<(&str, &str)> = args.iter().map(|(k, v)| (*k, v.as_str())).collect();
    m.fmt(key, &borrowed)
}

/// Asks before an action others feel; `--yes` skips it, and a script without it is refused.
fn confirm(m: &Messages, yes: bool, prompt: &str) -> Outcome {
    if yes {
        return Ok(());
    }
    if !interactive() {
        return Err(failure(EXIT_USAGE, m.get("error.confirm_team")));
    }
    if confirmed(prompt) {
        Ok(())
    } else {
        Err(failure(EXIT_USAGE, m.get("error.cancelled")))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn durations() {
        assert_eq!(duration_secs("24h"), Some(86_400));
        assert_eq!(duration_secs("7d"), Some(604_800));
        assert_eq!(duration_secs("90s"), Some(90));
        assert_eq!(duration_secs("0h"), None);
        assert_eq!(duration_secs("h"), None);
        assert_eq!(duration_secs("5w"), None);
        assert_eq!(duration_secs("5ö"), None);
        assert_eq!(duration_secs(""), None);
    }
}
