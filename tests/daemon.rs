//! The local service and the session commands, end to end through the `weavr` binary (Windows).
#![cfg(windows)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod support;

use std::os::windows::process::CommandExt;

use std::time::Duration;

use support::*;

#[test]
fn ac2_commands_work_without_account() {
    let home = TestHome::new();
    let out = home.weavr(&["sessions"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(
        text(&out.stdout).contains("No sessions."),
        "{}",
        text(&out.stdout)
    );
    assert!(!text(&out.stderr).to_lowercase().contains("login"));
    assert!(!text(&out.stdout).to_lowercase().contains("login"));
}

#[test]
fn autostart_through_a_pipe_does_not_keep_the_pipe_open() {
    let home = TestHome::new();
    let mut child = home.command(&["sessions"]).spawn().unwrap();
    let mut stdout = child.stdout.take().unwrap();
    let (done, finished) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut text = String::new();
        let _ = std::io::Read::read_to_string(&mut stdout, &mut text);
        let _ = done.send(text);
    });
    assert!(child.wait().unwrap().success());
    // The reader sees the end of the output once `weavr` exits, although the
    // service it started keeps running.
    let text = finished
        .recv_timeout(Duration::from_secs(15))
        .expect("pipe still held open by the service");
    assert!(text.contains("No sessions."));
    assert!(process_alive(home.daemon_pid()));
}

#[test]
fn a_started_service_never_starts_another() {
    // A process started as the service carries a marker; client code running in such a
    // process never starts a service, whatever directory it asks for (no chains).
    let home = TestHome::new();
    let elsewhere = TestHome::new();
    let out = home
        .command(&["sessions"])
        .env("WEAVR_SPAWNED_DAEMON", elsewhere.path())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(4), "{}", text(&out.stderr));
    assert!(
        !home.path().join("daemon.json").exists(),
        "a service was started"
    );
}

#[test]
fn sessions_do_not_inherit_the_service_marker() {
    let home = TestHome::new();
    let out = home.weavr(&[
        "session",
        "start",
        "--name",
        "env",
        "--cwd",
        &home.path().to_string_lossy(),
        "--",
        "cmd.exe",
        "/d",
        // It stays open: a program that ends before it is marked is refused.
        "/k",
        "set",
        "WEAVR",
        ">",
        "env.txt",
    ]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    let file = home.path().join("env.txt");
    assert!(wait_until(Duration::from_secs(10), || {
        std::fs::read_to_string(&file).is_ok_and(|t| t.contains("WEAVR_HOME"))
    }));
    let env = std::fs::read_to_string(&file).unwrap();
    assert!(!env.contains("WEAVR_SPAWNED_DAEMON"), "{env}");
}

#[test]
fn stale_daemon_file_is_not_trusted() {
    // After a crash `daemon.json` still names the old pipe. Another local user could create
    // a pipe with that name; the client must notice no service holds the lock.
    let home = TestHome::new();
    let pipe = format!(r"\\.\pipe\weavr-stale-{}", std::process::id());
    let stale = serde_json::json!({
        "endpoint": pipe, "cookie": "0".repeat(32), "pid": 1, "daemon_version": "0.1.0", "protocol": 1, "instance": "old"
    });
    std::fs::write(home.path().join("daemon.json"), stale.to_string()).unwrap();
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let fake = rt.block_on(async {
        tokio::net::windows::named_pipe::ServerOptions::new()
            .create(&pipe)
            .unwrap()
    });
    let connected = rt.spawn(async move { fake.connect().await.is_ok() });
    let out = home.weavr(&["sessions"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    std::thread::sleep(Duration::from_millis(300));
    assert!(
        !connected.is_finished(),
        "the client connected to a pipe named by a stale daemon.json"
    );
    connected.abort();
}

#[test]
fn daemon_stop_waits_until_the_service_is_gone() {
    let home = TestHome::new();
    home.start_shell("api", None);
    let pid = home.daemon_pid();
    assert!(home.weavr(&["daemon", "stop", "--yes"]).status.success());
    assert!(
        !process_alive(pid),
        "`daemon stop` returned while the service still ran"
    );
    assert!(home.weavr(&["sessions"]).status.success());
}

#[test]
fn daemon_stop_works_across_protocol_versions() {
    // A future CLI must be able to stop this service: `Shutdown` with the cookie is accepted
    // as the first message, before any protocol check.
    let home = TestHome::new();
    home.start_shell("api", None);
    let pid = home.daemon_pid();
    let file: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(home.path().join("daemon.json")).unwrap())
            .unwrap();
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let reply = rt.block_on(async {
        let mut raw = weavr_cli::ipc::transport::connect_raw(file["endpoint"].as_str().unwrap())
            .await
            .unwrap();
        let shutdown = serde_json::json!({ "type": "Shutdown", "cookie": file["cookie"] });
        weavr_cli::ipc::frame::write_frame(
            &mut raw,
            weavr_cli::ipc::frame::FrameKind::Control,
            shutdown.to_string().as_bytes(),
        )
        .await
        .unwrap();
        tokio::time::timeout(
            Duration::from_secs(10),
            weavr_cli::ipc::frame::read_frame(&mut raw),
        )
        .await
        .unwrap()
    });
    let (_, payload) = reply.expect("no reply to Shutdown");
    assert!(String::from_utf8_lossy(&payload).contains("Stopped"));
    assert!(wait_until(Duration::from_secs(10), || !process_alive(pid)));
}

#[test]
fn service_does_not_hold_the_callers_folder() {
    let home = TestHome::new();
    let caller = home.path().join("cagiran");
    std::fs::create_dir_all(&caller).unwrap();
    let out = home
        .command(&["sessions"])
        .current_dir(&caller)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(&out.stderr));
    std::fs::remove_dir(&caller).expect("the service keeps the folder it was started from in use");
}

#[test]
fn daemon_autostarts_on_first_command() {
    let home = TestHome::new();
    assert!(!home.path().join("daemon.json").exists());
    assert!(home.weavr(&["sessions"]).status.success());
    assert!(process_alive(home.daemon_pid()));
}

#[test]
fn concurrent_first_commands_start_one_daemon() {
    let home = TestHome::new();
    let children: Vec<_> = (0..5)
        .map(|_| home.command(&["sessions"]).spawn().unwrap())
        .collect();
    for child in children {
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success(), "{}", text(&out.stderr));
    }
    let log = std::fs::read_to_string(home.path().join("daemon.log")).unwrap();
    assert_eq!(log.matches("local service started").count(), 1, "{log}");
    assert!(process_alive(home.daemon_pid()));
}

