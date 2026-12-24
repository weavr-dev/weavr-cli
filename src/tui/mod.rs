//! The terminal interface (§4, K-9; session-4): workspaces, tabs, panes and a status bar.

mod agent_list;
pub mod app;
mod asking;
mod begun;
pub mod browsers;
pub mod clipboard;
pub mod closing;
pub mod ended;
pub mod field;
pub mod find;
pub mod folders;
mod form;
pub mod frame;
mod going_on;
pub mod hits;
pub mod keymap;
pub mod keys;
pub mod keysheet;
pub mod launch;
pub mod links;
#[cfg(test)]
mod look;
mod meant;
mod moving;
pub mod names;
pub mod overlay;
mod page;
pub mod palette;
pub mod pane_widget;
pub mod panels;
mod pasting;
mod preferences;
pub mod questions;
pub mod shares;
pub mod sharing;
pub mod shown;
mod teaching;
#[cfg(test)]
mod testing;
pub mod theme;
pub mod toasts;
pub mod tree;
pub mod unsent;
mod updates;
pub mod view;
pub mod watch;
mod watching;
pub mod welcome;
mod work;

use std::collections::HashMap;
use std::io::{IsTerminal, Read};
use std::path::{Path, PathBuf};
use std::time::Duration;

use ratatui::backend::CrosstermBackend;
use ratatui::layout::Rect;
use ratatui::{Terminal, TerminalOptions, Viewport};
use serde_json::Value;
use tokio::sync::mpsc;
use tokio::time::MissedTickBehavior;
use weavr_types::{Layout, PaneId, SessionId, SessionState};

use crate::account;
use crate::attach::terminal::{self, RawTerminal};
use crate::browsers::FEW;
use crate::commands::{
    Failure, browser_url, call, interactive, open_browser, printable, remote_failure,
    start_failure, unexpected,
};
use crate::ipc::{
    self, AttachEvent, AttachWriter, Connection, GoingOnView, QuestionView, RemoteStatus, Request,
    Response, SessionView,
};
use crate::language;
use crate::login;
use crate::messages::Messages;
use crate::paths::StatePaths;
use crate::remote::RemoteError;
use crate::settings::Settings;
use crate::team::{Change, Overview, TeamShare};
use app::{App, Effect, Workspace};
use ended::Again;
use launch::What;
use page::Page;
use panels::{Login, TeamState};
use questions::Decision;
use shares::Shares;
use tree::Elsewhere;
use watch::Sample;
use watching::watch_agents;

/// The service's contract from which it starts again what ended, and says what can go on.
const CONTINUES: u32 = 4;

/// How often the interface checks the terminal size (K-11).
const TICK: Duration = Duration::from_millis(250);
/// While keys or output wait, they are taken in first; a frame is put off at most this long.
const DRAW_WITHIN: Duration = Duration::from_millis(33);
/// Mouse reports for presses, releases and drags, in the SGR encoding (session-3 F-1), and
/// markers around what is pasted. `RawTerminal` turns them off too, whichever way it ends.
const REPORTS_ON: &[u8] = b"\x1b[?1002h\x1b[?1006h\x1b[?2004h";
const REPORTS_OFF: &[u8] = b"\x1b[?2004l\x1b[?1006l\x1b[?1002l";

type Events = mpsc::Sender<(SessionId, Option<AttachEvent>)>;

/// How long the service may take to say what goes on; after that the person is asked.
const TELLS_WITHIN: Duration = Duration::from_secs(4);

/// How the interface was left.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Left {
    Closed,
    /// The person wants the service to start again, in the version that is installed.
    Restart,
}

/// The ids that stay as they are when a workspace is opened; `None` when nothing goes on by
/// itself.
fn going_on_by_itself(settings: &Settings) -> Option<Vec<String>> {
    (!settings.stay_stopped).then(|| settings.not_continued.clone())
}

/// In which of `sessions` something goes on; `None` when the service does not say.
async fn what_goes_on(paths: &StatePaths, sessions: &[SessionId]) -> Option<Vec<GoingOnView>> {
    let ask = async {
        let mut conn = ipc::connect(paths).await.ok()?;
        let sessions = sessions.iter().map(SessionId::to_string).collect();
        match conn.call(Request::GoingOn { sessions }).await.ok()? {
            Response::GoingOn { sessions } => Some(sessions),
            _ => None,
        }
    };
    tokio::time::timeout(TELLS_WITHIN, ask).await.ok()?
}

/// Ends those in which nothing goes on; gives back the others.
async fn end_idle(paths: &StatePaths, sessions: Vec<SessionId>) -> Vec<(SessionId, String)> {
    let going = what_goes_on(paths, &sessions).await;
    let mut kept = Vec::new();
    for id in sessions {
        let on = match &going {
            Some(going) => going.iter().find(|g| id.as_str() == g.session_id),
            None => {
                kept.push((id, String::new()));
                continue;
            }
        };
        if let Some(on) = on {
            kept.push((id, on.alias.clone()));
            continue;
        }
        if let Ok(mut conn) = ipc::connect(paths).await {
            let target = id.to_string();
            let _ = conn.call(Request::Terminate { target }).await;
        }
    }
    kept
}

/// `weavr workspace open [path]`.
pub(crate) async fn run(
    mut conn: Connection,
    paths: &StatePaths,
    m: &Messages,
    path: Option<PathBuf>,
) -> Result<Left, Failure> {
    let path = match path {
        Some(p) => std::path::absolute(p),
        None => std::env::current_dir(),
    }
    .map_err(|e| unexpected(m, e))?;
    let (cols, rows) = terminal::size();
    let lost: Vec<String> = conn.lost.iter().map(|s| s.alias.clone()).collect();
    let mut settings = Settings::load(paths);
    let shows = interactive() && std::io::stdout().is_terminal();
    let request = Request::OpenWorkspace {
        path: path.clone(),
        cols,
        rows,
        empty: false,
        ended: true,
        go_on: going_on_by_itself(&settings).filter(|_| shows),
    };
    let reply = call(&mut conn, m, request).await?;
    if let Response::Error { code } = &reply {
        return Err(start_failure(m, code, "", &path));
    }
    let Response::Workspace {
        path,
        layout,
        sessions,
        revision,
        went_on,
    } = reply
    else {
        return Err(unexpected(m, format!("{reply:?}")));
    };
    if !shows {
        let panes: usize = layout.tabs.iter().map(|t| t.root.leaves().len()).sum();
        let running = sessions.iter().filter(|s| s.state == SessionState::Running);
        let running = running.count();
        println!(
            "{}",
            m.fmt(
                "workspace.summary",
                &[
                    ("path", &path.display().to_string()),
                    ("tabs", &layout.tabs.len().to_string()),
                    ("panes", &panes.to_string()),
                    ("running", &running.to_string()),
                ],
            )
        );
        return Ok(Left::Closed);
    }

    let asked = std::env::var("WEAVR_LANG").ok();
    let system = language::of_the_system;
    let first = language::at_first_start(asked.as_deref(), &mut settings, paths, system);
    let first = first.map(Messages::for_language);
    let m = first.as_ref().unwrap_or(m);

    let stored = Stored::new(revision, &layout);
    let mut app = App::new(path, *layout, lost);
    app.speak(m.clone());
    app.settings = settings;
    app.greet();
    app.colours = theme::Colours::of(cfg!(windows), |name| std::env::var(name).ok());
    app.colour();
    app.team.server = login::default_server();
    let (events_tx, events) = mpsc::channel(1024);
    let (reports_tx, reports) = mpsc::unbounded_channel();
    let mut service = Service {
        conn,
        paths,
        events: events_tx,
        views: HashMap::new(),
        reports: reports_tx,
        login: None,
        round: 0,
        shares_asked: None,
        asking_shares: false,
        stored,
    };
    let watcher = tokio::spawn(watch_agents(paths.clone(), service.reports.clone()));
    let marker = tokio::spawn(watch_browsers(paths.clone(), service.reports.clone()));
    service.attach_all(&mut app, &sessions).await;
    app.tell_went_on(&went_on);
    service.refresh(&mut app).await;
    service.find_tools();
    let result = {
        let _raw = RawTerminal::enter().map_err(|e| unexpected(m, e))?;
        let _ = crossterm::execute!(std::io::stdout(), crossterm::terminal::EnterAlternateScreen);
        tell_terminal(REPORTS_ON);
        if app.asks_background() {
            tell_terminal(keys::ASK_BACKGROUND);
        }
        let result = event_loop(&mut app, &mut service, events, reports).await;
        tell_terminal(REPORTS_OFF);
        let _ = crossterm::execute!(std::io::stdout(), crossterm::terminal::LeaveAlternateScreen);
        result
    };
    watcher.abort();
    marker.abort();
    let _ = service.save(&mut app).await;
    result.map_err(|e| unexpected(m, e))?;
    if app.restarting {
        return Ok(Left::Restart);
    }
    println!(
        "{}",
        app.texts.fmt(
            "tui.left",
            &[("path", &app.workspace.display().to_string())]
        )
    );
    Ok(Left::Closed)
}

