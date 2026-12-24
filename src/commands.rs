//! Command dispatch, prompts and exit codes (`30` CLI rules 4–6).

mod about_account;
mod about_agents;
mod about_sessions;

use std::ffi::OsString;
use std::io::{BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use weavr_types::SessionState;

use self::about_account::{
    devices_list, devices_remove, devices_rename, log_in, logout, status, whoami,
};
use self::about_agents::{
    agents_explain, agents_features, agents_list, agents_template, agents_wait, ask_agent,
};
use self::about_sessions::{
    daemon_stop, describe, list, rename, said_started, start, terminate, workspace_list,
};
use crate::account::{self, Account};
use crate::agents::{self, CoreError};
use crate::client;
use crate::help;
use crate::ipc::{self, ConnectError, Connection, Request, Response, SessionView};
use crate::messages::Messages;
use crate::paths::StatePaths;
use crate::remote::RemoteError;
use crate::{
    AgentsAction, Command, DaemonAction, DevicesAction, RemoteAction, SessionAction,
    WorkspaceAction,
};

/// Exit codes (`30` CLI rule 4).
pub(crate) const EXIT_UNEXPECTED: u8 = 1;
pub(crate) const EXIT_USAGE: u8 = 2;
pub(crate) const EXIT_REFUSED: u8 = 3;
pub(crate) const EXIT_UNREACHABLE: u8 = 4;
pub(crate) const EXIT_TIMED_OUT: u8 = 5;

/// How long `daemon stop` waits for the service process to end.
const STOP_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// Size given to sessions started from the command line, until a view attaches.
pub(crate) const DEFAULT_SIZE: (u16, u16) = (120, 30);

pub(crate) struct Failure {
    pub(crate) code: u8,
    pub(crate) message: String,
}

pub(crate) fn failure(code: u8, message: String) -> Failure {
    Failure { code, message }
}

pub(crate) type Outcome = Result<(), Failure>;

/// Reads the command line and runs it. `program` is the running `weavr`: the local service's
/// program is looked for next to it when none runs.
pub fn run(args: impl Iterator<Item = OsString>, program: &Path) -> ExitCode {
    let messages = Messages::load();
    let cli = match help::read(args.collect(), &messages) {
        Ok(cli) => cli,
        Err(code) => return code,
    };
    if let Some(Command::Daemon {
        action: DaemonAction::Run,
    }) = cli.command
    {
        let ran = StatePaths::resolve()
            .map_err(ConnectError::from)
            .and_then(|paths| ipc::run_service(&paths, program));
        return match ran {
            Ok(true) => ExitCode::SUCCESS,
            Ok(false) => ExitCode::from(EXIT_UNEXPECTED),
            Err(ConnectError::ServiceMissing) => {
                eprintln!("{}", messages.get("error.core_missing"));
                ExitCode::from(EXIT_UNREACHABLE)
            }
            Err(_) => ExitCode::from(EXIT_UNEXPECTED),
        };
    }
    // A script that runs `weavr` alone gets the help, as before; a person gets the interface.
    if cli.command.is_none() && !(interactive() && std::io::stdout().is_terminal()) {
        eprint!("{}", help::command(&messages).render_help());
        return ExitCode::from(EXIT_USAGE);
    }
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(e) => {
            eprintln!(
                "{}",
                messages.fmt("error.unexpected", &[("detail", &e.to_string())])
            );
            return ExitCode::from(EXIT_UNEXPECTED);
        }
    };
    match runtime.block_on(execute(cli.command, &messages, program)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(f) => {
            eprintln!("{}", f.message);
            ExitCode::from(f.code)
        }
    }
}

pub(crate) fn interactive() -> bool {
    std::io::stdin().is_terminal() && std::io::stderr().is_terminal()
}

pub(crate) fn ask(prompt: &str) -> Option<String> {
    eprint!("{prompt}");
    let _ = std::io::stderr().flush();
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line).ok()?;
    Some(line.trim().to_owned())
}

pub(crate) fn confirmed(prompt: &str) -> bool {
    ask(prompt).is_some_and(|a| matches!(a.to_lowercase().as_str(), "y" | "yes" | "e" | "evet"))
}

