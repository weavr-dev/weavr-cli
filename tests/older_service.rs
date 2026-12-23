//! An update leaves the running service, and its sessions, alone: this `weavr` against a service
//! of the released build d8def75, played by a small program part that answers as that one did.
#![cfg(windows)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "support/screen.rs"]
mod screen;
mod support;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use support::*;
use tokio::net::windows::named_pipe::ServerOptions;
use weavr_client::{PROTOCOL, StatePaths, read_control, send_control};

/// What that service said to `request`; `None` for one it could not read.
fn answer(request: &Value) -> Option<Value> {
    let session = || {
        json!({
            "id": "ses_0a1b2c3d", "alias": "api", "workspace": "C:\\shop-api",
            "state": "running", "started_at_ms": 0, "exit_code": null,
        })
    };
    Some(match request["type"].as_str()? {
        "Hello" => json!({"type": "Welcome", "daemon_version": "0.1.0+d8def75", "lost": []}),
        "ListSessions" => json!({"type": "Sessions", "sessions": [session()]}),
        "Resolve" | "Rename" => json!({"type": "Session", "session": session()}),
        "Terminate" => json!({"type": "Session", "session": session()}),
        "ListWorkspaces" => json!({"type": "Workspaces", "workspaces": []}),
        "LinkStatus" => json!({"type": "Link", "state": {"state": "local"}}),
        "AgentStages" | "OpenQuestions" | "Inbox" | "Conversations" => {
            json!({"type": "Json", "value": []})
        }
        "PersonCheck" | "MayAsk" | "Revoke" | "Grant" => json!({"type": "Json", "value": null}),
        _ => return None,
    })
}

/// Plays the service in `home`; gives what it was asked.
fn older_service(home: &TestHome) -> Arc<Mutex<Vec<String>>> {
    let paths = StatePaths::at(home.path());
    paths.ensure_root().unwrap();
    let lock = std::fs::File::create(&paths.lock).unwrap();
    lock.try_lock().unwrap();
    let lock = Arc::new(Mutex::new(Some(lock)));
    let name = home.path().file_name().unwrap().to_string_lossy();
    let endpoint = format!(r"\\.\pipe\weavr-older-{name}");
    let mut next = ServerOptions::new().create(&endpoint).unwrap();
    let daemon = json!({
        "endpoint": endpoint, "cookie": "synthetic", "pid": std::process::id(),
        "daemon_version": "0.1.0+d8def75", "protocol": PROTOCOL, "instance": "older",
    });
    std::fs::write(&paths.daemon_file, daemon.to_string()).unwrap();
    let asked = Arc::new(Mutex::new(Vec::new()));
    let heard = Arc::clone(&asked);
    tokio::spawn(async move {
        while next.connect().await.is_ok() {
            let another = ServerOptions::new().create(&endpoint).unwrap();
            let mut stream = std::mem::replace(&mut next, another);
            let (heard, lock) = (Arc::clone(&heard), Arc::clone(&lock));
            tokio::spawn(async move {
                while let Ok(request) = read_control::<_, Value>(&mut stream).await {
                    let kind = request["type"].as_str().unwrap_or_default().to_owned();
                    if kind == "Shutdown" {
                        let _ = send_control(&mut stream, &json!({"type": "Stopped"})).await;
                        // A free lock means that the service is gone.
                        lock.lock().unwrap().take();
                        return;
                    }
                    heard.lock().unwrap().push(kind);
                    let unread = || json!({"type": "Error", "code": "invalid_request"});
                    let reply = answer(&request).unwrap_or_else(unread);
                    if send_control(&mut stream, &reply).await.is_err() {
                        return;
                    }
                }
            });
        }
    });
    asked
}

fn with_account(home: &TestHome) {
    std::fs::write(home.path().join("credential.test"), "synthetic").unwrap();
    let account = json!({
        "server": "http://127.0.0.1:9", "account_id": "acc_1", "login": "elif",
        "device_id": "dev_1", "device_name": "Masaustu", "team": null,
    });
    std::fs::write(home.path().join("account.json"), account.to_string()).unwrap();
}

/// Runs `weavr` while this test plays the service.
async fn run(home: &Arc<TestHome>, args: &[&str]) -> std::process::Output {
    let home = Arc::clone(home);
    let args: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
    let run = move || {
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        home.weavr(&args)
    };
    tokio::task::spawn_blocking(run).await.unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn what_the_older_service_knows_goes_on_working() {
    let home = Arc::new(TestHome::new());
    older_service(&home);
    for (args, expected) in [
        (&["sessions"][..], "api"),
        (&["session", "rename", "api", "web"], ""),
        (&["session", "terminate", "api", "--yes"], ""),
        (&["workspace", "list"], ""),
        (&["inbox"], ""),
        (&["status"], ""),
    ] {
        let out = run(&home, args).await;
        let said = text(&out.stderr);
        assert!(out.status.success(), "{args:?}: {said}");
        assert!(text(&out.stdout).contains(expected), "{args:?}");
        assert!(!said.contains("older"), "{args:?}: {said}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn what_it_does_not_know_names_the_older_service() {
    let home = Arc::new(TestHome::new());
    with_account(&home);
    older_service(&home);
    for args in [
        &["agents"][..],
        &["ask", "api", "Hangi port?"],
        &["teams"],
        &["devices"],
        &["team", "create", "Site"],
        &["logout"],
        &["update"],
    ] {
        let out = run(&home, args).await;
        let said = text(&out.stderr);
        assert!(!out.status.success(), "{args:?}: {said}");
        assert!(said.contains("weavr daemon stop"), "{args:?}: {said}");
    }
    assert!(home.path().join("account.json").exists());
}

/// Taking access away works whatever runs: the grant is found in this computer's own copy.
#[tokio::test(flavor = "multi_thread")]
async fn a_share_is_ended_through_the_older_service() {
    let home = Arc::new(TestHome::new());
    with_account(&home);
    let held = json!([{
        "id": "grt_1", "grantee": "deniz",
        "scope": {"kind": "session", "id": "ses_0a1b2c3d"}, "session_id": "ses_0a1b2c3d",
        "session_alias": "api", "capabilities": ["discover"], "approval_mode": "manual",
        "unlimited": true, "expires_at": null,
    }]);
    std::fs::write(home.path().join("grants.json"), held.to_string()).unwrap();
    let asked = older_service(&home);
    let out = run(&home, &["revoke", "@deniz", "api"]).await;
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(asked.lock().unwrap().contains(&"Revoke".to_owned()));
}

/// Told on a terminal, where a person reads it: that the service is older, not merely another
/// build of the same.
#[tokio::test(flavor = "multi_thread")]
async fn only_a_service_that_lacks_something_is_pointed_out() {
    const NOTICE: &str = "Weavr was updated";
    let sees_notice = |home: &Arc<TestHome>| {
        let home = Arc::clone(home);
        tokio::task::spawn_blocking(move || {
            let view = screen::run_in_terminal(&home, home.path(), &["sessions"], &[]);
            let ended = view.wait_exit(Duration::from_secs(30)).is_some();
            assert!(ended, "{}", view.screen_text());
            view.screen_text().replace('\n', " ").contains(NOTICE)
        })
    };
    let home = Arc::new(TestHome::new());
    older_service(&home);
    assert!(sees_notice(&home).await.unwrap());

    let home = Arc::new(TestHome::new());
    assert!(run(&home, &["sessions"]).await.status.success());
    assert!(!sees_notice(&home).await.unwrap());
}