/// How often the interface asks the service which sessions and workspaces there are.
const BACKGROUND_REFRESH: Duration = Duration::from_secs(2);

/// How often the relay is asked what teammates share: with every refresh, so that a session
/// shared, renamed or ended on another computer shows within a moment.
const TEAM_SHARES_EVERY: Duration = Duration::from_secs(1);

/// The folder a person typed (see `folders::expand`), if there is one.
fn typed_folder(text: &str, base: &Path, home: Option<&Path>) -> Option<PathBuf> {
    let path = folders::expand(text, base, home)?;
    std::path::absolute(path).ok().filter(|p| p.is_dir())
}

/// How often the interface asks who is connected (`remote-1` §3.1).
const BROWSERS_POLL: Duration = Duration::from_secs(1);

/// Asks the service who is connected, on a connection of its own: nothing else may hold it up.
async fn watch_browsers(paths: StatePaths, reports: mpsc::UnboundedSender<Report>) {
    let mut open = None;
    loop {
        if open.is_none() {
            open = ipc::connect(&paths).await.ok();
        }
        let mut said = None;
        if let Some(conn) = &mut open {
            match conn.call(Request::RemoteStatus {}).await {
                Ok(Response::Remote(status)) => said = Some(*status),
                Ok(Response::Error { code }) if crate::commands::unknown_to_service(&code) => {
                    let _ = reports.send(Report::NoBrowsers);
                    return;
                }
                Ok(_) => {}
                Err(_) => open = None,
            }
        }
        if reports.send(Report::Browsers(said)).is_err() {
            return;
        }
        tokio::time::sleep(BROWSERS_POLL).await;
    }
}

/// Rings the terminal's bell; most terminals also flash their window or taskbar button.
fn ring() {
    use std::io::Write;
    let mut out = std::io::stdout();
    let _ = out.write_all(b"\x07");
    let _ = out.flush();
}

/// Sends the user's terminal an escape sequence that draws nothing.
fn tell_terminal(sequence: &[u8]) {
    use std::io::Write;
    let mut out = std::io::stdout();
    let _ = out.write_all(sequence);
    let _ = out.flush();
}

/// The whole terminal. Asked with every `TICK` only: on Windows each question is several round
/// trips to the console.
fn whole() -> Rect {
    let (cols, rows) = terminal::size();
    Rect::new(0, 0, cols, rows)
}

async fn event_loop(
    app: &mut App,
    service: &mut Service<'_>,
    mut events: mpsc::Receiver<(SessionId, Option<AttachEvent>)>,
    mut reports: mpsc::UnboundedReceiver<Report>,
) -> std::io::Result<()> {
    let mut page = Page::new(std::io::stdout());
    let mut area = whole();
    let options = TerminalOptions {
        viewport: Viewport::Fixed(area),
    };
    let mut terminal = Terminal::with_options(CrosstermBackend::new(page.pen()), options)?;
    terminal.clear()?;
    // Input is timed when it is read, so clicks keep their spacing even if handling lags.
    let (keys_tx, mut keys) = mpsc::channel::<(std::time::Instant, Vec<u8>)>(256);
    std::thread::spawn(move || {
        let mut stdin = std::io::stdin();
        let mut buf = [0u8; 1024];
        while let Ok(n) = stdin.read(&mut buf) {
            let read = (std::time::Instant::now(), buf[..n].to_vec());
            if n == 0 || keys_tx.blocking_send(read).is_err() {
                return;
            }
        }
    });
    let mut tick = tokio::time::interval(TICK);
    let mut refresh = tokio::time::interval(BACKGROUND_REFRESH);
    // What was missed while the computer was busy is not made up for.
    tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
    refresh.set_missed_tick_behavior(MissedTickBehavior::Delay);
    refresh.tick().await;
    let mut drawn: Option<std::time::Instant> = None;
    loop {
        let mut fitted = std::mem::take(&mut app.soon);
        fitted.extend(app.closings_due(std::time::Instant::now()));
        fitted.extend(app.arrive());
        fitted.extend(app.fit_sessions(area));
        if service.apply(app, fitted).await? {
            return Ok(());
        }
        app.tick(std::time::Instant::now());
        app.look_at_window(area, std::time::Instant::now());
        service.look_into(app);
        let waiting = !keys.is_empty() || !events.is_empty();
        if !waiting || drawn.is_none_or(|at| at.elapsed() >= DRAW_WITHIN) {
            terminal.draw(|frame| view::render(app, frame))?;
            page.send()?;
            drawn = Some(std::time::Instant::now());
        }
        let effects = tokio::select! {
            event = events.recv() => {
                match event {
                    Some((id, Some(AttachEvent::Snapshot(bytes)))) => app.on_snapshot(&id, &bytes),
                    Some((id, Some(AttachEvent::Output(bytes)))) => app.on_output(&id, &bytes),
                    Some((id, Some(AttachEvent::Resized { cols, rows, by_browser }))) => {
                        app.on_resized(&id, (cols, rows), by_browser);
                    }
                    Some((id, Some(AttachEvent::Ended { exit_code, continues }))) => {
                        app.endings.told(&id, continues);
                        app.on_ended(&id, exit_code);
                    }
                    Some((id, None)) => app.on_ended(&id, None),
                    None => return Ok(()),
                }
                Vec::new()
            }
            pressed = keys.recv() => {
                let Some((at, bytes)) = pressed else { return Ok(()) };
                app.on_keys_at(&bytes, area, at)
            }
            // Not while keys wait: they may be the rest of it.
            () = escape_due(app), if app.escape_due().is_some() && keys.is_empty() => {
                app.on_idle(area)
            }
            Some(report) = reports.recv() => {
                service.on_report(app, report).await;
                Vec::new()
            }
            _ = refresh.tick() => {
                service.refresh(app).await;
                Vec::new()
            }
            _ = tick.tick() => {
                let now = whole();
                if now != area {
                    area = now;
                    terminal.resize(area)?;
                }
                Vec::new()
            }
        };
        if service.apply(app, effects).await? {
            return Ok(());
        }
    }
}

/// Resolves when the waiting escape sequence is due (see `App::escape_due`).
async fn escape_due(app: &App) {
    if let Some(due) = app.escape_due() {
        tokio::time::sleep_until(tokio::time::Instant::from_std(due)).await;
    }
}