/// Asks before something that cannot be taken back or that others feel. `yes` skips it, and a
/// script without it is refused. `refusal` and `prompt` are the messages for the two.
pub(crate) fn confirm(
    m: &Messages,
    yes: bool,
    (refusal, prompt): (&str, &str),
    args: &[(&str, &str)],
) -> Outcome {
    if yes {
        return Ok(());
    }
    if !interactive() {
        return Err(failure(EXIT_USAGE, m.fmt(refusal, args)));
    }
    if confirmed(&m.fmt(prompt, args)) {
        Ok(())
    } else {
        Err(failure(EXIT_USAGE, m.get("error.cancelled")))
    }
}

pub(crate) fn unexpected(m: &Messages, detail: impl std::fmt::Display) -> Failure {
    failure(
        EXIT_UNEXPECTED,
        m.fmt("error.unexpected", &[("detail", &detail.to_string())]),
    )
}

pub(crate) fn connect_failure(m: &Messages, paths: &StatePaths, e: ConnectError) -> Failure {
    match e {
        ConnectError::Incompatible { daemon_version } => failure(
            EXIT_UNEXPECTED,
            m.fmt(
                "error.incompatible",
                &[("version", ipc::number(&daemon_version))],
            ),
        ),
        ConnectError::ServiceMissing => failure(EXIT_UNREACHABLE, m.get("error.core_missing")),
        _ => failure(
            EXIT_UNREACHABLE,
            m.fmt(
                "error.daemon_unreachable",
                &[("log", &paths.log.display().to_string())],
            ),
        ),
    }
}

/// Whether a refusal means that the service does not know the request: it was started by an
/// earlier build. One from before the contract number could not tell it from a broken one.
pub(crate) fn unknown_to_service(code: &str) -> bool {
    matches!(code, "invalid_request" | "unsupported_request")
}

pub(crate) async fn call(
    conn: &mut Connection,
    m: &Messages,
    request: Request,
) -> Result<Response, Failure> {
    match conn.call(request).await {
        // The service could not read the request, so it was started by a `weavr` from before
        // that request existed: an update leaves the running service, and its sessions, alone.
        Ok(Response::Error { code }) if unknown_to_service(&code) => {
            Err(failure(EXIT_UNEXPECTED, m.get("error.older_service")))
        }
        Ok(Response::Error { code }) if code == "answering_question" => {
            Err(failure(EXIT_REFUSED, m.get("error.answering_only")))
        }
        reply => reply.map_err(|e| unexpected(m, e)),
    }
}

pub(crate) fn print_lost_notice(conn: &Connection, m: &Messages) {
    if !conn.lost.is_empty() {
        let aliases: Vec<&str> = conn.lost.iter().map(|s| s.alias.as_str()).collect();
        eprintln!(
            "{}",
            m.fmt("notice.lost", &[("aliases", &aliases.join(", "))])
        );
    }
}

/// What an update left to do.
#[derive(Debug, PartialEq, Eq)]
enum AfterUpdate {
    Nothing,
    /// The service's program was replaced too: a restart brings the new one.
    Restart,
    /// It was not, and it lacks something: a restart would only bring the same service again.
    InstallAgain,
}

/// Compares the service that runs with the one on disk. That one has to be started to say its
/// build, so it is left alone while the running one is of the build `ours`. Otherwise nothing
/// follows from two builds that differ: the programs come from different repositories, and
/// whether they fit is said by `older` (the service lacks something `weavr` needs).
fn after_update(
    ours: &str,
    running: &str,
    older: bool,
    on_disk: impl FnOnce() -> Option<String>,
) -> AfterUpdate {
    if !older && !ipc::other_build(ours, running) {
        return AfterUpdate::Nothing;
    }
    let on_disk = on_disk();
    let same = on_disk.as_deref().is_none_or(|disk| disk == running);
    // Without a commit, equal builds need not be the same program.
    let unsure = on_disk.is_some_and(|disk| !disk.contains('+'));
    match (same, older) {
        (true, false) => AfterUpdate::Nothing,
        (true, true) if !unsure => AfterUpdate::InstallAgain,
        _ => AfterUpdate::Restart,
    }
}

