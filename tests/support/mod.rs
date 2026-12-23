#![allow(dead_code, clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#![cfg(windows)]

pub mod terminal;

use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

/// Console programs started by tests open no window, even when the test runner has no console.
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// A private `WEAVR_HOME`; stops its local service when dropped.
pub struct TestHome {
    pub dir: tempfile::TempDir,
}

impl TestHome {
    pub fn new() -> TestHome {
        let home = TestHome::fresh();
        let seen = r#"{"welcomed":true}"#;
        std::fs::write(home.path().join("settings.json"), seen).unwrap();
        home
    }

    /// As on a computer where Weavr was never used: the interface greets.
    pub fn fresh() -> TestHome {
        needs_the_service();
        TestHome {
            dir: tempfile::tempdir().unwrap(),
        }
    }

    pub fn path(&self) -> &Path {
        self.dir.path()
    }

    pub fn command(&self, args: &[&str]) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_weavr"));
        cmd.creation_flags(CREATE_NO_WINDOW)
            .args(args)
            .env("WEAVR_HOME", self.path())
            .env("WEAVR_LANG", "en")
            // The service keeps the credential, whichever command starts it: never in the real
            // secure store of who runs the tests.
            .env("WEAVR_CREDENTIAL_FILE", self.path().join("credential.test"))
            // No test looks for releases on the internet, or replaces the programs under test.
            .env("WEAVR_RELEASES_URL", "http://127.0.0.1:9")
            // A test's service opens no window on the screen of who runs it.
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        cmd
    }

    /// Runs `weavr` without a terminal on stdin.
    pub fn weavr(&self, args: &[&str]) -> Output {
        self.command(args).output().unwrap()
    }

    pub fn daemon_pid(&self) -> u32 {
        let text = std::fs::read_to_string(self.path().join("daemon.json")).unwrap();
        let json: serde_json::Value = serde_json::from_str(&text).unwrap();
        u32::try_from(json["pid"].as_u64().unwrap()).unwrap()
    }

    pub fn sessions_json(&self) -> Vec<serde_json::Value> {
        let out = self.weavr(&["sessions", "--json"]);
        assert!(out.status.success(), "{}", text(&out.stderr));
        serde_json::from_slice(&out.stdout).unwrap()
    }

    /// Starts a long-running shell session and returns its id.
    pub fn start_shell(&self, name: &str, cwd: Option<&Path>) -> String {
        let mut args = vec!["session", "start", "--json", "--name", name];
        let cwd_text;
        if let Some(cwd) = cwd {
            cwd_text = cwd.to_string_lossy().into_owned();
            args.extend(["--cwd", cwd_text.as_str()]);
        }
        args.extend(["--", "cmd.exe", "/d", "/q", "/k"]);
        let out = self.weavr(&args);
        assert!(out.status.success(), "{}", text(&out.stderr));
        let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        json["id"].as_str().unwrap().to_owned()
    }
}

/// The service is a program of another repository (ADR-0014): `WEAVR_CORE` names it. `weavr`
/// starts one that lies beside it before that, so there must be none, or the same.
fn needs_the_service() {
    static LOOKED: OnceLock<()> = OnceLock::new();
    LOOKED.get_or_init(|| {
        let beside = Path::new(env!("CARGO_BIN_EXE_weavr")).with_file_name("weavr-core.exe");
        let named = std::env::var_os("WEAVR_CORE").filter(|v| !v.is_empty());
        let Some(named) = named.map(PathBuf::from) else {
            assert!(
                beside.is_file(),
                "WEAVR_CORE names no weavr-core to test with"
            );
            return;
        };
        assert!(named.is_file(), "WEAVR_CORE: no {}", named.display());
        let real = |path: &Path| path.canonicalize().unwrap();
        assert!(
            !beside.exists() || real(&beside) == real(&named),
            "{} would be used instead of WEAVR_CORE",
            beside.display()
        );
    });
}

/// A stand-in for an AI tool on the screen, an example of this package.
pub fn fake_agent() -> PathBuf {
    let exe = Path::new(env!("CARGO_BIN_EXE_weavr"))
        .with_file_name("examples")
        .join("fake_agent.exe");
    assert!(exe.exists(), "build it first: cargo build --examples");
    exe
}

impl Drop for TestHome {
    fn drop(&mut self) {
        let out = self.weavr(&["daemon", "stop", "--yes"]);
        if !out.status.success() {
            eprintln!(
                "cleanup: `weavr daemon stop` failed ({:?}): {}",
                out.status.code(),
                text(&out.stderr)
            );
        }
    }
}

pub fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

pub fn process_alive(pid: u32) -> bool {
    let out = Command::new("tasklist")
        .args(["/FI", &format!("PID eq {pid}"), "/NH"])
        .output()
        .unwrap();
    text(&out.stdout).contains(&pid.to_string())
}

pub fn wait_until(timeout: Duration, mut cond: impl FnMut() -> bool) -> bool {
    let start = Instant::now();
    while start.elapsed() < timeout {
        if cond() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    cond()
}

pub fn state_of(home: &TestHome, id: &str) -> Option<String> {
    home.sessions_json()
        .into_iter()
        .find(|s| s["id"] == id)
        .map(|s| s["state"].as_str().unwrap().to_owned())
}

pub fn weavr(home: &TestHome, args: &[&str]) -> std::process::Output {
    home.weavr(args)
}

pub fn ok(home: &TestHome, args: &[&str]) -> String {
    let out = weavr(home, args);
    assert!(
        out.status.success(),
        "{args:?}: {}{}",
        text(&out.stdout),
        text(&out.stderr)
    );
    text(&out.stdout)
}

pub fn json(home: &TestHome, args: &[&str]) -> serde_json::Value {
    serde_json::from_str(&ok(home, args)).unwrap()
}