/// Why the service did not do what was asked, for the person who asked.
fn refusal(reply: &Response, texts: &Messages) -> Option<String> {
    match reply {
        Response::Error { code } => Some(match code.as_str() {
            // The running service is from before this request existed.
            "invalid_request" | "unsupported_request" => texts.get("error.older_service"),
            "workspace_in_use" => texts.get("tui.workspace_in_use"),
            "nothing_to_continue" => texts.get("tui.nothing_to_continue"),
            "refused_from_session" => texts.get("error.refused_from_session"),
            "caller_unverified" => texts.get("error.caller_unverified"),
            _ => texts.fmt("error.unexpected", &[("detail", code)]),
        }),
        Response::NotFound => Some(texts.get("tui.not_found")),
        _ => None,
    }
}

/// An open view on a session: where its input goes and the task that reads its output.
struct View {
    writer: AttachWriter,
    reader: tokio::task::JoinHandle<()>,
}

/// The interface's side of the local service.
struct Service<'a> {
    conn: Connection,
    paths: &'a StatePaths,
    events: Events,
    views: HashMap<SessionId, View>,
    reports: mpsc::UnboundedSender<Report>,
    /// The login waiting for its owner, if any.
    login: Option<tokio::task::JoinHandle<()>>,
    /// Counts logins, so that a report of a cancelled one is told apart.
    round: u64,
    /// When the relay was last asked what teammates share, and whether that is still going on.
    shares_asked: Option<std::time::Instant>,
    asking_shares: bool,
    stored: Stored,
}

/// The layout the service has, as far as this interface knows, and its revision. Another
/// interface or a browser may change it at any time.
struct Stored {
    /// `None` with a service from before revisions: the last one to save wins there.
    revision: Option<u64>,
    layout: Layout,
}

impl Stored {
    fn new(revision: u64, layout: &Layout) -> Stored {
        Stored {
            revision: (revision != 0).then_some(revision),
            layout: layout.clone(),
        }
    }
}

/// How long the team window waits for the service: longer than that waits for the relay, which
/// it may ask up to three times for one change.
const RELAY_WAIT: Duration = weavr_client::RELAY_LIMIT.saturating_mul(4);

/// News from work that runs beside the interface. Nothing that waits for the network runs in
/// the event loop, so drawing and typing go on (W-10).
enum Report {
    LoginStarted {
        round: u64,
        url: String,
        code: String,
    },
    LoginEnded {
        round: u64,
        result: Result<(), String>,
    },
    Team(Result<Overview, String>),
    Agents(Vec<Sample>),
    /// What a piece of background work did so far; `None` when the service does not know it.
    Work(String, Option<weavr_types::Work>),
    /// The open questions, as the service lists them.
    Questions(Vec<QuestionView>),
    /// The questions this computer sent.
    Asked(Value),
    /// What came of sending one.
    Sent {
        share: TeamShare,
        text: String,
        result: Result<Value, String>,
    },
    /// A question was taken back, or why not.
    TakenBack(Result<Value, String>),
    /// How a terminal of another workspace ended.
    EndedElsewhere {
        id: SessionId,
        alias: String,
        folder: PathBuf,
        code: Option<i32>,
    },
    /// What came of the owner's decision: the question's new state, or why it was not taken.
    Decided {
        id: String,
        result: Result<Value, String>,
    },
    Unshared {
        about: String,
        result: Result<(), String>,
    },
    Shared {
        about: String,
        result: Result<(), String>,
    },
    TeamShares(Result<Vec<TeamShare>, String>),
    /// Remote access as it is now; `None` when the service did not say.
    Browsers(Option<RemoteStatus>),
    /// The running service is from before remote access.
    NoBrowsers,
    /// How it stands with Weavr's own updates, or the code of a refusal.
    Update(updates::UpdateAsk, Result<weavr_client::UpdateView, String>),
    /// What came of a change to remote access, and how it is since.
    BrowsersChanged(Result<Response, String>, Option<RemoteStatus>),
    /// A session was asked to end; the reason when it did not.
    Terminated(Option<String>),
    /// In which of these sessions something goes on.
    GoingOn {
        why: closing::Purpose,
        sessions: Vec<SessionId>,
        going: Option<Vec<GoingOnView>>,
    },
    /// What was closed has ended, except these.
    EndedIdle(Vec<(SessionId, String)>),
    /// The folders offered for a new workspace.
    Projects {
        list: Vec<PathBuf>,
        home: Option<PathBuf>,
    },
    /// What a folder named in the folder field holds.
    Folder(folders::Inside),
    /// The AI tools on this computer.
    Tools(Vec<weavr_types::Provider>, Vec<ipc::OtherTool>),
    /// A sentence about the change, and an invite's link.
    Changed(Result<(Option<String>, Option<String>), String>),
}

/// What the owner is told about a question they decided. The name comes with the reply: an
/// answer that arrived at once has already left the list of open questions.
fn decision_said(texts: &Messages, item: &Value) -> Option<String> {
    match item["status"].as_str()? {
        "sending" | "ready" | "answered" => {
            let from = printable(item["from"].as_str().unwrap_or_default());
            Some(texts.fmt("tui.question.sent", &[("login", &from)]))
        }
        "declined" | "discarded" => Some(texts.get("tui.question.declined")),
        "revoked" => Some(texts.get("inbox.release_revoked")),
        _ => None,
    }
}