/// Before the interface opens: if another service was installed than the one that runs, it is
/// restarted, so that an update takes effect. That would end its running sessions: with any it
/// goes on as it is, and the person is asked only if it lacks something this build needs.
async fn with_this_build(
    mut conn: Connection,
    paths: &StatePaths,
    m: &Messages,
    program: &Path,
) -> Result<Connection, Failure> {
    if !interactive() {
        return Ok(conn);
    }
    let older = conn.is_older();
    let on_disk = || ipc::installed_service(program);
    match after_update(ipc::BUILD, &conn.daemon_version, older, on_disk) {
        AfterUpdate::Nothing => return Ok(conn),
        AfterUpdate::InstallAgain => {
            // Waits: the interface would cover it at once.
            let _ = ask(&m.get("prompt.install_again"));
            return Ok(conn);
        }
        AfterUpdate::Restart => {}
    }
    let Response::Sessions { sessions } = call(&mut conn, m, Request::ListSessions).await? else {
        return Ok(conn);
    };
    let running = sessions.iter().filter(|s| s.state == SessionState::Running);
    let names: Vec<&str> = running.map(|s| s.alias.as_str()).collect();
    if !names.is_empty() {
        if !older {
            return Ok(conn);
        }
        let count = names.len().to_string();
        let args = [("count", count.as_str()), ("names", &names.join(", "))];
        if !confirmed(&m.fmt("prompt.other_build", &args)) {
            return Ok(conn);
        }
    }
    drop(conn);
    stop_service(paths, m).await?;
    client::connect_or_start(paths, program)
        .await
        .map_err(|e| connect_failure(m, paths, e))
}

async fn stop_service(paths: &StatePaths, m: &Messages) -> Outcome {
    ipc::shutdown(paths).await.map_err(|e| match e {
        ConnectError::Answering => failure(EXIT_REFUSED, m.get("error.answering_only")),
        e => unexpected(m, e),
    })?;
    if !paths.wait_until_stopped(STOP_TIMEOUT) {
        return Err(unexpected(m, "the local service did not stop"));
    }
    Ok(())
}

/// The folder a plain `weavr` opens: the current one, unless that is the home folder, where a
/// new terminal starts; there it is the workspace used last (W-1).
fn start_folder(current: PathBuf, home: Option<&Path>, last: Option<PathBuf>) -> PathBuf {
    let key = weavr_types::workspace_key;
    match last {
        Some(last) if home.is_some_and(|h| key(h) == key(&current)) => last,
        _ => current,
    }
}

/// `weavr` without a command.
async fn open_interface(paths: &StatePaths, m: &Messages, program: &Path) -> Outcome {
    if std::env::var_os(weavr_types::SESSION_MARKER_ENV).is_some_and(|v| !v.is_empty()) {
        return Err(failure(EXIT_USAGE, m.get("error.nested")));
    }
    let conn = client::connect_or_start(paths, program)
        .await
        .map_err(|e| connect_failure(m, paths, e))?;
    let mut conn = with_this_build(conn, paths, m, program).await?;
    let current = std::env::current_dir().map_err(|e| unexpected(m, e))?;
    let last = match call(&mut conn, m, Request::ListWorkspaces).await? {
        // Most recent first; a folder deleted since is passed over.
        Response::Workspaces { workspaces } => {
            workspaces.into_iter().map(|w| w.path).find(|p| p.is_dir())
        }
        _ => None,
    };
    let folder = start_folder(current, weavr_client::user_home().as_deref(), last);
    interface(conn, paths, m, Some(folder), program).await
}

/// Shows the interface until it is left. When it was left for a restart, the service of the
/// installed version runs afterwards; this program is still the old one, so the person types
/// `weavr` again.
async fn interface(
    conn: Connection,
    paths: &StatePaths,
    m: &Messages,
    path: Option<PathBuf>,
    program: &Path,
) -> Outcome {
    if crate::tui::run(conn, paths, m, path).await? == crate::tui::Left::Restart {
        stop_service(paths, m).await?;
        client::connect_or_start(paths, program)
            .await
            .map_err(|e| connect_failure(m, paths, e))?;
        println!("{}", m.get("update.restarted"));
    }
    Ok(())
}

