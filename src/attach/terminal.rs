//! The user's terminal while attached: raw keyboard bytes in, session bytes out.

use std::io::{self, Write};

/// Modes a session may have switched on in the user's terminal; switched off on detach.
const RESET: &[u8] = b"\x1b[?1049l\x1b[?25h\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1006l\x1b[?2004l\x1b[?1004l\x1b[0m\r\n";

/// Fallback when the size cannot be read.
pub const DEFAULT_SIZE: (u16, u16) = (120, 30);

pub fn size() -> (u16, u16) {
    crossterm::terminal::size().unwrap_or(DEFAULT_SIZE)
}

/// Raw mode for as long as this value lives; the terminal is restored on drop, also on error.
pub struct RawTerminal {
    #[cfg(windows)]
    console: Option<windows_console::Saved>,
}

impl RawTerminal {
    pub fn enter() -> io::Result<RawTerminal> {
        crossterm::terminal::enable_raw_mode()?;
        Ok(RawTerminal {
            #[cfg(windows)]
            console: windows_console::enable_vt().ok(),
        })
    }
}

impl Drop for RawTerminal {
    fn drop(&mut self) {
        #[cfg(windows)]
        if let Some(saved) = self.console.take() {
            saved.restore();
        }
        let _ = crossterm::terminal::disable_raw_mode();
        let mut out = io::stdout();
        let _ = out.write_all(RESET);
        let _ = out.flush();
    }
}

#[cfg(windows)]
mod windows_console {
    use std::io;

    use crossterm_winapi::{ConsoleMode, Handle};

    const ENABLE_VIRTUAL_TERMINAL_PROCESSING: u32 = 0x0004;
    const ENABLE_VIRTUAL_TERMINAL_INPUT: u32 = 0x0200;

    pub struct Saved {
        input: u32,
        output: u32,
    }

    /// Keys arrive as VT sequences (arrows as `ESC [ A`, K-10) and output escape sequences
    /// are interpreted, so bytes pass through unchanged in both directions.
    pub fn enable_vt() -> io::Result<Saved> {
        let input = ConsoleMode::from(Handle::current_in_handle()?);
        let output = ConsoleMode::from(Handle::current_out_handle()?);
        let saved = Saved {
            input: input.mode()?,
            output: output.mode()?,
        };
        input.set_mode(saved.input | ENABLE_VIRTUAL_TERMINAL_INPUT)?;
        output.set_mode(saved.output | ENABLE_VIRTUAL_TERMINAL_PROCESSING)?;
        Ok(saved)
    }

    impl Saved {
        pub fn restore(self) {
            if let Ok(handle) = Handle::current_in_handle() {
                let _ = ConsoleMode::from(handle).set_mode(self.input);
            }
            if let Ok(handle) = Handle::current_out_handle() {
                let _ = ConsoleMode::from(handle).set_mode(self.output);
            }
        }
    }
}
