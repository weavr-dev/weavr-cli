//! Workspaces over local IPC and `weavr workspace list` (AC-8; Windows).
#![cfg(windows)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod support;

use std::os::windows::process::CommandExt;

use std::time::Duration;

use support::*;
use weavr_cli::ipc::{Connection, Request, Response};
use weavr_cli::paths::StatePaths;
use weavr_types::{Layout, PaneNode, SplitDir};

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap()
}

async fn connect(home: &TestHome) -> Connection {
    weavr_cli::client::connect_or_start(
        &StatePaths::at(home.path()),
        std::path::Path::new(env!("CARGO_BIN_EXE_weavr")),
    )
    .await
    .unwrap()
}

async fn open(conn: &mut Connection, path: &std::path::Path) -> (Layout, Vec<String>) {
    match conn
        .call(Request::OpenWorkspace {
            path: path.to_path_buf(),
            cols: 80,
            rows: 24,
            empty: false,
            ended: false,
            go_on: None,
        })
        .await
        .unwrap()
    {
        Response::Workspace {
            layout, sessions, ..
        } => (*layout, sessions.into_iter().map(|s| s.id).collect()),
        other => panic!("{other:?}"),
    }
}

fn pane_sessions(layout: &Layout) -> Vec<Option<String>> {
    fn walk(node: &PaneNode, out: &mut Vec<Option<String>>) {
        match node {
            PaneNode::Leaf { session, .. } => out.push(session.as_ref().map(|s| s.to_string())),
            PaneNode::Split { first, second, .. } => {
                walk(first, out);
                walk(second, out);
            }
        }
    }
    let mut out = Vec::new();
    layout.tabs.iter().for_each(|t| walk(&t.root, &mut out));
    out
}

#[test]
fn ac8_layout_restored_after_daemon_restart_with_empty_panes() {
    let home = TestHome::new();
    let work = home.path().join("proje");
    std::fs::create_dir_all(&work).unwrap();
    let rt = runtime();
    rt.block_on(async {
        let mut conn = connect(&home).await;
        let (mut layout, sessions) = open(&mut conn, &work).await;
        assert_eq!(sessions.len(), 1);
        let focus = layout.active().unwrap().focus;
        let second = layout.split(focus, SplitDir::Stacked).unwrap();
        let other = match conn
            .call(Request::StartSession {
                alias: Some("ikinci".into()),
                program: None,
                args: Vec::new(),
                cwd: work.clone(),
                cols: 80,
                rows: 24,
            })
            .await
            .unwrap()
        {
            Response::Session { session } => session.id,
            other => panic!("{other:?}"),
        };
        layout.assign(second, weavr_types::SessionId::parse(&other).unwrap());
        assert_eq!(
            conn.call(Request::SaveLayout {
                path: work.clone(),
                layout,
                revision: None,
            })
            .await
            .unwrap(),
            Response::Saved
        );
    });

    let pid = home.daemon_pid();
    assert!(
        std::process::Command::new("taskkill")
            .creation_flags(0x0800_0000)
            .args(["/F", "/PID", &pid.to_string()])
            .output()
            .unwrap()
            .status
            .success()
    );
    assert!(wait_until(Duration::from_secs(10), || !process_alive(pid)));

    rt.block_on(async {
        let mut conn = connect(&home).await;
        assert_eq!(conn.lost.len(), 2);
        let (restored, sessions) = open(&mut conn, &work).await;
        assert_eq!(pane_sessions(&restored), vec![None, None]);
        assert!(sessions.is_empty());
    });
    assert!(
        home.sessions_json().is_empty(),
        "restoring must not start processes (D-5)"
    );
}

#[test]
fn a_new_folder_can_be_opened_without_a_shell() {
    let home = TestHome::new();
    let work = home.path().join("shop-api");
    std::fs::create_dir_all(&work).unwrap();
    runtime().block_on(async {
        let mut conn = connect(&home).await;
        let open = |path: &std::path::Path, empty| Request::OpenWorkspace {
            path: path.to_path_buf(),
            cols: 80,
            rows: 24,
            empty,
            ended: false,
            go_on: None,
        };
        // Once it is stored, the choice of the first time does not come up again.
        for empty in [true, false] {
            let reply = conn.call(open(&work, empty)).await.unwrap();
            let Response::Workspace {
                layout, sessions, ..
            } = reply
            else {
                panic!("{reply:?}")
            };
            assert_eq!(pane_sessions(&layout), [None]);
            assert!(sessions.is_empty());
        }
        let gone = conn.call(open(&home.path().join("yok"), true)).await;
        let missing = Response::Error {
            code: "folder_missing".into(),
        };
        assert_eq!(gone.unwrap(), missing);
    });
    assert!(home.sessions_json().is_empty());
}