async fn execute(command: Option<Command>, m: &Messages, program: &Path) -> Outcome {
    let paths = StatePaths::resolve().map_err(|e| unexpected(m, e))?;
    let Some(command) = command else {
        return open_interface(&paths, m, program).await;
    };
    if let Command::Daemon {
        action: DaemonAction::Stop { yes },
    } = command
    {
        return daemon_stop(&paths, m, yes).await;
    }
    let command = match command {
        // Without an account these say so and start nothing.
        Command::Teams { json } => return crate::team::list(&paths, m, json, program).await,
        Command::Team { action } => return crate::team::run(&paths, m, action, program).await,
        Command::Skill { action, json } => return crate::skill::run(m, action, json),
        other => other,
    };
    let mut conn = match client::connect_or_start(&paths, program).await {
        Ok(conn) => conn,
        Err(e) => {
            if let Command::Update {
                check: false,
                on: false,
                off: false,
                json,
            } = command
                && let Some(view) = client::update_alone(&paths, program)
            {
                return crate::update::tell(m, crate::update::Ask::Now, json, &view);
            }
            return Err(connect_failure(m, &paths, e));
        }
    };
    print_lost_notice(&conn, m);
    let opens = matches!(
        &command,
        Command::Workspace {
            action: WorkspaceAction::Open { .. }
        }
    );
    if opens {
        conn = with_this_build(conn, &paths, m, program).await?;
    } else if interactive() && conn.is_older() {
        eprintln!("{}", m.get("notice.other_build"));
    }
    match command {
        Command::Sessions { json } => list(&mut conn, m, json).await,
        Command::Session {
            action:
                SessionAction::Start {
                    name,
                    cwd,
                    json,
                    command,
                },
        } => start(&mut conn, m, name, cwd, json, command).await,
        Command::Session {
            action: SessionAction::Terminate { target, yes },
        } => terminate(&mut conn, m, &target, yes).await,
        Command::Session {
            action: SessionAction::Attach { target },
        } => crate::attach::run(conn, m, &target).await,
        Command::Session {
            action: SessionAction::Rename { target, alias },
        } => rename(&mut conn, m, &target, &alias).await,
        Command::Session {
            action: SessionAction::Describe { target, text, .. },
        } => describe(&mut conn, m, &target, &text.unwrap_or_default()).await,
        Command::Workspace {
            action: WorkspaceAction::Open { path },
        } => interface(conn, &paths, m, path, program).await,
        Command::Workspace {
            action: WorkspaceAction::List { json },
        } => workspace_list(&mut conn, m, json).await,
        Command::Agents { action: None, json } => agents_list(&mut conn, m, json).await,
        Command::Agents {
            action:
                Some(AgentsAction::Start {
                    tool,
                    task,
                    model,
                    name,
                    cwd,
                    json,
                }),
            ..
        } => {
            let new = agents::New {
                tool,
                task,
                model,
                name,
                cwd,
            };
            let started = agents::start(&mut conn, m, new).await;
            let session = started.map_err(|e| e.failure)?;
            said_started(m, &session, json)
        }
        Command::Agents {
            action:
                Some(AgentsAction::Wait {
                    target,
                    json,
                    timeout,
                }),
            ..
        } => agents_wait(&mut conn, m, &target, json, timeout).await,
        Command::Agents {
            action: Some(AgentsAction::Features { target, json }),
            ..
        } => agents_features(&mut conn, m, &target, json).await,
        Command::Agents {
            action: Some(AgentsAction::Explain { target, json }),
            ..
        } => agents_explain(&mut conn, m, &target, json).await,
        Command::Agents {
            action: Some(AgentsAction::Template { tool }),
            ..
        } => agents_template(&mut conn, m, &tool).await,
        Command::Ask {
            target,
            question,
            json,
            timeout,
        } => {
            agents::may_ask(&mut conn)
                .await
                .map_err(|e| core_failure(m, &target, e))?;
            if target.starts_with('@') {
                crate::inbox::ask_remote(&mut conn, &paths, m, &target, &question, json, timeout)
                    .await
            } else {
                ask_agent(&mut conn, m, &target, &question, json, timeout).await
            }
        }
        Command::Inbox { action, json } => crate::inbox::inbox(&mut conn, m, action, json).await,
        Command::Remote { action: None, json } => {
            crate::browsers::status(&mut conn, &paths, m, json).await
        }
        Command::Remote {
            action: Some(action),
            ..
        } => match action {
            RemoteAction::On => crate::browsers::set(&mut conn, &paths, m, true).await,
            RemoteAction::Off => crate::browsers::set(&mut conn, &paths, m, false).await,
            RemoteAction::Pair => crate::browsers::pair(&mut conn, &paths, m).await,
            RemoteAction::Forget { browser } => {
                crate::browsers::forget(&mut conn, &paths, m, &browser).await
            }
        },
        Command::Conversation { action } => crate::inbox::conversation(&mut conn, m, action).await,
        Command::Update {
            check,
            on,
            off,
            json,
        } => {
            let ask = crate::update::Ask::of(check, on, off);
            crate::update::run(&mut conn, m, ask, json).await
        }
        Command::Mcp => crate::mcp::serve(conn, &paths, m).await,
        Command::Login { server, name, dev } => log_in(&paths, m, server, name, dev).await,
        Command::Logout => logout(&mut conn, &paths, m).await,
        Command::Whoami => whoami(&mut conn, &paths, m).await,
        Command::Devices { action: None, json } => devices_list(&mut conn, &paths, m, json).await,
        Command::Devices {
            action: Some(DevicesAction::Rename { device, name }),
            ..
        } => devices_rename(&mut conn, &paths, m, &device, &name).await,
        Command::Devices {
            action: Some(DevicesAction::Remove { device, yes }),
            ..
        } => devices_remove(&mut conn, &paths, m, &device, yes).await,
        Command::Status { json } => status(&mut conn, &paths, m, json).await,
        Command::Grant {
            grantee,
            session,
            workspace,
            everything: _,
            ask,
            capabilities,
            duration,
            approve,
            team,
            yes,
            json,
        } => {
            let wanted = crate::access::Wanted {
                grantee,
                what: crate::access::what(session, workspace),
                ask,
                capabilities,
                duration,
                approve,
                team,
                yes,
                json,
            };
            crate::access::grant(&mut conn, &paths, m, wanted).await
        }
        Command::Grants { json } => crate::access::list(&mut conn, &paths, m, json).await,
        Command::Revoke {
            targets,
            workspace,
            everything,
            capability,
            all,
        } => {
            let wide = match (workspace, everything) {
                (None, false) => None,
                (folder, _) => Some(crate::access::what(None, folder)),
            };
            let taken = crate::access::Taken {
                targets,
                wide,
                capability,
                all,
            };
            crate::access::revoke(&mut conn, &paths, m, taken).await
        }
        Command::Daemon { .. }
        | Command::Skill { .. }
        | Command::Teams { .. }
        | Command::Team { .. } => Ok(()),
    }
}