impl Service<'_> {
    /// Looks for the AI tools in a thread of its own: a folder on the `PATH` can be slow.
    fn find_tools(&self) {
        let (paths, reports) = (self.paths.clone(), self.reports.clone());
        tokio::spawn(async move {
            // A thread of its own: leaving the interface must not wait for a folder on another
            // computer.
            let (tell, told) = tokio::sync::oneshot::channel();
            std::thread::spawn(move || {
                let all = weavr_types::Provider::ALL.into_iter();
                let _ = tell.send(all.filter(|p| weavr_client::find(*p).is_some()).collect());
            });
            let found = told.await.unwrap_or_default();
            // On a connection of its own, so that nothing waits for it. An older service does
            // not name them.
            let asked = async {
                ipc::connect(&paths)
                    .await
                    .ok()?
                    .call(Request::AgentTools)
                    .await
                    .ok()
            };
            let others = match asked.await {
                Some(Response::AgentTools { others, .. }) => others,
                _ => Vec::new(),
            };
            let _ = reports.send(Report::Tools(found, others));
        });
    }

    /// Looks into the folder the folder field names, in a thread of its own: a folder on
    /// another computer can keep it waiting.
    fn look_into(&self, app: &mut App) {
        let Some(of) = app.folder_wanted() else {
            return;
        };
        let (base, reports) = (app.workspace.clone(), self.reports.clone());
        std::thread::spawn(move || {
            let home = weavr_client::user_home();
            let inside = folders::look_into(&of, &base, home.as_deref());
            let _ = reports.send(Report::Folder(inside));
        });
    }

    /// Runs `work` beside the interface and reports its result; the relay gets `RELAY_WAIT`.
    fn beside<T: Send + 'static>(
        &self,
        app: &App,
        work: impl Future<Output = Result<T, Failure>> + Send + 'static,
        report: fn(Result<T, String>) -> Report,
    ) {
        let reports = self.reports.clone();
        let texts = app.texts.clone();
        let server = app.team.account.clone().map(|(_, s)| s).unwrap_or_default();
        tokio::spawn(async move {
            let result = tokio::time::timeout(RELAY_WAIT, work).await;
            let result = result.unwrap_or_else(|_| {
                let late = RemoteError::Unreachable("timeout".to_owned());
                Err(remote_failure(&texts, &server, late))
            });
            let _ = reports.send(report(result.map_err(|f| f.message)));
        });
    }

    /// Whoever asks the service for an answer has read it, for every surface.
    async fn answer_read(&mut self, request_id: String) {
        let _ = self.conn.call(Request::Conversation { request_id }).await;
    }

    /// Sends a request that only a person may make, beside the interface: checking who asks and
    /// reaching the relay both take a moment.
    fn person_asks(
        &self,
        app: &App,
        about: String,
        request: Request,
        report: impl FnOnce(Result<Value, String>) -> Report + Send + 'static,
    ) {
        let (paths, texts, reports) = (self.paths.clone(), app.texts.clone(), self.reports.clone());
        let refused = match &request {
            Request::Grant { .. } | Request::Revoke { .. } => crate::access::service_failure,
            _ => crate::inbox::reply_failure,
        };
        let asks = matches!(request, Request::AskRemote { .. });
        tokio::spawn(async move {
            let work = async {
                let failed = |e: String| unexpected(&texts, e).message;
                let mut conn = ipc::connect(&paths)
                    .await
                    .map_err(|e| failed(e.to_string()))?;
                match conn.call(request).await {
                    Ok(Response::Json { value }) => Ok(value),
                    Ok(other) => Err(refused(&texts, &about, other).message),
                    Err(e) => Err(failed(e.to_string())),
                }
            };
            let result = tokio::time::timeout(RELAY_WAIT, work).await;
            let late = |_| {
                Err(match asks {
                    true => texts.get("tui.unsent.no_reply"),
                    false => unexpected(&texts, "timeout").message,
                })
            };
            let _ = reports.send(report(result.unwrap_or_else(late)));
        });
    }

    /// Asks about Weavr's own updates beside the interface: a download takes its time.
    fn ask_updates(&self, ask: updates::UpdateAsk) {
        let (paths, reports) = (self.paths.clone(), self.reports.clone());
        tokio::spawn(async move {
            let failed = |e: ipc::ConnectError| e.to_string();
            let work = async {
                let mut conn = ipc::connect(&paths).await.map_err(failed)?;
                match conn.call(ask.request()).await.map_err(failed)? {
                    Response::Update(view) => Ok(*view),
                    Response::Error { code } => Err(code),
                    other => Err(format!("{other:?}")),
                }
            };
            let _ = reports.send(Report::Update(ask, work.await));
        });
    }

    /// Changes remote access beside the interface. What the service refuses comes back as the
    /// sentence for the person.
    fn change_browsers(&self, app: &App, request: Request) {
        let (paths, texts, reports) = (self.paths.clone(), app.texts.clone(), self.reports.clone());
        tokio::spawn(async move {
            let work = async {
                let failed = |e: String| unexpected(&texts, e).message;
                let mut conn = ipc::connect(&paths)
                    .await
                    .map_err(|e| failed(e.to_string()))?;
                let reply = match conn.call(request).await {
                    Ok(Response::NotFound) => Err(Response::NotFound),
                    Ok(Response::Error { code }) => Err(Response::Error { code }),
                    Ok(done) => Ok(done),
                    Err(e) => return Err(failed(e.to_string())),
                };
                let request = Request::RemoteStatus {};
                let status = match conn.call(request).await {
                    Ok(Response::Remote(status)) => Some(*status),
                    _ => None,
                };
                let refused = |r| crate::browsers::reply_failure(&texts, &paths, r).message;
                Ok((reply.map_err(refused), status))
            };
            let result = tokio::time::timeout(RELAY_WAIT, work).await;
            let result = result.unwrap_or_else(|_| Err(unexpected(&texts, "timeout").message));
            let (reply, status) = result.unwrap_or_else(|reason| (Err(reason), None));
            let _ = reports.send(Report::BrowsersChanged(reply, status));
        });
    }

    fn browsers_changed(&self, app: &mut App, reply: Result<Response, String>) {
        app.browsers.busy = false;
        match reply {
            Ok(Response::RemoteOff(done)) => {
                app.browsers_cut(crate::browsers::cut(&app.texts, self.paths, &done, FEW));
            }
            Ok(Response::RemoteForgotten(done)) => {
                let name = std::mem::take(&mut app.browsers.forgetting);
                let text = crate::browsers::forgotten(&app.texts, self.paths, &name, &done, FEW);
                app.browser_forgotten(text);
            }
            Ok(Response::RemoteCode { code, offer, .. }) => {
                let account = account::load(self.paths);
                let place = account.map(|a| (printable(&a.server), printable(&a.device_name)));
                let (server, computer) = place.unwrap_or_default();
                app.browsers.code = Some(browsers::Code {
                    code,
                    offer,
                    server,
                    computer,
                });
            }
            Ok(_) => {}
            Err(reason) => {
                // Without a window that shows it, the person would not learn of it.
                let on_page = matches!(
                    &app.overlay,
                    Some(overlay::Overlay::Panel(p))
                        if matches!(p.page, Some(overlay::Page::Browsers | overlay::Page::PairBrowser))
                );
                if on_page {
                    app.browsers.error = Some(reason);
                } else {
                    app.tell(reason);
                }
            }
        }
    }

    fn load_team(&self, app: &mut App) {
        app.team.busy = true;
        app.team.error = None;
        let (paths, texts) = (self.paths.clone(), app.texts.clone());
        let work = async move { crate::team::overview(&paths, &texts).await };
        self.beside(app, work, Report::Team);
        app.refresh_page();
    }

    async fn cancel_login(&mut self, app: &mut App) {
        if let Some(login) = self.login.take() {
            login.abort();
            let _ = login.await;
        }
        self.round += 1;
        app.team.login = None;
    }

    async fn connect(&mut self, app: &mut App, server: String) {
        self.cancel_login(app).await;
        if account::load(self.paths).is_some() {
            self.read_link(app).await;
            if !app.team.lost() {
                // Logged in elsewhere since the window was drawn, for example in a pane.
                return self.refresh_team(app).await;
            }
            // The relay or the secure store no longer has this one: the login replaces it.
        }
        app.team = TeamState {
            server: server.clone(),
            login: Some(Login::Starting),
            to_share: app.team.to_share.take(),
            ..TeamState::default()
        };
        let (paths, texts, reports) = (self.paths.clone(), app.texts.clone(), self.reports.clone());
        let round = self.round;
        self.login = Some(tokio::spawn(async move {
            let work = async {
                let Some(pending) = login::begin_again(&paths, &texts, server).await? else {
                    return Ok(());
                };
                let _ = reports.send(Report::LoginStarted {
                    round,
                    url: printable(&pending.start.verification_uri),
                    code: printable(&pending.start.user_code),
                });
                pending.finish(&texts, &paths).await.map(|_| ())
            };
            let result = work.await.map_err(|f: Failure| f.message);
            let _ = reports.send(Report::LoginEnded { round, result });
        }));
    }

    async fn read_link(&mut self, app: &mut App) {
        if let Ok(Response::Link { state }) = self.conn.call(Request::LinkStatus).await {
            app.team.link = Some(state);
        }
    }

    async fn on_report(&mut self, app: &mut App, report: Report) {
        match report {
            Report::LoginStarted { round, url, code } if round == self.round => {
                if let Some(safe) = browser_url(&url) {
                    open_browser(safe);
                }
                app.team.login = Some(Login::Waiting { url, code });
            }
            // Confirmed and stored, even if it was cancelled in the same moment.
            Report::LoginEnded { result: Ok(()), .. } => {
                app.team.login = None;
                let _ = self.conn.call(Request::ReloadAccount).await;
                self.refresh(app).await;
            }
            Report::LoginEnded {
                round,
                result: Err(reason),
            } if round == self.round => {
                app.team.login = None;
                app.team.error = Some(reason);
            }
            Report::LoginStarted { .. } | Report::LoginEnded { .. } => {}
            Report::Agents(samples) => {
                let news = app.agents_seen(samples, std::time::Instant::now());
                app.refresh_share();
                if app.looks_for_skill() {
                    app.skill = crate::skill::places().unwrap_or_default();
                }
                if let Some(id) = app.looked_at() {
                    watching::look_at(self.paths.clone(), self.reports.clone(), id.to_owned());
                }
                if news && !app.settings.quiet {
                    ring();
                }
                return;
            }
            Report::Work(id, work) => {
                app.work_came(&id, work);
                return;
            }
            Report::Questions(list) => {
                let news = app.questions.update(&list, std::time::Instant::now());
                if news && !app.settings.quiet {
                    ring();
                }
            }
            Report::Asked(list) => {
                if app.questions_asked(&list) && !app.settings.quiet {
                    ring();
                }
                if let Some(id) = app.read_as_it_came() {
                    self.answer_read(id).await;
                }
            }
            Report::Sent {
                share,
                text,
                result,
            } => app.question_sent(share, &text, result),
            // What it is now comes with the next list.
            Report::TakenBack(Ok(_)) => {}
            Report::TakenBack(Err(reason)) => app.say_failed(reason),
            Report::EndedElsewhere {
                id,
                alias,
                folder,
                code,
            } => app.ended_elsewhere((&id, alias), folder, code),
            Report::Decided { id, result } => {
                let said = result
                    .as_ref()
                    .ok()
                    .and_then(|item| decision_said(&app.texts, item));
                let now = std::time::Instant::now();
                let result = result.map(|item| watching::question_in(&item));
                app.questions.decided(&id, result, now);
                if let Some(text) = said {
                    app.say(text);
                }
            }
            Report::Shared { about, result } => {
                app.shared(&about, result);
                self.refresh(app).await;
            }
            Report::Browsers(status) => {
                if app.browsers_told(status) {
                    ring();
                }
            }
            Report::Update(ask, answer) => app.updates_told(ask, answer),
            Report::NoBrowsers => app.browsers.old_service = true,
            Report::BrowsersChanged(reply, status) => {
                if status.is_some() && app.browsers_told(status) {
                    ring();
                }
                self.browsers_changed(app, reply);
            }
            // A list that cannot be read leaves the last one; the team line says the link is down.
            Report::TeamShares(result) => {
                self.asking_shares = false;
                if let Ok(list) = result {
                    app.team_shares = list;
                }
            }
            Report::Projects { list, home } => app.projects_found(list, home),
            Report::Folder(inside) => app.folder_seen(inside),
            Report::Tools(found, others) => app.tools_found(found, others),
            Report::Terminated(refused) => {
                if let Some(reason) = refused {
                    app.tell(reason);
                }
                self.refresh(app).await;
            }
            Report::GoingOn {
                why,
                sessions,
                going,
            } => {
                let mut effects = Vec::new();
                let now = std::time::Instant::now();
                app.told_what_goes_on(why, &sessions, going, now, &mut effects);
                app.soon.append(&mut effects);
            }
            Report::EndedIdle(kept) => {
                self.refresh(app).await;
                app.told_kept(kept);
            }
            Report::Unshared { about, result } => {
                match result {
                    Ok(()) => {
                        app.say(app.texts.fmt("tui.sharing_stopped", &[("about", &about)]));
                    }
                    Err(reason) => app.say_failed(reason),
                }
                self.refresh(app).await;
            }
            Report::Team(result) => {
                app.team.busy = false;
                match result {
                    Ok(overview) => app.team.overview = Some(overview),
                    Err(reason) => app.team.error = Some(reason),
                }
            }
            Report::Changed(Ok((note, invite))) => {
                app.team.changing = false;
                app.team.note = note;
                app.team.invite = invite;
                self.load_team(app);
            }
            Report::Changed(Err(reason)) => {
                app.team.changing = false;
                app.team.busy = false;
                app.team.error = Some(reason);
            }
        }
        app.refresh_page();
    }

    /// Reads the account and its link; the team is asked for once after a login, also one made
    /// with `weavr login`. Without an account nothing here reaches the network (WR-PRD-01).
    async fn refresh_team(&mut self, app: &mut App) {
        let account = account::load(self.paths).map(|a| (printable(&a.login), a.server));
        if account != app.team.account {
            app.team.overview = None;
            app.team.invite = None;
            app.team.note = None;
            app.team.error = None;
            app.team.account = account;
        }
        self.read_link(app).await;
        let team = &app.team;
        if team.account.is_some() && team.overview.is_none() && !team.busy && team.error.is_none() {
            self.load_team(app);
        }
        self.load_team_shares(app);
        if app.updates_due(std::time::Instant::now()) {
            self.ask_updates(updates::UpdateAsk::See);
        }
        app.refresh_page();
    }

    /// Asks the relay what teammates share, now and then and one question at a time.
    fn load_team_shares(&mut self, app: &mut App) {
        if app.team.account.is_none() || app.team.lost() {
            app.team_shares.clear();
            self.shares_asked = None;
            return;
        }
        let recent = |t: std::time::Instant| t.elapsed() < TEAM_SHARES_EVERY;
        if self.asking_shares || self.shares_asked.is_some_and(recent) {
            return;
        }
        self.asking_shares = true;
        self.shares_asked = Some(std::time::Instant::now());
        let (paths, texts) = (self.paths.clone(), app.texts.clone());
        let work = async move { crate::team::shared_with_me(&paths, &texts).await };
        self.beside(app, work, Report::TeamShares);
    }

    /// Sends a request a person asked for. A refusal is shown in a window and gives `None`:
    /// the interface stays open (W-13).
    async fn ask(&mut self, app: &mut App, request: Request) -> std::io::Result<Option<Response>> {
        let reply = self.conn.call(request).await;
        let reply = reply.map_err(|e| std::io::Error::other(e.to_string()))?;
        if let Some(reason) = refusal(&reply, &app.texts) {
            app.tell(reason);
            return Ok(None);
        }
        Ok(Some(reply))
    }

    /// Stores the layout; `false` when somebody else changed it meanwhile. The interface then
    /// shows theirs, as the service has it.
    async fn save(&mut self, app: &mut App) -> std::io::Result<bool> {
        let failed = |e: ipc::ConnectError| std::io::Error::other(e.to_string());
        // A new version of the service may number the same layout otherwise, once.
        for last in [false, true] {
            let request = Request::SaveLayout {
                path: app.workspace.clone(),
                layout: app.layout.clone(),
                revision: self.stored.revision,
            };
            match self.conn.call(request).await.map_err(failed)? {
                Response::LayoutSaved { revision } => {
                    self.stored = Stored::new(revision, &app.layout);
                }
                Response::Error { code } if code == "layout_changed" => {
                    let request = Request::OpenWorkspace {
                        path: app.workspace.clone(),
                        cols: 80,
                        rows: 24,
                        empty: true,
                        ended: true,
                        go_on: None,
                    };
                    let reply = self.conn.call(request).await.map_err(failed)?;
                    let Response::Workspace {
                        layout,
                        sessions,
                        revision,
                        ..
                    } = reply
                    else {
                        return Ok(true);
                    };
                    let same = *layout == self.stored.layout;
                    self.stored = Stored::new(revision, &layout);
                    if same && !last {
                        continue;
                    }
                    self.close_views().await;
                    app.follow(*layout);
                    self.attach_all(app, &sessions).await;
                    return Ok(false);
                }
                _ => {}
            }
            break;
        }
        Ok(true)
    }

    /// `save` after something the person did, who is told when it went another way.
    async fn save_said(&mut self, app: &mut App) -> std::io::Result<bool> {
        let kept = self.save(app).await?;
        if !kept {
            app.say(app.texts.get("tui.changed_elsewhere"));
        }
        Ok(kept)
    }

    /// Attaches a view to a session and feeds its events into the interface.
    async fn open_view(
        &mut self,
        app: &mut App,
        (session, alias): (&str, &str),
        (cols, rows): (u16, u16),
    ) {
        let Ok(id) = SessionId::parse(session) else {
            return;
        };
        if !app.sessions.contains_key(&id) {
            app.add_session(id.clone(), alias.to_owned(), cols, rows);
        }
        let Ok(conn) = ipc::connect(self.paths).await else {
            return;
        };
        let Ok(attached) = conn.attach(session, cols, rows).await else {
            return;
        };
        app.started_with(id.clone(), &attached.session);
        if let Some(shown) = app.sessions.get_mut(&id) {
            shown.opened = true;
        }
        if attached.session.state != SessionState::Running {
            // Its last screen is drawn at the size it had, not at that of its pane.
            app.expect_last_screen(&id, attached.session.exit_code);
        }
        let (_, mut reader, writer) = attached.into_split();
        let events = self.events.clone();
        let from = id.clone();
        let reader = tokio::spawn(async move {
            loop {
                match reader.next_event().await {
                    Ok(event) => {
                        let last = matches!(event, AttachEvent::Ended { .. });
                        if events.send((from.clone(), Some(event))).await.is_err() || last {
                            return;
                        }
                    }
                    Err(_) => {
                        let _ = events.send((from, None)).await;
                        return;
                    }
                }
            }
        });
        self.views.insert(id, View { writer, reader });
    }

    /// Opens a view on each session at the size of its pane, so the snapshot it gets replays
    /// without gaps.
    async fn attach_all(&mut self, app: &mut App, sessions: &[SessionView]) {
        let (cols, rows) = terminal::size();
        let whole = Rect::new(0, 0, cols, rows);
        for session in sessions {
            let size = SessionId::parse(&session.id)
                .ok()
                .and_then(|id| app.view_size(&id, whole))
                .unwrap_or((cols, rows));
            self.open_view(app, (&session.id, &session.alias), size)
                .await;
        }
        app.offer_to_go_on();
    }

    /// Opens a view on `session` at the size of the pane that shows it.
    async fn attach(&mut self, app: &mut App, session: &SessionId, alias: &str) {
        let (cols, rows) = terminal::size();
        let size = app
            .view_size(session, Rect::new(0, 0, cols, rows))
            .unwrap_or((cols, rows));
        self.open_view(app, (&session.to_string(), alias), size)
            .await;
    }

    /// Leaves the open workspace without saving it and shows the one at `path`.
    async fn show(&mut self, app: &mut App, path: PathBuf) -> std::io::Result<()> {
        let (cols, rows) = terminal::size();
        let request = Request::OpenWorkspace {
            path,
            cols,
            rows,
            empty: false,
            ended: true,
            go_on: going_on_by_itself(&app.settings),
        };
        let Some(Response::Workspace {
            path,
            layout,
            sessions,
            revision,
            went_on,
        }) = self.ask(app, request).await?
        else {
            return Ok(());
        };
        self.close_views().await;
        self.stored = Stored::new(revision, &layout);
        app.switch(path, *layout);
        self.attach_all(app, &sessions).await;
        app.tell_went_on(&went_on);
        self.refresh(app).await;
        // Makes it the most recent one, which a plain `weavr` opens (W-1).
        self.save(app).await.map(|_| ())
    }

    async fn close_views(&mut self) {
        for (_, view) in self.views.drain() {
            view.reader.abort();
            // Waited for, so nothing of the old view arrives after the new one opens.
            let _ = view.reader.await;
        }
    }

    /// Brings the lists up to date: workspaces, sessions started or ended elsewhere and the
    /// inbox. A session started elsewhere is attached to the tab it was given.
    async fn refresh(&mut self, app: &mut App) {
        let mut places = Vec::new();
        if let Ok(Response::Sessions { sessions }) = self.conn.call(Request::ListSessions).await {
            let here = weavr_types::workspace_key(&app.workspace);
            let mut running = Vec::new();
            app.descriptions.clear();
            app.places.clear();
            let before = std::mem::take(&mut app.elsewhere);
            let runs = |id: &SessionId| {
                let mut running = sessions.iter().filter(|s| s.state == SessionState::Running);
                running.any(|s| s.id == id.to_string())
            };
            for gone in before.into_iter().filter(|t| !runs(&t.id)) {
                let ended = (gone.id, gone.alias, gone.folder);
                watching::ask_ending(self.paths.clone(), self.reports.clone(), ended);
            }
            for session in sessions {
                let home = session.listed_in().to_path_buf();
                let key = weavr_types::workspace_key(&home);
                let folder = weavr_types::workspace_key(&session.workspace);
                if let Ok(id) = SessionId::parse(&session.id) {
                    let starter = session.started_by.as_deref();
                    let listed = tree::Listed {
                        starter: starter.and_then(|s| SessionId::parse(s).ok()),
                        home: home.clone(),
                        folder: session.workspace.clone(),
                    };
                    app.places.insert(id, listed);
                }
                if session.state != SessionState::Running {
                    // It ended before it had a tab, and gets one now.
                    let id = SessionId::parse(&session.id).ok();
                    if let Some(id) = id.filter(|_| session.unplaced && key == here) {
                        running.push((id, session.alias));
                    }
                    continue;
                }
                if key == here
                    && let Ok(id) = SessionId::parse(&session.id)
                {
                    if let Some(description) = session.description {
                        app.descriptions.insert(id.clone(), description);
                    }
                    running.push((id, session.alias));
                } else if let Ok(id) = SessionId::parse(&session.id) {
                    app.elsewhere.push(Elsewhere {
                        id,
                        alias: session.alias,
                        folder: home,
                    });
                }
                // A share reaches a folder, wherever its terminals are listed.
                places.push((session.id, folder));
            }
            let now = crate::output::iso8601_utc(crate::output::now_ms());
            let held = crate::access::held(&mut self.conn, self.paths).await;
            app.shares = Shares::new(&held, &places, &now);
            for effect in app.sync_running(running) {
                match effect {
                    Effect::Attach { session, alias } => self.attach(app, &session, &alias).await,
                    // Tried again with the next change of the layout.
                    _ => drop(self.save(app).await),
                }
            }
        }
        let reply = self.conn.call(Request::ListWorkspaces).await;
        if let Ok(Response::Workspaces { workspaces }) = reply {
            // The service lists the latest first; the column shows them by name.
            app.recent = workspaces.iter().map(|w| w.path.clone()).collect();
            let mut listed: Vec<Workspace> = workspaces
                .into_iter()
                .map(|w| Workspace {
                    path: w.path,
                    title: w.title,
                    place: w.place,
                })
                .collect();
            listed.extend(tree::unlisted(&app.elsewhere, &listed));
            app.set_workspaces(listed);
        }
        self.refresh_team(app).await;
    }

    /// Starts a program and shows it in `pane`: its session, and whether the layout was kept.
    async fn start(
        &mut self,
        app: &mut App,
        pane: PaneId,
        request: Request,
    ) -> std::io::Result<(Option<SessionId>, bool)> {
        let (cols, rows) = terminal::size();
        let (mut started, mut alias) = (None, String::new());
        if let Some(Response::Session { session }) = self.ask(app, request).await?
            && let Ok(id) = SessionId::parse(&session.id)
        {
            app.assign(pane, id.clone(), session.alias.clone(), cols, rows);
            self.open_view(app, (&session.id, &session.alias), (cols, rows))
                .await;
            let early = app.typed_early(pane, &id);
            self.send(&id, &early).await;
            (started, alias) = (Some(id), session.alias);
        } else {
            app.start_failed(pane);
        }
        let kept = self.save_said(app).await?;
        if let Some(id) = started.as_ref().filter(|_| !kept) {
            self.show_started(app, id, &alias).await?;
        }
        Ok((started, kept))
    }

    /// Its pane went with the layout that somebody else changed: what the person types next is
    /// for what they started.
    async fn show_started(
        &mut self,
        app: &mut App,
        id: &SessionId,
        alias: &str,
    ) -> std::io::Result<()> {
        if app.pane_of(id).is_some() {
            return Ok(());
        }
        app.bring_back(id.clone(), &mut Vec::new());
        if !self.views.contains_key(id) {
            self.attach(app, id, alias).await;
        }
        self.save(app).await.map(|_| ())
    }

    async fn send(&mut self, session: &SessionId, bytes: &[u8]) {
        if let Some(view) = self.views.get_mut(session) {
            let _ = view.writer.send_input(bytes).await;
        }
    }

    /// Carries out the interface's effects; returns `true` when it should close.
    async fn apply(&mut self, app: &mut App, effects: Vec<Effect>) -> std::io::Result<bool> {
        // Whether the panes the effects name are still those of the layout.
        let mut kept = true;
        for effect in effects {
            match effect {
                Effect::StartAgain { .. } | Effect::Attach { .. } if !kept => {}
                Effect::Input { session, bytes } => self.send(&session, &bytes).await,
                Effect::Resize {
                    session,
                    cols,
                    rows,
                } => {
                    if let Some(view) = self.views.get_mut(&session) {
                        let _ = view.writer.resize(cols, rows).await;
                    }
                }
                Effect::StartAgain { pane, session, how } => {
                    let Some(again) = app.endings.program(&session).cloned() else {
                        continue;
                    };
                    let (cols, rows) = terminal::size();
                    let request = match self.conn.contract >= CONTINUES {
                        true => Request::StartAgain {
                            session: session.to_string(),
                            going_on: how == Again::GoingOn,
                            cols,
                            rows,
                        },
                        false => Request::StartSession {
                            alias: app.ended_name(pane),
                            program: again.program,
                            args: again.args,
                            cwd: again.folder,
                            cols,
                            rows,
                        },
                    };
                    kept = self.start(app, pane, request).await?.1;
                }
                Effect::Start { pane, what } => {
                    // The person may already type for it: it gets a tab of the new layout.
                    let pane = if kept {
                        pane
                    } else {
                        app.start_elsewhere(pane)
                    };
                    let mut found = PathBuf::new();
                    if let What::Tool(tool) = what {
                        let Some(file) = weavr_client::find(tool) else {
                            let tool = [("tool", tool.name())];
                            app.tell(app.texts.fmt("tui.launch.gone", &tool));
                            app.start_failed(pane);
                            kept &= self.save_said(app).await?;
                            continue;
                        };
                        found = file;
                    }
                    let shell = std::env::var("SHELL").ok();
                    let new = launch::New {
                        alias: app.name_to_start(pane, &what),
                        cwd: app.workspace.clone(),
                        size: terminal::size(),
                    };
                    let request = what.clone().request(new, &found, shell.as_deref());
                    let (id, still) = self.start(app, pane, request).await?;
                    if let Some(id) = id {
                        app.started.insert(id, what);
                    }
                    kept &= still;
                }
                Effect::Terminate { session } => {
                    // Beside the interface: a slow program must not hold the screen still.
                    let (paths, reports) = (self.paths.clone(), self.reports.clone());
                    let texts = app.texts.clone();
                    tokio::spawn(async move {
                        let request = Request::Terminate {
                            target: session.to_string(),
                        };
                        let reply = match ipc::connect(&paths).await {
                            Ok(mut conn) => conn.call(request).await.map_err(|e| e.to_string()),
                            Err(e) => Err(e.to_string()),
                        };
                        let refused = reply.map_or_else(Some, |r| refusal(&r, &texts));
                        let _ = reports.send(Report::Terminated(refused));
                    });
                }
                Effect::WhatGoesOn { sessions, why } => {
                    let (paths, reports) = (self.paths.clone(), self.reports.clone());
                    tokio::spawn(async move {
                        let going = what_goes_on(&paths, &sessions).await;
                        let _ = reports.send(Report::GoingOn {
                            why,
                            sessions,
                            going,
                        });
                    });
                }
                Effect::EndIdle { sessions } => {
                    let (paths, reports) = (self.paths.clone(), self.reports.clone());
                    tokio::spawn(async move {
                        let kept = end_idle(&paths, sessions).await;
                        let _ = reports.send(Report::EndedIdle(kept));
                    });
                }
                Effect::Restart => {
                    app.restarting = true;
                    return Ok(true);
                }
                Effect::RenameSession { session, alias } => {
                    let target = session.to_string();
                    let request = Request::Rename { target, alias };
                    if self.ask(app, request).await?.is_some() {
                        self.refresh(app).await;
                    }
                }
                Effect::DescribeSession {
                    session,
                    description,
                } => {
                    let target = session.to_string();
                    let request = Request::Describe {
                        target,
                        description,
                    };
                    if self.ask(app, request).await?.is_some() {
                        self.refresh(app).await;
                    }
                }
                Effect::SaveLayout => kept = self.save_said(app).await?,
                Effect::AskBackground => tell_terminal(keys::ASK_BACKGROUND),
                Effect::Attach { session, alias } => self.attach(app, &session, &alias).await,
                Effect::OpenWorkspace { path } => {
                    self.save(app).await?;
                    self.show(app, path).await?;
                }
                Effect::OpenFolder { text } => {
                    let home = weavr_client::user_home();
                    match typed_folder(&text, &app.workspace, home.as_deref()) {
                        None => app.input_error(app.texts.get("tui.folder_missing")),
                        Some(path) => {
                            app.overlay = None;
                            if !app.is_open(&path) {
                                self.save(app).await?;
                                self.show(app, path).await?;
                            }
                        }
                    }
                }
                Effect::CompleteFolder { text } => {
                    let home = weavr_client::user_home();
                    let done = folders::complete(&text, &app.workspace, home.as_deref());
                    app.folder_completed(&text, done);
                }
                Effect::FindProjects => {
                    let (recent, reports) = (app.recent.clone(), self.reports.clone());
                    // A thread of its own: the interface neither waits for the search while it
                    // runs nor when it closes.
                    std::thread::spawn(move || {
                        let home = weavr_client::user_home();
                        let list = folders::projects(home.as_deref(), &recent);
                        let _ = reports.send(Report::Projects { list, home });
                    });
                }
                Effect::RenameWorkspace { path, title } => {
                    let open = app.is_open(&path);
                    let request = Request::RenameWorkspace {
                        path,
                        title: title.clone(),
                    };
                    if self.ask(app, request).await?.is_some() {
                        if open {
                            app.layout.title = (!title.is_empty()).then_some(title);
                        }
                        self.refresh(app).await;
                    }
                }
                Effect::OrderWorkspaces { paths } => {
                    // Shown already; the list as it is kept tells what became of it.
                    let request = Request::OrderWorkspaces { paths };
                    if self.ask(app, request).await?.is_none() {
                        // Or every step of the mouse would ask again.
                        app.let_go();
                        self.refresh(app).await;
                    }
                }
                Effect::ForgetWorkspace { path } => {
                    let open = app.is_open(&path);
                    if self
                        .ask(app, Request::ForgetWorkspace { path })
                        .await?
                        .is_none()
                    {
                        continue;
                    }
                    let next = app.workspaces().iter().find(|w| !app.is_open(&w.path));
                    match next.map(|w| w.path.clone()).filter(|_| open) {
                        Some(next) => self.show(app, next).await?,
                        None => self.refresh(app).await,
                    }
                }
                Effect::Paste { session } => {
                    let text = tokio::task::spawn_blocking(clipboard::paste).await;
                    if let Ok(Ok(text)) = text
                        && !text.is_empty()
                        && let Some(bytes) = app.paste(&session, &text)
                    {
                        self.send(&session, &bytes).await;
                    }
                }
                Effect::Copy { text } => {
                    // Not awaited: starting the copier takes a moment, and the interface keeps
                    // drawing and reading clicks meanwhile. A failed copy only loses that copy.
                    drop(tokio::task::spawn_blocking(move || clipboard::copy(&text)));
                }
                Effect::Connect { server } => {
                    self.connect(app, server).await;
                    app.refresh_page();
                }
                Effect::CancelLogin => {
                    self.cancel_login(app).await;
                    app.refresh_page();
                }
                Effect::Browse { url } => {
                    if let Some(safe) = browser_url(&url) {
                        open_browser(safe);
                    }
                }
                Effect::OpenLink { address } => {
                    if let Some(address) = links::address(&address) {
                        open_browser(&address);
                    }
                }
                Effect::LoadTeam => self.load_team(app),
                Effect::ChangeTeam(change) => {
                    // Team changes are a person's decision (OQ-19): not from inside a session.
                    // Choosing the active team only changes this computer.
                    if !matches!(change, Change::Use(_))
                        && self.ask(app, Request::PersonCheck).await?.is_none()
                    {
                        (app.team.busy, app.team.changing) = (false, false);
                        continue;
                    }
                    app.team.busy = true;
                    app.team.note = None;
                    app.team.error = None;
                    let (paths, texts) = (self.paths.clone(), app.texts.clone());
                    let work = async move { crate::team::change(&paths, &texts, change).await };
                    self.beside(app, work, Report::Changed);
                    app.refresh_page();
                }
                Effect::Decide { id, decision } => {
                    let request_id = id.clone();
                    let request = match decision {
                        Decision::Accept => Request::InboxAccept { request_id },
                        Decision::Decline => Request::InboxDecline { request_id },
                        Decision::Discard => Request::InboxDiscard { request_id },
                        Decision::Release(text) => Request::InboxRelease { request_id, text },
                    };
                    self.person_asks(app, id.clone(), request, |result| Report::Decided {
                        id,
                        result,
                    });
                }
                Effect::Share { request, about } => {
                    self.person_asks(app, about.clone(), *request, |result| Report::Shared {
                        about,
                        result: result.map(|_| ()),
                    });
                }
                Effect::Ask { share, text } => {
                    let request = asking::request(&share, &text);
                    let target = format!("@{}/{}", share.owner, share.alias);
                    self.person_asks(app, target, request, |result| Report::Sent {
                        share,
                        text,
                        result,
                    });
                }
                Effect::AnswerRead { id } => self.answer_read(id).await,
                Effect::LookAt { id } => {
                    watching::look_at(self.paths.clone(), self.reports.clone(), id);
                }
                Effect::TakeBack { id } => {
                    let request = Request::CancelRequest {
                        request_id: id.clone(),
                    };
                    self.person_asks(app, id, request, Report::TakenBack);
                }
                Effect::StopSharing { grant, about } => {
                    let request = Request::Revoke {
                        grant_id: grant,
                        capability: None,
                    };
                    self.person_asks(app, about.clone(), request, |result| Report::Unshared {
                        about,
                        result: result.map(|_| ()),
                    });
                }
                Effect::Update(ask) => self.ask_updates(ask),
                Effect::TurnBrowsersOn => {
                    self.change_browsers(app, Request::RemoteSet { on: true });
                }
                Effect::CutBrowsers => {
                    self.change_browsers(app, Request::RemoteSet { on: false });
                }
                Effect::PairBrowser => self.change_browsers(app, Request::RemotePair),
                Effect::ForgetBrowser { id } => {
                    self.change_browsers(app, Request::RemoteForget { browser: id });
                }
                Effect::CopyPairCode => {
                    if let Some(code) = &app.browsers.code {
                        let text = code.code.0.clone();
                        drop(tokio::task::spawn_blocking(move || clipboard::copy(&text)));
                    }
                }
                // Saved by the way: when that fails, it is only said again next time.
                Effect::Welcomed => drop(app.settings.save(self.paths)),
                Effect::SaveSettings => {
                    // Another window may have closed the card of the first run meanwhile.
                    app.settings.welcomed |= Settings::load(self.paths).welcomed;
                    if let Err(e) = app.settings.save(self.paths) {
                        let detail = e.to_string();
                        app.tell(app.texts.fmt("error.unexpected", &[("detail", &detail)]));
                    }
                }
                Effect::FindTools => self.find_tools(),
                Effect::FindAgents => {
                    let found = weavr_types::Provider::ALL
                        .into_iter()
                        .filter(|p| weavr_client::installed(*p));
                    app.installed = Some(found.collect());
                    match self.conn.call(Request::AgentTools).await {
                        Ok(Response::AgentTools {
                            answering,
                            added,
                            broken,
                            ..
                        }) => {
                            app.answering = Some(answering);
                            let shown =
                                |names: Vec<String>| names.iter().map(|n| printable(n)).collect();
                            app.added_agents = (shown(added), shown(broken));
                        }
                        Ok(reply) => {
                            if let Some(why) = refusal(&reply, &app.texts) {
                                app.tell(why);
                            }
                        }
                        Err(_) => {}
                    }
                    app.skill = crate::skill::places().unwrap_or_default();
                    app.refresh_page();
                }
                Effect::Skill { install } => {
                    // As it is now: a person may have changed a copy since it was looked at.
                    let done = crate::skill::places().and_then(|places| match install {
                        true => crate::skill::install(&places, false).map(drop),
                        false => crate::skill::remove(&places, false).map(drop),
                    });
                    app.skill = crate::skill::places().unwrap_or_default();
                    match done {
                        Err(e) => {
                            let detail = e.to_string();
                            app.tell(app.texts.fmt("error.unexpected", &[("detail", &detail)]));
                        }
                        // The window of the integrations says it by itself.
                        Ok(()) if install && app.overlay.is_none() => app.tell_taught(),
                        Ok(()) => {}
                    }
                    app.refresh_page();
                }
                Effect::Quit => return Ok(true),
            }
        }
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use super::*;

    #[test]
    fn the_asker_is_named_by_the_reply_not_by_the_list() {
        let texts = crate::messages::Messages::for_language("en");
        let item = serde_json::json!({"from": "elif", "status": "answered"});
        let said = super::decision_said(&texts, &item);
        assert_eq!(said.as_deref(), Some("Sent to @elif."));
    }

    #[test]
    fn a_service_too_old_for_a_request_is_named_as_the_reason() {
        let texts = Messages::for_language("en");
        let code = "invalid_request".to_owned();
        let said = refusal(&Response::Error { code }, &texts).unwrap();
        assert!(said.contains("weavr daemon stop"), "{said}");
        assert_eq!(refusal(&Response::Saved, &texts), None);
    }

    #[test]
    fn a_typed_folder_may_be_quoted_relative_or_under_home() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().join("bir iki");
        std::fs::create_dir_all(base.join("alt")).unwrap();
        let typed = |text: &str| typed_folder(text, &base, Some(dir.path()));
        assert_eq!(typed("alt"), Some(base.join("alt")));
        assert_eq!(typed("~/bir iki"), Some(base.clone()));
        assert_eq!(
            typed(&format!(" \"{}\" ", base.display())),
            Some(base.clone())
        );
        assert_eq!(typed("yok"), None);
        assert_eq!(typed(" "), None);
    }
}