/// Two surfaces show the same workspace: neither writes over what it has not seen.
#[test]
fn a_layout_that_is_out_of_date_is_refused() {
    let home = TestHome::new();
    let work = home.path().join("shop-api");
    std::fs::create_dir_all(&work).unwrap();
    runtime().block_on(async {
        let mut conn = connect(&home).await;
        let save = |layout: &Layout, revision| Request::SaveLayout {
            path: work.clone(),
            layout: layout.clone(),
            revision,
        };
        let (first, seen) = open_empty(&mut conn, &work).await;
        // Opening it again changes nothing.
        assert_eq!(open_empty(&mut conn, &work).await, (first.clone(), seen));

        let mut mine = first.clone();
        mine.title = Some("Panel".into());
        let reply = conn.call(save(&mine, Some(seen))).await.unwrap();
        let Response::LayoutSaved { revision } = reply else {
            panic!("{reply:?}")
        };
        assert_ne!(revision, seen);

        let changed = Response::Error {
            code: "layout_changed".into(),
        };
        let theirs = conn.call(save(&first, Some(seen))).await.unwrap();
        assert_eq!(theirs, changed);
        assert_eq!(open_empty(&mut conn, &work).await, (mine.clone(), revision));

        // What is saved again as it is stays at its revision.
        let again = conn.call(save(&mine, Some(revision))).await.unwrap();
        assert_eq!(again, Response::LayoutSaved { revision });

        // A name given elsewhere is a change too.
        let rename = Request::RenameWorkspace {
            path: work.clone(),
            title: "Odeme".into(),
        };
        assert_eq!(conn.call(rename).await.unwrap(), Response::Saved);
        let late = conn.call(save(&mine, Some(revision))).await.unwrap();
        assert_eq!(late, changed);

        // A surface that names no revision saves as before: the last one wins.
        let old = conn.call(save(&first, None)).await.unwrap();
        assert_eq!(old, Response::Saved);
        assert_eq!(open_empty(&mut conn, &work).await, (first.clone(), seen));

        // Taken off the list meanwhile: saving does not bring it back.
        let forget = Request::ForgetWorkspace { path: work.clone() };
        assert_eq!(conn.call(forget).await.unwrap(), Response::Saved);
        let gone = conn.call(save(&first, Some(seen))).await.unwrap();
        assert_eq!(gone, changed);
    });
}

async fn open_empty(conn: &mut Connection, path: &std::path::Path) -> (Layout, u64) {
    let open = Request::OpenWorkspace {
        path: path.to_path_buf(),
        cols: 80,
        rows: 24,
        empty: true,
        ended: false,
        go_on: None,
    };
    match conn.call(open).await.unwrap() {
        Response::Workspace {
            layout, revision, ..
        } => (*layout, revision),
        other => panic!("{other:?}"),
    }
}

/// A surface that shows ended terminals asks for them; for the others their panes are empty.
#[test]
fn ended_sessions_stay_in_their_panes_when_asked_for() {
    let home = TestHome::new();
    let work = home.path().join("shop-api");
    std::fs::create_dir_all(&work).unwrap();
    runtime().block_on(async {
        let mut conn = connect(&home).await;
        let open = |ended| Request::OpenWorkspace {
            path: work.clone(),
            cols: 80,
            rows: 24,
            empty: false,
            ended,
            go_on: None,
        };
        let opened = |reply| match reply {
            Response::Workspace {
                layout, sessions, ..
            } => (pane_sessions(&layout), sessions),
            other => panic!("{other:?}"),
        };
        let (panes, sessions) = opened(conn.call(open(true)).await.unwrap());
        let id = sessions[0].id.clone();
        assert_eq!(panes, [Some(id.clone())]);
        let mut attached = connect(&home).await.attach(&id, 80, 24).await.unwrap();
        attached.send_input(b"exit 3\r").await.unwrap();
        assert!(wait_until(Duration::from_secs(15), || {
            home.sessions_json()[0]["state"] == "exited"
        }));

        let (panes, sessions) = opened(conn.call(open(true)).await.unwrap());
        assert_eq!(panes, [Some(id)]);
        assert_eq!(sessions[0].state, weavr_types::SessionState::Exited);
        assert_eq!(sessions[0].exit_code, Some(3));

        let (panes, sessions) = opened(conn.call(open(false)).await.unwrap());
        assert_eq!(panes, [None]);
        assert!(sessions.is_empty());
    });
}