/// A core command's refusal or failure as this surface says it (AC-6: same reason codes).
pub(crate) fn core_failure(m: &Messages, target: &str, e: CoreError) -> Failure {
    match e {
        CoreError::NotFound => not_found(m, target),
        CoreError::Ambiguous(candidates) => ambiguous(m, target, &candidates),
        CoreError::Answering => failure(EXIT_REFUSED, m.get("error.answering_question")),
        CoreError::NoAgent(session) => failure(
            EXIT_UNREACHABLE,
            m.fmt("error.no_agent", &[("alias", &session.alias)]),
        ),
        CoreError::Refused {
            code,
            detail,
            agent,
        } => {
            let exit = match code.as_str() {
                "read_only_unverified" | "conversation_ambiguous" => EXIT_REFUSED,
                "timed_out" => EXIT_TIMED_OUT,
                "not_installed" => EXIT_UNREACHABLE,
                "provider_error" => EXIT_UNEXPECTED,
                _ => return unexpected(m, format!("{code}: {detail}")),
            };
            let values = [
                ("provider", agent.provider.name()),
                ("program", agent.provider.program()),
                ("alias", &agent.session.alias),
                ("workspace", &agent.session.workspace.display().to_string()),
                ("seconds", detail.trim_end_matches('s')),
                ("detail", &detail),
            ];
            failure(exit, m.fmt(&format!("error.{code}"), &values))
        }
        CoreError::OlderService => failure(EXIT_UNEXPECTED, m.get("error.older_service")),
        CoreError::Unexpected(detail) => unexpected(m, detail),
    }
}

