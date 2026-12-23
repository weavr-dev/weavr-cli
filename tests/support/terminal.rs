//! A pseudo terminal with a program in it, for tests that look at the screen.

use std::io::{Read, Write};
use std::num::NonZeroU16;
use std::path::Path;
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use portable_pty::{CommandBuilder, MasterPty, PtySize, native_pty_system};
use tokio::sync::broadcast;

const HISTORY: usize = 1000;

pub struct Terminal {
    screen: Arc<Mutex<vt100::Parser<Replies>>>,
    keys: Arc<Mutex<Box<dyn Write + Send>>>,
    output: broadcast::Sender<Arc<[u8]>>,
    ended: Mutex<mpsc::Receiver<u32>>,
}

impl Terminal {
    pub fn spawn(program: &str, args: &[String], cwd: &Path, cols: u16, rows: u16) -> Terminal {
        let size = PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        };
        let pair = native_pty_system().openpty(size).unwrap();
        let mut command = CommandBuilder::new(program);
        command.args(args);
        command.cwd(cwd);
        let mut child = pair.slave.spawn_command(command).unwrap();
        drop(pair.slave);
        let reader = pair.master.try_clone_reader().unwrap();
        let keys = Arc::new(Mutex::new(pair.master.take_writer().unwrap()));
        let cells = |n| NonZeroU16::new(n).unwrap();
        let parser = vt100::Parser::new_with_callbacks(
            cells(rows),
            cells(cols),
            HISTORY,
            Replies::default(),
        );
        let screen = Arc::new(Mutex::new(parser));
        let (output, _) = broadcast::channel(1024);

        let (drained, all_read) = mpsc::channel::<()>();
        let (shown, answers, live) = (Arc::clone(&screen), Arc::clone(&keys), output.clone());
        std::thread::spawn(move || {
            read(reader, &shown, &answers, &live);
            let _ = drained.send(());
        });
        let (tell, ended) = mpsc::channel();
        std::thread::spawn(move || {
            let code = child.wait().unwrap().exit_code();
            close(pair.master);
            // What it wrote last is on the screen before its end is told.
            let _ = all_read.recv_timeout(Duration::from_secs(2));
            let _ = tell.send(code);
        });
        Terminal {
            screen,
            keys,
            output,
            ended: Mutex::new(ended),
        }
    }

    pub fn write_input(&self, bytes: &[u8]) -> std::io::Result<()> {
        let mut keys = self.keys.lock().unwrap();
        keys.write_all(bytes)?;
        keys.flush()
    }

    pub fn screen_text(&self) -> String {
        self.screen.lock().unwrap().screen().contents()
    }

    /// Whether the program wants markers around what is pasted.
    pub fn marks_pastes(&self) -> bool {
        self.screen.lock().unwrap().screen().bracketed_paste()
    }

    /// Escape sequences that draw the screen on an empty terminal.
    pub fn snapshot(&self) -> Vec<u8> {
        let parser = self.screen.lock().unwrap();
        parser.screen().contents_formatted().into_bytes()
    }

    /// What the program writes from now on.
    pub fn subscribe(&self) -> broadcast::Receiver<Arc<[u8]>> {
        self.output.subscribe()
    }

    /// The program's exit code; `None` if it still runs after `timeout`. Told once.
    pub fn wait_exit(&self, timeout: Duration) -> Option<u32> {
        self.ended.lock().unwrap().recv_timeout(timeout).ok()
    }
}

/// On Windows the output ends only when the terminal is closed.
fn close(master: Box<dyn MasterPty + Send>) {
    drop(master);
}

fn read(
    mut reader: Box<dyn Read + Send>,
    screen: &Mutex<vt100::Parser<Replies>>,
    keys: &Mutex<Box<dyn Write + Send>>,
    live: &broadcast::Sender<Arc<[u8]>>,
) {
    let mut buffer = [0; 8192];
    while let Ok(n) = reader.read(&mut buffer) {
        if n == 0 {
            return;
        }
        let replies = {
            let mut parser = screen.lock().unwrap();
            parser.process(&buffer[..n]);
            let _ = live.send(Arc::from(&buffer[..n]));
            std::mem::take(&mut parser.callbacks_mut().0)
        };
        if !replies.is_empty() {
            let _ = keys.lock().unwrap().write_all(&replies);
        }
    }
}

/// Answers to what a program asks its terminal. The pseudo terminal of Windows waits at its
/// start until it is told where the cursor is.
#[derive(Default)]
struct Replies(Vec<u8>);

impl vt100::Callbacks for Replies {
    fn unhandled_csi(
        &mut self,
        screen: &mut vt100::Screen,
        i1: Option<u8>,
        i2: Option<u8>,
        params: &[&[u16]],
        c: char,
    ) {
        if i1.is_some() || i2.is_some() || c != 'n' {
            return;
        }
        match params.first().and_then(|p| p.first()) {
            Some(6) => {
                let (row, col) = screen.cursor_position();
                let at = format!("\x1b[{};{}R", u32::from(row) + 1, u32::from(col) + 1);
                self.0.extend_from_slice(at.as_bytes());
            }
            Some(5) => self.0.extend_from_slice(b"\x1b[0n"),
            _ => {}
        }
    }
}