#[test]
fn open_twice_returns_same_workspace() {
    let home = TestHome::new();
    runtime().block_on(async {
        let mut conn = connect(&home).await;
        let first = open(&mut conn, home.path()).await;
        let second = open(&mut conn, home.path()).await;
        assert_eq!(first, second);
    });
    assert_eq!(home.sessions_json().len(), 1);
}

#[test]
fn workspace_list_shows_opened_folder() {
    let home = TestHome::new();
    let work = home.path().join("ön-yüz");
    std::fs::create_dir_all(&work).unwrap();
    runtime().block_on(async {
        let mut conn = connect(&home).await;
        open(&mut conn, &work).await;
    });
    let out = home.weavr(&["workspace", "list", "--json"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    let list: Vec<serde_json::Value> = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0]["path"].as_str().unwrap(), work.to_string_lossy());
    assert_eq!(
        (
            list[0]["tabs"].as_u64(),
            list[0]["sessions_running"].as_u64()
        ),
        (Some(1), Some(1))
    );
    assert!(list[0]["updated_at"].as_str().unwrap().ends_with('Z'));
}

#[test]
fn open_without_tty_prints_layout_summary() {
    let home = TestHome::new();
    let work = home.path().join("proje");
    std::fs::create_dir_all(&work).unwrap();
    let out = home.weavr(&["workspace", "open", &work.to_string_lossy()]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    let stdout = text(&out.stdout);
    assert!(
        stdout.contains(&*work.to_string_lossy())
            && stdout.contains("1 tab")
            && stdout.contains("1 running"),
        "{stdout}"
    );
    assert_eq!(home.sessions_json().len(), 1);
}

#[test]
fn workspaces_stay_where_their_owner_put_them() {
    let home = TestHome::new();
    let folders = ["a", "b", "c"].map(|name| home.path().join(name));
    runtime().block_on(async {
        let mut conn = connect(&home).await;
        for folder in &folders {
            std::fs::create_dir_all(folder).unwrap();
            open(&mut conn, folder).await;
        }
        let [a, b, c] = folders.clone();
        let paths = vec![c, a];
        let order = Request::OrderWorkspaces { paths };
        assert_eq!(conn.call(order).await.unwrap(), Response::Saved);
        open(&mut conn, &b).await;
        let reply = conn.call(Request::ListWorkspaces).await.unwrap();
        let Response::Workspaces { mut workspaces } = reply else {
            panic!("{reply:?}")
        };
        workspaces.sort_by_key(|w| w.path.clone());
        let places: Vec<_> = workspaces.iter().map(|w| w.place).collect();
        assert_eq!(places, [Some(1), None, Some(0)]);
    });
}

#[test]
fn workspaces_are_named_and_forgotten_but_not_while_sessions_run_in_them() {
    let home = TestHome::new();
    let work = home.path().join("ön-yüz");
    std::fs::create_dir_all(&work).unwrap();
    runtime().block_on(async {
        let mut conn = connect(&home).await;
        let (_, sessions) = open(&mut conn, &work).await;
        let titles = |reply: Response| match reply {
            Response::Workspaces { workspaces } => {
                workspaces.into_iter().map(|w| w.title).collect::<Vec<_>>()
            }
            other => panic!("{other:?}"),
        };
        let rename = |title: &str| Request::RenameWorkspace {
            path: work.clone(),
            title: title.into(),
        };
        let forget = Request::ForgetWorkspace { path: work.clone() };

        assert_eq!(conn.call(rename(" Panel ")).await.unwrap(), Response::Saved);
        assert_eq!(
            titles(conn.call(Request::ListWorkspaces).await.unwrap()),
            vec![Some("Panel".to_owned())]
        );
        assert_eq!(
            conn.call(forget.clone()).await.unwrap(),
            Response::Error {
                code: "workspace_in_use".into()
            }
        );
        let target = sessions[0].clone();
        conn.call(Request::Terminate { target }).await.unwrap();
        assert_eq!(conn.call(forget).await.unwrap(), Response::Saved);
        assert!(titles(conn.call(Request::ListWorkspaces).await.unwrap()).is_empty());
        assert_eq!(conn.call(rename("x")).await.unwrap(), Response::NotFound);
    });
}