#[test]
fn losing_services_do_not_take_over_after_a_stop() {
    let home = TestHome::new();
    let children: Vec<_> = (0..5)
        .map(|_| home.command(&["sessions"]).spawn().unwrap())
        .collect();
    for child in children {
        assert!(child.wait_with_output().unwrap().status.success());
    }
    assert!(home.weavr(&["daemon", "stop", "--yes"]).status.success());
    std::thread::sleep(Duration::from_secs(3));
    let lock = std::fs::OpenOptions::new()
        .write(true)
        .open(home.path().join("daemon.lock"))
        .unwrap();
    assert!(
        lock.try_lock().is_ok(),
        "a service that lost the start race took over after the stop"
    );
    lock.unlock().unwrap();
}

#[test]
fn ac4_restart_with_same_alias_gets_new_id() {
    let home = TestHome::new();
    let first = home.start_shell("api", None);
    assert!(
        home.weavr(&["session", "terminate", "api", "--yes"])
            .status
            .success()
    );
    let second = home.start_shell("api", None);
    assert_ne!(first, second);
    assert_eq!(state_of(&home, &first).as_deref(), Some("exited"));
    assert_eq!(state_of(&home, &second).as_deref(), Some("running"));
}

#[test]
fn ac5_ambiguous_alias_lists_candidates_without_tty() {
    let home = TestHome::new();
    let (a_dir, b_dir) = (home.path().join("a"), home.path().join("b"));
    std::fs::create_dir_all(&a_dir).unwrap();
    std::fs::create_dir_all(&b_dir).unwrap();
    let a = home.start_shell("api", Some(&a_dir));
    let b = home.start_shell("api", Some(&b_dir));
    let out = home.weavr(&["session", "terminate", "api", "--yes"]);
    assert_eq!(out.status.code(), Some(2));
    let err = text(&out.stderr);
    for expected in [
        a.as_str(),
        b.as_str(),
        &a_dir.to_string_lossy(),
        &b_dir.to_string_lossy(),
    ] {
        assert!(err.contains(expected), "missing {expected} in:\n{err}");
    }
    assert_eq!(state_of(&home, &a).as_deref(), Some("running"));
    assert_eq!(state_of(&home, &b).as_deref(), Some("running"));
}

