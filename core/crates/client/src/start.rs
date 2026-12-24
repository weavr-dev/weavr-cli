//! Connecting surfaces to the local service, starting it on first use (§3.1 item 1).

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use weavr_types::{ANSWERING_ENV, SERVICE_MARKER_ENV};

use crate::connection::{ConnectError, Connection, connect};
use crate::messages::UpdateView;
use crate::paths::StatePaths;

/// How long a command waits for a freshly started service; one that fails ends the wait at once.
/// Windows checks a program it has not seen before, as after an update, and on a computer that
/// is busy building something this takes many times longer than the 1.5 s it takes at rest.
const START_TIMEOUT: Duration = Duration::from_secs(45);
const RETRY_EVERY: Duration = Duration::from_millis(50);

/// Connects to the local service; if none runs, starts one in the background, without a window,
/// and connects. `program` is the path of the running program: `weavr-core` is looked for next
/// to it, then where the environment variable `WEAVR_CORE` says.
pub async fn connect_or_start(
    paths: &StatePaths,
    program: &Path,
) -> Result<Connection, ConnectError> {
    match connect(paths).await {
        Err(ConnectError::NotRunning) => {}
        other => return other,
    }
    // Set on every service this function starts: such a process never starts a service itself, so
    // a mistake that makes it run client code again cannot grow into a chain of processes.
    // Sessions do not inherit it.
    if std::env::var_os(SERVICE_MARKER_ENV).is_some() {
        return Err(ConnectError::NotRunning);
    }
    let core = service_program(program, std::env::var_os(CORE_ENV))?;
    paths.ensure_root().map_err(ConnectError::Io)?;
    let mut service = spawn_daemon(&core, paths).map_err(ConnectError::Io)?;
    let started = Instant::now();
    loop {
        match connect(paths).await {
            // One that left because another won the start ends well; one that failed does not.
            Err(ConnectError::NotRunning)
                if started.elapsed() < START_TIMEOUT && !has_failed(&mut service) =>
            {
                tokio::time::sleep(RETRY_EVERY).await
            }
            other => return other,
        }
    }
}

fn has_failed(service: &mut Child) -> bool {
    matches!(service.try_wait(), Ok(Some(status)) if !status.success())
}

/// The service's program.
const CORE: &str = "weavr-core";

/// Names the service's program when it is not next to the running one (tests, development).
const CORE_ENV: &str = "WEAVR_CORE";

/// Tells the service's program to end with the process that started it.
pub const WITH_PARENT: &str = "--with-parent";

/// Tells the service's program to install a newer version, print an [`UpdateView`] and end.
pub const UPDATE_ALONE: &str = "--update";

/// Installs a newer version without a running service: a release whose service does not start
/// is then not the last one this computer gets. `None`: the program cannot do it.
pub fn update_alone(paths: &StatePaths, program: &Path) -> Option<UpdateView> {
    let core = service_program(program, std::env::var_os(CORE_ENV)).ok()?;
    let asked = Command::new(core)
        .arg(UPDATE_ALONE)
        .env("WEAVR_HOME", &paths.root)
        .stdin(Stdio::null())
        .output();
    serde_json::from_slice(&asked.ok()?.stdout).ok()
}

/// The program that holds the service: next to the running program, also when that was started
/// through a link, and otherwise where `WEAVR_CORE` says.
fn service_program(program: &Path, named: Option<OsString>) -> Result<PathBuf, ConnectError> {
    let beside = |program: PathBuf| {
        program.with_file_name(format!("{CORE}{}", std::env::consts::EXE_SUFFIX))
    };
    let linked = std::fs::canonicalize(program).ok().map(beside);
    [
        Some(beside(program.to_path_buf())),
        linked,
        named.map(PathBuf::from),
    ]
    .into_iter()
    .flatten()
    .find(|p| p.is_file())
    .ok_or(ConnectError::ServiceMissing)
}

/// The build of the service that [`connect_or_start`] would start: the one on disk, which after
/// an update is not the one that runs. `None`: there is none, or it does not say. This starts
/// the program for a moment, so it is asked only when it matters.
pub fn installed_service(program: &Path) -> Option<String> {
    let core = service_program(program, std::env::var_os(CORE_ENV)).ok()?;
    let asked = Command::new(core)
        .arg("--version")
        .stdin(Stdio::null())
        .output();
    let said = String::from_utf8(asked.ok()?.stdout).ok()?;
    let build = said.trim().strip_prefix(CORE)?.trim();
    (!build.is_empty()).then(|| build.to_owned())
}