pub(crate) fn print_json(value: &impl serde::Serialize, m: &Messages) -> Outcome {
    let text = serde_json::to_string_pretty(value).map_err(|e| unexpected(m, e))?;
    println!("{text}");
    Ok(())
}

pub(crate) fn bad_alias(m: &Messages, alias: &str) -> Failure {
    let message = m.fmt("error.invalid_alias", &[("alias", alias)]);
    failure(EXIT_USAGE, message)
}

/// Why nothing could be started, by the service's code.
pub(crate) fn start_failure(m: &Messages, code: &str, program: &str, folder: &Path) -> Failure {
    let folder = folder.display().to_string();
    match code {
        "folder_missing" => failure(
            EXIT_USAGE,
            m.fmt("error.folder_missing", &[("folder", &folder)]),
        ),
        "program_missing" => failure(
            EXIT_USAGE,
            m.fmt("error.program_missing", &[("program", program)]),
        ),
        "too_many_started" => failure(EXIT_REFUSED, m.get("error.too_many_started")),
        "invalid_model"
        | "invalid_task"
        | "model_refused"
        | "task_through_shell"
        | "task_program_missing"
        | "script_unknown" => {
            let tool = [("tool", &*printable(program))];
            failure(EXIT_USAGE, m.fmt(&format!("error.{code}"), &tool))
        }
        _ => failure(
            EXIT_UNEXPECTED,
            m.fmt("error.start_failed", &[("detail", code)]),
        ),
    }
}

/// The sessions a name could mean, one on a line.
fn listed(candidates: &[SessionView]) -> String {
    let line = |(i, s): (usize, &SessionView)| {
        let (number, workspace) = (i + 1, s.workspace.display());
        format!("  {number}. {}  {}  {workspace}", s.alias, s.id)
    };
    let lines: Vec<String> = candidates.iter().enumerate().map(line).collect();
    lines.join("\n")
}

pub(crate) fn not_found(m: &Messages, target: &str) -> Failure {
    let message = m.fmt("error.not_found", &[("target", target)]);
    failure(EXIT_UNREACHABLE, message)
}

/// Several sessions match where nobody can be asked which: refused, with their ids.
pub(crate) fn ambiguous(m: &Messages, target: &str, candidates: &[SessionView]) -> Failure {
    let message = m.fmt("error.ambiguous", &[("target", target)]);
    failure(EXIT_USAGE, format!("{message}\n{}", listed(candidates)))
}

/// Finds one running session; asks which one when several match (K-7).
pub(crate) async fn resolve_target(
    conn: &mut Connection,
    m: &Messages,
    target: &str,
) -> Result<SessionView, Failure> {
    match call(
        conn,
        m,
        Request::Resolve {
            target: target.to_owned(),
        },
    )
    .await?
    {
        Response::Session { session } => Ok(*session),
        Response::NotFound => Err(not_found(m, target)),
        Response::Ambiguous { candidates } => {
            if !interactive() {
                return Err(ambiguous(m, target, &candidates));
            }
            eprintln!("{}", listed(&candidates));
            let count = candidates.len().to_string();
            let answer = ask(&m.fmt("prompt.choose", &[("target", target), ("count", &count)]));
            answer
                .and_then(|a| a.parse::<usize>().ok())
                .and_then(|n| n.checked_sub(1))
                .and_then(|i| candidates.get(i).cloned())
                .ok_or_else(|| failure(EXIT_USAGE, m.get("error.cancelled")))
        }
        other => Err(unexpected(m, format!("{other:?}"))),
    }
}

