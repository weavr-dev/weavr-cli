//! What an AI tool shows on its screen, for tests of the interface. Copied under a provider's
//! program name (`claude.exe`). No model runs.

use std::io::Write;
use std::time::Duration;

fn show(screen: &str) {
    let mut out = std::io::stdout();
    let _ = write!(out, "{screen}");
    let _ = out.flush();
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let at = |word: &str| args.iter().position(|a| a == word);
    // `--fake-screen <text>`: a screen, its lines split at `|`.
    if let Some(screen) = at("--fake-screen").and_then(|i| args.get(i + 1)) {
        show(&screen.replace('|', "\n"));
        show("\n");
    }
    // `--fake-stages <a> <b> …`: a screen every three seconds; the last one stays. `~` is a
    // space, so that the typed command itself does not look like an agent's screen.
    if let Some(i) = at("--fake-stages") {
        for screen in &args[i + 1..] {
            let rows = screen.replace('|', "\r\n").replace('~', " ");
            show(&format!("\x1b[2J\x1b[H{rows}"));
            std::thread::sleep(Duration::from_secs(3));
        }
    }
    // `--fake-exit`: ends once there is the file `FAKE_AGENT_EXIT` names.
    let sign = std::env::var_os("FAKE_AGENT_EXIT").filter(|_| at("--fake-exit").is_some());
    while !sign
        .as_ref()
        .is_some_and(|s| std::path::Path::new(s).exists())
    {
        std::thread::sleep(Duration::from_millis(100));
    }
}