/// Runs the service in the foreground (`weavr daemon run`): returns when it ends, and it ends
/// with this process. `program` as for [`connect_or_start`]. `false`: the service failed, and
/// its log says why.
pub fn run_service(paths: &StatePaths, program: &Path) -> Result<bool, ConnectError> {
    let core = service_program(program, std::env::var_os(CORE_ENV))?;
    let mut command = Command::new(core);
    full_path(&mut command);
    let mut child = command
        .arg(WITH_PARENT)
        .env("WEAVR_HOME", &paths.root)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    // Held open for as long as this process lives; waiting would close it.
    let _held = child.stdin.take();
    Ok(child.wait()?.success())
}

fn daemon_command(program: &Path, paths: &StatePaths) -> Command {
    let mut command = Command::new(program);
    command
        // Not the caller's folder: the service must not keep it in use.
        .current_dir(&paths.root)
        // The service must serve exactly the directory this client connects to.
        .env("WEAVR_HOME", &paths.root)
        .env(SERVICE_MARKER_ENV, &paths.root)
        // The service outlives the run that happened to start it.
        .env_remove(ANSWERING_ENV)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    full_path(&mut command);
    command
}

/// An app that was started from its icon has a short `PATH`, and every terminal would get it from
/// the service.
fn full_path(command: &mut Command) {
    #[cfg(unix)]
    command.env("PATH", crate::search_path());
    #[cfg(not(unix))]
    let _ = command;
}

#[cfg(windows)]
fn spawn_daemon(program: &Path, paths: &StatePaths) -> std::io::Result<Child> {
    use std::os::windows::process::CommandExt;
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
    let base = DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP;
    // Otherwise the service would hold this command's output pipe open (ADR-0008).
    crate::platform::stop_std_handle_inheritance();
    // Leaving the terminal's job keeps sessions alive when the terminal window closes;
    // some jobs forbid it, so try again without.
    match daemon_command(program, paths)
        .creation_flags(base | CREATE_BREAKAWAY_FROM_JOB)
        .spawn()
    {
        Ok(service) => Ok(service),
        Err(_) => daemon_command(program, paths).creation_flags(base).spawn(),
    }
}

#[cfg(unix)]
fn spawn_daemon(program: &Path, paths: &StatePaths) -> std::io::Result<Child> {
    use std::os::unix::process::CommandExt;
    daemon_command(program, paths).process_group(0).spawn()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn the_service_is_looked_for_beside_the_program_first() {
        let dir = tempfile::tempdir().unwrap();
        let name = format!("{CORE}{}", std::env::consts::EXE_SUFFIX);
        let app = dir.path().join("another-surface");
        let missing = service_program(&app, Some(dir.path().join("gone").into()));
        assert!(matches!(missing, Err(ConnectError::ServiceMissing)));

        let elsewhere = dir.path().join("build");
        std::fs::create_dir(&elsewhere).unwrap();
        let named = elsewhere.join(&name);
        std::fs::write(&named, "").unwrap();
        let found = service_program(&app, Some(named.clone().into())).unwrap();
        assert_eq!(found, named);

        let beside = dir.path().join(&name);
        std::fs::write(&beside, "").unwrap();
        assert_eq!(service_program(&app, Some(named.into())).unwrap(), beside);
    }

    /// A package manager may put only a link to `weavr` on the `PATH`.
    #[cfg(unix)]
    #[test]
    fn a_link_to_the_program_leads_to_the_service_beside_it() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().canonicalize().unwrap().join("opt");
        std::fs::create_dir(&real).unwrap();
        std::fs::write(real.join("weavr"), "").unwrap();
        std::fs::write(real.join(CORE), "").unwrap();
        let link = dir.path().join("weavr");
        std::os::unix::fs::symlink(real.join("weavr"), &link).unwrap();
        assert_eq!(service_program(&link, None).unwrap(), real.join(CORE));
    }
}