// --- account and relay (identity-1, relay-1) ---

/// The logged-in account; a usage error that names `weavr login` without one
/// (`identity-1` §3.3).
pub(crate) fn account_here(paths: &StatePaths, m: &Messages) -> Result<Account, Failure> {
    account::load(paths).ok_or_else(|| failure(EXIT_USAGE, m.get("error.login_needed")))
}

/// The same, where the service also has to be able to use it: said before the person is asked
/// anything. The service checks it again.
pub(crate) async fn logged_in(
    conn: &mut Connection,
    paths: &StatePaths,
    m: &Messages,
) -> Result<Account, Failure> {
    let account = account_here(paths, m)?;
    match call(conn, m, Request::LinkStatus).await? {
        Response::Link {
            state: ipc::LinkState::CredentialMissing,
        } => Err(failure(EXIT_USAGE, m.get("error.credential_missing"))),
        _ => Ok(account),
    }
}

/// A refusal about the account, its devices or its teams, as this surface says it. `relay` words
/// what the relay said, `about` is what the person named.
pub(crate) fn account_failure(
    m: &Messages,
    server: &str,
    about: &str,
    relay: fn(&Messages, &str, RemoteError) -> Failure,
    reply: Response,
) -> Failure {
    let code = match reply {
        Response::RelayRefused { error } => return relay(m, server, error),
        Response::Error { code } => code,
        other => return unexpected(m, format!("{other:?}")),
    };
    let about = printable(about);
    let (exit, key, args) = match code.as_str() {
        "refused_from_session" => (EXIT_REFUSED, "error.refused_from_session", None),
        "caller_unverified" => (EXIT_REFUSED, "error.caller_unverified", None),
        "not_logged_in" => (EXIT_USAGE, "error.login_needed", None),
        "credential_missing" => (EXIT_USAGE, "error.credential_missing", None),
        "server_unsupported" => (
            EXIT_USAGE,
            "error.server_unsupported",
            Some(("server", server)),
        ),
        "server_insecure" => (
            EXIT_USAGE,
            "error.server_insecure",
            Some(("server", server)),
        ),
        "no_team" => (EXIT_USAGE, "error.no_team", None),
        "team_choose" => (EXIT_USAGE, "error.team_choose", None),
        "team_unknown" => (
            EXIT_UNREACHABLE,
            "error.team_unknown",
            Some(("team", about.as_str())),
        ),
        "team_ambiguous" => (
            EXIT_USAGE,
            "error.team_ambiguous",
            Some(("team", about.as_str())),
        ),
        "invalid_role" => (EXIT_USAGE, "error.team_role", None),
        "device_not_found" => (
            EXIT_UNREACHABLE,
            "error.device_not_found",
            Some(("device", about.as_str())),
        ),
        "device_ambiguous" => (
            EXIT_USAGE,
            "error.device_ambiguous",
            Some(("device", about.as_str())),
        ),
        "login_expired" => (EXIT_TIMED_OUT, "error.login_expired", None),
        _ => return unexpected(m, code),
    };
    match args {
        Some(arg) => failure(exit, m.fmt(key, &[arg])),
        None => failure(exit, m.get(key)),
    }
}

pub(crate) fn remote_failure(m: &Messages, server: &str, e: RemoteError) -> Failure {
    match e {
        RemoteError::Unauthorized => failure(EXIT_REFUSED, m.get("error.device_removed")),
        RemoteError::Unreachable(detail) => failure(
            EXIT_UNREACHABLE,
            m.fmt(
                "error.server_unreachable",
                &[("server", server), ("detail", &detail)],
            ),
        ),
        RemoteError::Failed(_, code) if code == "unanswered" => {
            failure(EXIT_UNREACHABLE, m.get("error.server_unanswered"))
        }
        RemoteError::Failed(status, code) => unexpected(m, format!("{status} {code}")),
    }
}

/// The address to open in a browser, if it is safe: `https://`, or `http://` on this computer.
/// A relay could otherwise make the CLI start any protocol handler.
pub(crate) fn browser_url(url: &str) -> Option<&str> {
    crate::ipc::is_safe_address(url).then_some(url)
}