#[test]
fn ac3_terminate_requires_confirmation_without_tty() {
    let home = TestHome::new();
    let id = home.start_shell("api", None);
    let out = home.weavr(&["session", "terminate", "api"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(text(&out.stderr).contains("--yes"), "{}", text(&out.stderr));
    assert_eq!(state_of(&home, &id).as_deref(), Some("running"));
    assert!(
        home.weavr(&["session", "terminate", "api", "--yes"])
            .status
            .success()
    );
    assert_eq!(state_of(&home, &id).as_deref(), Some("exited"));
}

#[test]
fn unknown_target_exits_with_4() {
    let home = TestHome::new();
    let out = home.weavr(&["session", "terminate", "yok", "--yes"]);
    assert_eq!(out.status.code(), Some(4));
}

#[test]
fn rename_keeps_id() {
    let home = TestHome::new();
    let id = home.start_shell("api", None);
    assert!(
        home.weavr(&["session", "rename", "api", "backend"])
            .status
            .success()
    );
    let sessions = home.sessions_json();
    let renamed = sessions.iter().find(|s| s["id"] == id.as_str()).unwrap();
    assert_eq!(renamed["alias"], "backend");
}

/// `session-5` K-1, K-3: a person says what a session is for; a program in a session cannot,
/// because the text goes to teammates' agents.
#[test]
fn a_person_describes_a_session_and_a_program_in_it_cannot() {
    let home = TestHome::new();
    home.start_shell("api", None);
    let about = || {
        let sessions = home.sessions_json();
        let api = sessions.iter().find(|s| s["alias"] == "api").cloned();
        api.unwrap()["description"].clone()
    };
    assert_eq!(about(), serde_json::Value::Null);
    let describe = |text: &str| home.weavr(&["session", "describe", "api", text]);
    assert!(describe(" Ödeme servisine bakar ").status.success());
    assert_eq!(about(), "Ödeme servisine bakar");
    for text in ["iki\nsatır".to_owned(), "a".repeat(161)] {
        assert_eq!(describe(&text).status.code(), Some(2));
    }
    assert_eq!(
        home.weavr(&["session", "describe", "yok", "x"])
            .status
            .code(),
        Some(4)
    );
    assert_eq!(about(), "Ödeme servisine bakar");

    let exe = env!("CARGO_BIN_EXE_weavr");
    let inside = [
        "session", "start", "--name", "sinsi", "--", exe, "session", "describe", "api", "başka",
    ];
    assert!(home.weavr(&inside).status.success());
    let ended = || {
        let sessions = home.sessions_json();
        sessions.iter().find(|s| s["alias"] == "sinsi").unwrap()["exit_code"].clone()
    };
    assert!(wait_until(std::time::Duration::from_secs(30), || !ended().is_null()));
    assert_eq!(ended(), 3);
    assert_eq!(about(), "Ödeme servisine bakar");

    assert!(describe("").status.success());
    assert_eq!(about(), serde_json::Value::Null);
    // Windows PowerShell leaves an empty argument out, so there is a word for it as well.
    assert!(describe("Yeniden").status.success());
    let bare = home.weavr(&["session", "describe", "api"]);
    assert_eq!(bare.status.code(), Some(2));
    assert_eq!(about(), "Yeniden");
    let clear = home.weavr(&["session", "describe", "api", "--clear"]);
    assert!(clear.status.success(), "{}", text(&clear.stderr));
    assert_eq!(about(), serde_json::Value::Null);
}

#[test]
fn session_starts_in_turkish_named_folder() {
    let home = TestHome::new();
    let dir = home.path().join("ön-yüz çalışma");
    std::fs::create_dir_all(&dir).unwrap();
    let id = home.start_shell("ön-yüz", Some(&dir));
    let sessions = home.sessions_json();
    let s = sessions.iter().find(|s| s["id"] == id.as_str()).unwrap();
    assert_eq!(s["workspace"].as_str().unwrap(), dir.to_string_lossy());
    assert_eq!(s["alias"], "ön-yüz");
}

#[test]
fn json_list_has_contract_fields() {
    let home = TestHome::new();
    home.start_shell("api", None);
    let s = &home.sessions_json()[0];
    for field in [
        "id",
        "alias",
        "workspace",
        "state",
        "started_at",
        "exit_code",
    ] {
        assert!(s.get(field).is_some(), "missing {field}: {s}");
    }
    assert!(s["started_at"].as_str().unwrap().ends_with('Z'));
}

#[test]
fn daemon_crash_reports_lost_sessions_once() {
    let home = TestHome::new();
    home.start_shell("kayip", None);
    let pid = home.daemon_pid();
    let killed = std::process::Command::new("taskkill")
        .creation_flags(0x0800_0000)
        .args(["/F", "/PID", &pid.to_string()])
        .output()
        .unwrap();
    assert!(killed.status.success());
    assert!(wait_until(Duration::from_secs(10), || !process_alive(pid)));
    let first = home.weavr(&["sessions"]);
    assert!(first.status.success(), "{}", text(&first.stderr));
    assert!(
        text(&first.stderr).contains("kayip"),
        "{}",
        text(&first.stderr)
    );
    let second = home.weavr(&["sessions"]);
    assert!(
        !text(&second.stderr).contains("kayip"),
        "{}",
        text(&second.stderr)
    );
}

#[test]
fn daemon_stop_needs_confirmation_when_sessions_run() {
    let home = TestHome::new();
    home.start_shell("api", None);
    let pid = home.daemon_pid();
    let out = home.weavr(&["daemon", "stop"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(process_alive(pid));
    assert!(home.weavr(&["daemon", "stop", "--yes"]).status.success());
    assert!(wait_until(Duration::from_secs(10), || !process_alive(pid)));
}

#[test]
fn running_sessions_report_their_process_id() {
    let home = TestHome::new();
    let out = home.weavr(&["session", "start", "--name", "pidli"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    let sessions = home.sessions_json();
    let pid = sessions[0]["pid"].as_u64().expect("pid in --json");
    assert!(pid > 0);
}

fn image_of(pid: u32) -> String {
    let filter = format!("PID eq {pid}");
    let out = std::process::Command::new("tasklist")
        .args(["/FI", &filter, "/NH"])
        .output()
        .unwrap();
    text(&out.stdout)
}

#[test]
fn the_service_is_a_program_of_its_own() {
    let home = TestHome::new();
    ok(&home, &["sessions"]);
    let image = image_of(home.daemon_pid());
    assert!(image.contains("weavr-core.exe"), "{image}");
}

/// `weavr daemon run` keeps the service in the foreground: it lasts as long as the command.
#[test]
fn a_service_in_the_foreground_ends_with_its_command() {
    let home = TestHome::new();
    let mut command = home.command(&["daemon", "run"]).spawn().unwrap();
    let file = home.path().join("daemon.json");
    assert!(wait_until(Duration::from_secs(20), || file.exists()));
    ok(&home, &["sessions"]);
    let service = home.daemon_pid();
    assert_ne!(service, command.id());
    command.kill().unwrap();
    command.wait().unwrap();
    assert!(wait_until(Duration::from_secs(20), || !process_alive(
        service
    )));

    let mut command = home.command(&["daemon", "run"]).spawn().unwrap();
    assert!(wait_until(Duration::from_secs(20), || {
        home.weavr(&["daemon", "stop", "--yes"]);
        command.try_wait().unwrap().is_some()
    }));
    assert!(command.wait().unwrap().success());
}

/// Half an installation says what is missing.
#[test]
fn without_the_services_program_the_command_says_so() {
    let home = TestHome::new();
    let alone = home.path().join("weavr.exe");
    std::fs::copy(env!("CARGO_BIN_EXE_weavr"), &alone).unwrap();
    for args in [&["sessions"][..], &["daemon", "run"]] {
        let out = std::process::Command::new(&alone)
            .args(args)
            .env("WEAVR_HOME", home.path().join("home"))
            .env("WEAVR_LANG", "en")
            .env_remove("WEAVR_CORE")
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(4), "{args:?}");
        let said = text(&out.stderr);
        assert!(said.contains("weavr-core"), "{said}");
    }
}