/// Text from the relay on one line, without what cannot be seen or would steer the terminal.
pub(crate) fn printable(text: &str) -> String {
    let shown = weavr_types::shown_text(text);
    shown.chars().filter(|c| !c.is_control()).collect()
}

/// Opens `url` in the default browser; nothing happens if that fails (the address is printed).
pub(crate) fn open_browser(url: &str) {
    let program = if cfg!(windows) {
        "explorer.exe"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let _ = std::process::Command::new(program)
        .arg(url)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
}

pub(crate) fn text_field(value: &serde_json::Value, key: &str) -> String {
    value
        .get(key)
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_owned()
}

#[cfg(test)]
mod safety_tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use super::*;

    #[test]
    fn only_https_or_local_addresses_are_opened() {
        assert_eq!(
            browser_url("https://github.com/login/device"),
            Some("https://github.com/login/device")
        );
        assert_eq!(
            browser_url("http://127.0.0.1:8080/x"),
            Some("http://127.0.0.1:8080/x")
        );
        assert_eq!(
            browser_url("http://localhost/x"),
            Some("http://localhost/x")
        );
        for bad in [
            "http://evil.example/x",
            "http://localhost.evil.example/x",
            "http://localhost@evil.example/x",
            "http://localhost:@evil.example/x",
            "ms-msdt:/id x",
            "search-ms:query=x",
            r"\\server\share\run.exe",
            "file:///C:/x",
            "https://ok.example/\u{1b}[2J",
        ] {
            assert_eq!(browser_url(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn server_text_loses_control_characters_before_printing() {
        assert_eq!(printable("AB\u{1b}[31mCD\u{7}\r\n"), "AB[31mCD");
        assert_eq!(printable("çğü İ 1234-ABCD"), "çğü İ 1234-ABCD");
        assert_eq!(printable("el\u{202e}if\u{200b}\t\u{e0070}"), "elif");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The two programs come from different repositories: that their builds differ says nothing.
    #[test]
    fn a_restart_is_offered_only_if_it_brings_another_service() {
        const OURS: &str = "0.1.0+7c1b31b";
        const RUNNING: &str = "0.1.0+9c7c432";
        const NEXT: &str = "0.2.0+1f2e3d4";
        const BY_HAND: &str = "0.1.0";
        let says = |build: &str| Some(build.to_owned());
        let same = after_update(OURS, OURS, false, || unreachable!("asked for no reason"));
        assert_eq!(same, AfterUpdate::Nothing);
        // `older`: it lacks something this build needs.
        for (running, older, on_disk, left) in [
            (RUNNING, false, says(RUNNING), AfterUpdate::Nothing),
            (RUNNING, false, None, AfterUpdate::Nothing),
            (RUNNING, false, says(NEXT), AfterUpdate::Restart),
            (RUNNING, true, says(NEXT), AfterUpdate::Restart),
            (RUNNING, true, says(OURS), AfterUpdate::Restart),
            (RUNNING, true, says(RUNNING), AfterUpdate::InstallAgain),
            (RUNNING, true, None, AfterUpdate::InstallAgain),
            // Builds made by hand name no commit, so equal ones need not be the same.
            (BY_HAND, true, says(BY_HAND), AfterUpdate::Restart),
        ] {
            let shown = format!("{running} {older} {on_disk:?}");
            let found = after_update(OURS, running, older, || on_disk);
            assert_eq!(found, left, "{shown}");
        }
    }

    #[test]
    fn a_plain_weavr_opens_this_folder_or_the_last_one_from_home() {
        let home = Path::new("/home/ornek");
        let last = || Some(PathBuf::from("/isler/web"));
        let open = |at: &str, last| start_folder(at.into(), Some(home), last);
        assert_eq!(open("/isler/api", last()), PathBuf::from("/isler/api"));
        assert_eq!(open("/home/ornek", last()), PathBuf::from("/isler/web"));
        assert_eq!(open("/home/ornek", None), PathBuf::from("/home/ornek"));
    }
}
