//! Keyboard bytes of the terminal interface: the prefix key (K-9) and its commands.

use weavr_types::Direction;

use super::keymap::command_for;
use crate::attach::prefix::PREFIX;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TuiCommand {
    Detach,
    SplitSideBySide,
    SplitStacked,
    Focus(Direction),
    Grow(Direction),
    NewTab,
    /// The window that asks what to start.
    NewTerminal,
    NextTab,
    PreviousTab,
    ClosePane,
    /// Closes the pane and ends nothing.
    Background,
    /// Undoes the last closing.
    TakeBack,
    TerminatePane,
    Help,
    /// The list of workspaces.
    Workspaces,
    /// The list of open agents and what they still run.
    Agents,
    /// The next terminal that waits for you or has finished.
    Attention,
    /// The focused pane's menu, as a right click opens it.
    Menu,
    RenameTab,
    CloseTab,
    MoveTabLeft,
    MoveTabRight,
    MoveWorkspaceUp,
    MoveWorkspaceDown,
    Team,
    Settings,
    /// The teammate's question that waits longest.
    Question,
    /// Cuts off every browser and turns remote access off.
    CutBrowsers,
    /// The list of all commands.
    Commands,
    RenameTerminal,
    ShareTerminal,
    NewWorkspace,
    /// Finds text in the terminal in use.
    Find,
    /// Shows the focused pane alone, or all of them again.
    Alone,
    /// Hides or shows the left column.
    Column,
    /// Goes to the tab with this number; the digits do.
    Tab(u8),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Middle,
    Right,
    /// Movement with no button held.
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseKind {
    Press(MouseButton),
    Release(MouseButton),
    Drag(MouseButton),
    WheelUp,
    WheelDown,
}

/// A mouse report from the user's terminal (SGR encoding, F-1); `col` and `row` count from 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MouseEvent {
    pub kind: MouseKind,
    pub col: u16,
    pub row: u16,
    /// Shift (4), Alt (8) and Ctrl (16) as the terminal reported them.
    pub mods: u8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyInput {
    /// Bytes for the focused pane's session.
    Forward(Vec<u8>),
    Command(TuiCommand),
    /// A key after the prefix that is no command, by its name if it has one.
    Unknown(Option<String>),
    /// F1 without the prefix, as the terminal sent it.
    F1(Vec<u8>),
    /// Text the terminal pasted. Nothing in it is a key.
    Paste(Vec<u8>),
    /// A paste of more than `MAX_PASTE` bytes; none of it is kept.
    LongPaste,
    Mouse(MouseEvent),
    /// The terminal's answer to `ASK_BACKGROUND`: red, green and blue.
    Background([u8; 3]),
}

/// Asks the terminal for the colour it draws on. Not every terminal answers; the answer comes
/// among the keys.
pub const ASK_BACKGROUND: &[u8] = b"\x1b]11;?\x07";

/// Splits raw keyboard bytes into session bytes and prefix commands. A command key after
/// the prefix may be an escape sequence split across reads (arrow keys).
#[derive(Debug, Default)]
pub struct KeyParser {
    armed: bool,
    /// A command key of several bytes, after the prefix: an escape sequence or a letter.
    pending: Vec<u8>,
    /// An escape sequence that may be a mouse report (`ESC [ <`), outside the prefix, or the
    /// answer about the background (`ESC ] 11 ;`), which comes at any time.
    escape: Vec<u8>,
    /// The paste that is being read.
    paste: Option<Paste>,
}

/// What came of a paste so far.
#[derive(Debug, Default)]
struct Paste {
    bytes: Vec<u8>,
    /// It is too long: only what can be the beginning of its end is kept.
    long: bool,
}

impl Paste {
    /// Takes the next byte; `true` when the marker at the end is complete, which is taken off.
    fn ends_with(&mut self, byte: u8) -> bool {
        self.bytes.push(byte);
        if self.bytes.ends_with(PASTE_END) {
            self.bytes.truncate(self.bytes.len() - PASTE_END.len());
            return true;
        }
        let end = PASTE_END.len() - 1;
        self.long |= self.bytes.len() > MAX_PASTE + end;
        if self.long {
            self.bytes = self.bytes.split_off(self.bytes.len().saturating_sub(end));
        }
        false
    }

    fn input(self) -> KeyInput {
        match self.long {
            true => KeyInput::LongPaste,
            false => KeyInput::Paste(self.bytes),
        }
    }
}

/// Whether a marker around a paste has begun. No key begins like this and stops there, so the
/// rest is waited for, however late: taken for keys, the lines of the paste would run.
fn begins_marker(bytes: &[u8]) -> bool {
    bytes.len() > 2 && (PASTE_START.starts_with(bytes) || PASTE_END.starts_with(bytes))
}

/// What a byte does to an escape sequence that may be a report of the terminal.
enum Escape {
    More,
    /// It ended; there may be nothing in it to act on.
    Done(Option<KeyInput>),
    /// It was a key after all: its bytes go to the session.
    Key,
    /// What was collected is worth nothing; the byte is a key.
    Dropped,
}

impl KeyParser {
    /// Whether the prefix key was pressed and a command key is awaited.
    pub fn armed(&self) -> bool {
        self.armed
    }

    /// The person did something else instead: no command key is awaited any more.
    pub fn disarm(&mut self) {
        self.armed = false;
    }

    /// Whether the end of a paste is awaited.
    pub fn pasting(&self) -> bool {
        self.paste.is_some()
    }

    /// Whether an escape sequence waits for more bytes. A read can end anywhere in a mouse
    /// report or an arrow key, so `ESC` and `ESC [` wait too; the caller flushes them when
    /// nothing follows within a moment (a lone Esc key).
    pub fn has_pending(&self) -> bool {
        let command = !(self.pending.is_empty() || begins_marker(&self.pending));
        command || !(self.escape.is_empty() || self.answering() || begins_marker(&self.escape))
    }

    /// Whether the answer about the background has begun. No key does this, so the rest of it
    /// is waited for, however late.
    fn answering(&self) -> bool {
        self.escape.starts_with(ANSWER)
    }

    /// The bytes of a waiting key such as `ESC` or `ESC [`, for the session. A started mouse report
    /// (`ESC [ <`, which no key produces) whose end never came is dropped, not typed. After
    /// the prefix a lone Esc takes the prefix back. A paste ends here, with what came of it.
    pub fn flush_pending(&mut self) -> Vec<KeyInput> {
        if let Some(paste) = self.paste.take() {
            return vec![paste.input()];
        }
        if !(self.pending.is_empty() || begins_marker(&self.pending)) {
            self.pending.clear();
            self.armed = false;
        }
        if self.escape.is_empty() || self.answering() || begins_marker(&self.escape) {
            return Vec::new();
        }
        let escape = std::mem::take(&mut self.escape);
        if escape.starts_with(MOUSE) {
            return Vec::new();
        }
        if std::mem::take(&mut self.armed) {
            return vec![KeyInput::Unknown(None)];
        }
        vec![KeyInput::Forward(escape)]
    }

    fn answer_step(&mut self, byte: u8) -> Escape {
        if !self.answering() {
            if ANSWER.get(self.escape.len()) != Some(&byte) {
                return Escape::Key;
            }
            self.escape.push(byte);
            return Escape::More;
        }
        if byte == BEL || (byte == b'\\' && self.escape.last() == Some(&ESC)) {
            let answer = std::mem::take(&mut self.escape);
            return Escape::Done(parse_colour(&answer[ANSWER.len()..]).map(KeyInput::Background));
        }
        if self.escape.last() == Some(&ESC) {
            // Not its end but another key.
            self.escape = vec![ESC];
            return self.escape_step(byte);
        }
        let fits = byte == ESC || byte.is_ascii_hexdigit() || b"rgb:/".contains(&byte);
        if fits && self.escape.len() < MAX_ANSWER {
            self.escape.push(byte);
            return Escape::More;
        }
        // It was cut short, and somebody types: not one more key may be lost.
        self.escape.clear();
        Escape::Dropped
    }

    /// Whether `bytes` are a whole marker around a paste. The first one begins it, and takes the
    /// prefix back; the other one came too late for its paste and is no key.
    fn is_marker(&mut self, bytes: &[u8]) -> bool {
        if bytes == PASTE_START {
            self.armed = false;
            self.paste = Some(Paste::default());
        }
        bytes == PASTE_START || bytes == PASTE_END
    }

    fn escape_step(&mut self, byte: u8) -> Escape {
        if self.escape.get(1).unwrap_or(&byte) == &ANSWER[1] {
            return self.answer_step(byte);
        }
        let f1 = |bytes: &[u8]| F1.iter().any(|f1| f1.starts_with(bytes));
        self.escape.push(byte);
        if f1(&self.escape) {
            if !F1.contains(&self.escape.as_slice()) {
                return Escape::More;
            }
            return Escape::Done(Some(KeyInput::F1(std::mem::take(&mut self.escape))));
        }
        if begins_marker(&self.escape) {
            let marker = std::mem::take(&mut self.escape);
            if self.is_marker(&marker) {
                return Escape::Done(None);
            }
            self.escape = marker;
            return Escape::More;
        }
        self.escape.pop();
        let mouse = self.escape.len() < 3 || self.escape.starts_with(MOUSE);
        let fits = mouse
            && match self.escape.len() {
                1 => byte == b'[',
                2 => byte == b'<',
                n => {
                    n < MAX_MOUSE_SEQUENCE
                        && (byte.is_ascii_digit() || byte == b';' || byte == b'M' || byte == b'm')
                }
            };
        if !fits {
            return Escape::Key;
        }
        self.escape.push(byte);
        if self.escape.len() > 3 && (byte == b'M' || byte == b'm') {
            let report = parse_sgr_mouse(&std::mem::take(&mut self.escape));
            return Escape::Done(report.map(KeyInput::Mouse));
        }
        Escape::More
    }
}

impl KeyParser {
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<KeyInput> {
        let mut out = Vec::new();
        let mut forward = Vec::new();
        let put = |out: &mut Vec<KeyInput>, forward: &mut Vec<u8>, input: KeyInput| {
            if !forward.is_empty() {
                out.push(KeyInput::Forward(std::mem::take(forward)));
            }
            out.push(input);
        };
        for &byte in bytes {
            if let Some(mut paste) = self.paste.take() {
                match paste.ends_with(byte) {
                    true => put(&mut out, &mut forward, paste.input()),
                    false => self.paste = Some(paste),
                }
                continue;
            }
            if !self.escape.is_empty() {
                match self.escape_step(byte) {
                    Escape::More => continue,
                    Escape::Done(input) => {
                        if let Some(input) = input {
                            put(&mut out, &mut forward, input);
                        }
                        continue;
                    }
                    Escape::Key if self.armed => {
                        self.escape.clear();
                        self.armed = false;
                        put(&mut out, &mut forward, KeyInput::Unknown(None));
                    }
                    // This byte is read below.
                    Escape::Dropped => {}
                    Escape::Key => forward.append(&mut self.escape),
                }
            }
            if !self.armed && byte == ESC {
                self.escape.push(byte);
                continue;
            }
            if !self.armed {
                if byte == PREFIX {
                    self.armed = true;
                } else {
                    forward.push(byte);
                }
                continue;
            }
            if self.pending.is_empty() {
                if byte == ESC || byte >= FIRST_OF_SEVERAL {
                    self.pending.push(byte);
                    continue;
                }
                self.armed = false;
                if byte == PREFIX {
                    forward.push(PREFIX);
                } else {
                    let command = command_for(&[byte]).map(KeyInput::Command);
                    let unknown = || KeyInput::Unknown(key_name(byte));
                    put(&mut out, &mut forward, command.unwrap_or_else(unknown));
                }
                continue;
            }
            if self.pending == [ESC] && byte == ANSWER[1] {
                self.escape.append(&mut self.pending);
                self.escape.push(byte);
                continue;
            }
            self.pending.push(byte);
            if self.pending[0] != ESC {
                let letter = std::str::from_utf8(&self.pending).ok().map(str::to_owned);
                if letter.is_some() || self.pending.len() == LONGEST_LETTER {
                    self.pending.clear();
                    self.armed = false;
                    put(&mut out, &mut forward, KeyInput::Unknown(letter));
                }
                continue;
            }
            let complete = self.pending.len() > 2 && (0x40..=0x7e).contains(&byte);
            let broken = (self.pending.len() == 2 && !matches!(byte, b'[' | b'O'))
                || self.pending.len() > MAX_SEQUENCE;
            if complete || broken {
                let sequence = std::mem::take(&mut self.pending);
                self.armed = false;
                let input = if self.is_marker(&sequence) {
                    None
                } else if sequence.starts_with(MOUSE) {
                    parse_sgr_mouse(&sequence).map(KeyInput::Mouse)
                } else if F1.contains(&sequence.as_slice()) {
                    // After the prefix it always reaches the program.
                    Some(KeyInput::Forward(sequence))
                } else {
                    let command = command_for(&sequence).map(KeyInput::Command);
                    Some(command.unwrap_or(KeyInput::Unknown(None)))
                };
                if let Some(input) = input {
                    put(&mut out, &mut forward, input);
                }
            }
        }
        if !forward.is_empty() {
            out.push(KeyInput::Forward(forward));
        }
        out
    }
}

const ESC: u8 = 0x1b;
/// What a terminal puts around a paste.
pub(super) const PASTE_START: &[u8] = b"\x1b[200~";
pub(super) const PASTE_END: &[u8] = b"\x1b[201~";
/// Nobody pastes this much on purpose, and it stays in memory until its end has come.
pub(super) const MAX_PASTE: usize = 4 * 1024 * 1024;
/// What terminals send for F1.
const F1: [&[u8]; 2] = [b"\x1bOP", b"\x1b[11~"];
const BEL: u8 = 0x07;
/// How the answer about the background starts.
const ANSWER: &[u8] = b"\x1b]11;";
/// `rgb:RRRR/GGGG/BBBB` with room to spare.
const MAX_ANSWER: usize = 48;
/// How a mouse report starts.
const MOUSE: &[u8] = b"\x1b[<";
/// Letters outside ASCII have several bytes, the first one from here on; the longest has four.
const FIRST_OF_SEVERAL: u8 = 0x80;
const LONGEST_LETTER: usize = 4;
const MAX_SEQUENCE: usize = 16;
/// `ESC [ < 999 ; 9999 ; 9999 M` with room to spare.
const MAX_MOUSE_SEQUENCE: usize = 24;

/// Parses `ESC [ < b ; x ; y M|m` (SGR mouse). Horizontal wheel and unknown codes give `None`.
fn parse_sgr_mouse(sequence: &[u8]) -> Option<MouseEvent> {
    let (&last, body) = sequence.split_last()?;
    let body = body.strip_prefix(&[ESC, b'[', b'<'])?;
    let text = std::str::from_utf8(body).ok()?;
    let mut fields = text.split(';').map(|f| f.parse::<u16>().ok());
    let (code, x, y) = (fields.next()??, fields.next()??, fields.next()??);
    // Codes from 128 are the extra buttons (back, forward): not clicks this interface knows.
    if fields.next().is_some() || !(last == b'M' || last == b'm') || code >= 128 {
        return None;
    }
    let button = match code & 0b11 {
        0 => MouseButton::Left,
        1 => MouseButton::Middle,
        2 => MouseButton::Right,
        _ => MouseButton::None,
    };
    let kind = if code & 64 != 0 {
        match code & 0b11 {
            0 => MouseKind::WheelUp,
            1 => MouseKind::WheelDown,
            _ => return None,
        }
    } else if code & 32 != 0 {
        MouseKind::Drag(button)
    } else if last == b'm' {
        MouseKind::Release(button)
    } else {
        MouseKind::Press(button)
    };
    Some(MouseEvent {
        kind,
        col: x.saturating_sub(1),
        row: y.saturating_sub(1),
        mods: u8::try_from(code & 0b1_1100).unwrap_or(0),
    })
}

/// `rgb:RRRR/GGGG/BBBB`, each part with one to four digits, and perhaps a fourth part.
fn parse_colour(text: &[u8]) -> Option<[u8; 3]> {
    let text = std::str::from_utf8(text).ok()?.trim_end_matches('\x1b');
    let parts = text.strip_prefix("rgb")?.trim_start_matches('a');
    let mut parts = parts.strip_prefix(':')?.split('/').map(|part| {
        let most = 16_u32.checked_pow(u32::try_from(part.len()).ok()?)? - 1;
        let value = u32::from_str_radix(part, 16).ok()?;
        let within = (1..=4).contains(&part.len());
        within.then(|| u8::try_from(value * 255 / most).unwrap_or(u8::MAX))
    });
    Some([parts.next()??, parts.next()??, parts.next()??])
}

/// What is written on a key that sends one byte.
fn key_name(byte: u8) -> Option<String> {
    Some(match byte {
        b'\r' | b'\n' => "Enter".to_owned(),
        b'\t' => "Tab".to_owned(),
        b' ' => "Space".to_owned(),
        0x08 | 0x7f => "Backspace".to_owned(),
        1..=26 => format!("Ctrl+{}", char::from(byte + b'@')),
        0x21..=0x7e => char::from(byte).to_string(),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use super::*;
    use TuiCommand::*;

    fn feed(parser: &mut KeyParser, bytes: &[u8]) -> Vec<KeyInput> {
        parser.feed(bytes)
    }

    #[test]
    fn the_terminals_background_never_reaches_the_program() {
        const WHITE: KeyInput = KeyInput::Background([255; 3]);
        let typed = |text: &str| KeyInput::Forward(text.into());
        let answers = [
            "\x1b]11;rgb:ffff/ffff/ffff\x07",
            "\x1b]11;rgb:ff/ff/ff\x1b\\",
            "\x1b]11;rgba:f/f/f/f\x1b\\",
        ];
        for answer in answers {
            let all = [b"ab", answer.as_bytes(), b"cd"].concat();
            for cut in 0..=all.len() {
                let mut p = KeyParser::default();
                let mut got = feed(&mut p, &all[..cut]);
                // A moment without input lets go of a lone Esc, but not of a begun answer.
                if !(3..7).contains(&cut) {
                    assert!(!p.has_pending(), "{cut}");
                    got.extend(p.flush_pending());
                }
                got.extend(feed(&mut p, &all[cut..]));
                let letters = got.iter().filter_map(|i| match i {
                    KeyInput::Forward(bytes) => Some(bytes.clone()),
                    _ => None,
                });
                assert_eq!(letters.collect::<Vec<_>>().concat(), b"abcd", "{cut}");
                assert_eq!(got.iter().filter(|i| **i == WHITE).count(), 1, "{cut}");
            }
        }
        // Between the prefix and its key; the prefix still waits.
        let mut p = KeyParser::default();
        let bytes = [b"\x02", answers[0].as_bytes(), b"c"].concat();
        assert_eq!(feed(&mut p, &bytes), vec![WHITE, KeyInput::Command(NewTab)]);
        // One that was cut short takes no typed words with it.
        assert_eq!(
            feed(&mut p, b"\x1b]11;rgb:ffff/ls -l"),
            vec![typed("ls -l")]
        );
        assert_eq!(
            feed(&mut p, b"\x1b]11;rgb:ffff\x1b[Ax"),
            vec![typed("\x1b[Ax")]
        );
        // Alt+] is a key.
        assert_eq!(feed(&mut p, b"\x1b]"), vec![]);
        assert!(p.has_pending());
        assert_eq!(p.flush_pending(), vec![typed("\x1b]")]);
        assert_eq!(feed(&mut p, b"\x1b]x"), vec![typed("\x1b]x")]);
    }

    fn pasted(text: &str) -> KeyInput {
        KeyInput::Paste(text.into())
    }

    #[test]
    fn a_paste_is_one_input_wherever_it_is_cut() {
        // A command, a mouse report, F1, the prefix, a colour and other markers in it are text.
        let text =
            "ls\r\x02c\x1b[<0;1;1M\x1bOP\x1b]11;rgb:ff/ff/ff\x07\x1b[200~\x1b[201\x1b[20çş\n";
        let typed = |text: &str| KeyInput::Forward(text.into());
        for (before, first) in [("ab", Some(typed("ab"))), ("\x02", None)] {
            let all = [before, "\x1b[200~", text, "\x1b[201~", "cd"].concat();
            let wanted: Vec<_> = first
                .into_iter()
                .chain([pasted(text), typed("cd")])
                .collect();
            for cut in 0..=all.len() {
                let mut p = KeyParser::default();
                let mut got = feed(&mut p, &all.as_bytes()[..cut]);
                // A key is not waited for longer than a moment, a begun marker or paste is.
                if p.has_pending() {
                    assert!((1..3).contains(&(cut - before.len())), "{cut}");
                }
                got.extend(feed(&mut p, &all.as_bytes()[cut..]));
                let mut joined: Vec<KeyInput> = Vec::new();
                for input in got {
                    match (joined.last_mut(), input) {
                        (Some(KeyInput::Forward(all)), KeyInput::Forward(more)) => all.extend(more),
                        (_, input) => joined.push(input),
                    }
                }
                assert_eq!(joined, wanted, "{cut}");
                assert!(!p.armed() && !p.pasting(), "{cut}");
            }
            let mut p = KeyParser::default();
            let bytes = all.as_bytes().iter();
            let got: Vec<_> = bytes.flat_map(|b| p.feed(&[*b])).collect();
            assert!(got.contains(&pasted(text)), "byte by byte: {got:?}");
        }
    }

    #[test]
    fn keys_that_begin_like_a_paste_reach_the_program_whole() {
        for key in ["\x1b[2~", "\x1b[20~", "\x1b[21~", "\x1b[2;5~", "\x1b[202~"] {
            for cut in 0..=key.len() {
                let mut p = KeyParser::default();
                let mut got = feed(&mut p, &key.as_bytes()[..cut]);
                got.extend(feed(&mut p, &key.as_bytes()[cut..]));
                let bytes = got.into_iter().flat_map(|input| match input {
                    KeyInput::Forward(bytes) => bytes,
                    other => panic!("{other:?}"),
                });
                assert_eq!(bytes.collect::<Vec<_>>(), key.as_bytes(), "{cut}");
            }
        }
    }

    #[test]
    fn a_paste_whose_end_does_not_come_is_let_go() {
        let mut p = KeyParser::default();
        assert_eq!(feed(&mut p, b"\x1b[200~ls\rrm"), vec![]);
        assert!(p.pasting() && !p.has_pending());
        assert_eq!(p.flush_pending(), vec![pasted("ls\rrm")]);
        assert!(!p.pasting());
        // Its end comes late after all, and is no key.
        assert_eq!(
            feed(&mut p, b"\x1b[201~x"),
            vec![KeyInput::Forward(b"x".to_vec())]
        );
    }

    #[test]
    fn a_paste_that_is_too_long_is_not_kept_and_not_typed() {
        for (length, wanted) in [
            (MAX_PASTE, None),
            (MAX_PASTE + 1, Some(KeyInput::LongPaste)),
            (3 * MAX_PASTE, Some(KeyInput::LongPaste)),
        ] {
            let text = "a\r".repeat(length)[..length].to_owned();
            let mut p = KeyParser::default();
            assert_eq!(feed(&mut p, b"\x1b[200~"), vec![]);
            assert_eq!(feed(&mut p, text.as_bytes()), vec![]);
            let kept = p.paste.as_ref().unwrap().bytes.len();
            assert!(kept <= MAX_PASTE + PASTE_END.len(), "{kept}");
            let got = feed(&mut p, b"\x1b[201~x");
            let wanted = wanted.unwrap_or(pasted(&text));
            assert!(
                got == [wanted, KeyInput::Forward(b"x".to_vec())],
                "{length}: {} inputs",
                got.len()
            );
        }
    }

    #[test]
    fn f1_is_told_apart_also_when_it_comes_in_pieces() {
        for key in F1 {
            for cut in 0..=key.len() {
                let mut p = KeyParser::default();
                let mut got = feed(&mut p, &key[..cut]);
                got.extend(feed(&mut p, &key[cut..]));
                assert_eq!(got, vec![KeyInput::F1(key.to_vec())], "{cut}");
            }
        }
        // Its neighbours, and Alt+O, go to the program whole.
        for other in [
            "\x1bOQ",
            "\x1b[12~",
            "\x1b[1;5A",
            "\x1b[1;2P",
            "\x1bOx",
            "\x1b[H",
        ] {
            let mut p = KeyParser::default();
            let got = feed(&mut p, other.as_bytes());
            assert_eq!(got, vec![KeyInput::Forward(other.into())], "{other:?}");
        }
        let mut p = KeyParser::default();
        assert_eq!(feed(&mut p, b"\x1bO"), vec![]);
        assert_eq!(
            p.flush_pending(),
            vec![KeyInput::Forward(b"\x1bO".to_vec())]
        );
    }

    #[test]
    fn plain_bytes_are_forwarded() {
        let mut p = KeyParser::default();
        assert_eq!(
            feed(&mut p, "ls çğş\r".as_bytes()),
            vec![KeyInput::Forward("ls çğş\r".as_bytes().to_vec())]
        );
    }

    #[test]
    fn prefix_commands_map_to_k9_keys() {
        let mut p = KeyParser::default();
        let cases: [(&[u8], TuiCommand); 11] = [
            (b"a", Agents),
            (b"d", Detach),
            (b"%", SplitSideBySide),
            (b"\"", SplitStacked),
            (b"c", NewTab),
            (b"n", NextTab),
            (b"p", PreviousTab),
            (b"x", ClosePane),
            (b"X", TerminatePane),
            (b"?", Help),
            (b"\x1b[C", Focus(Direction::Right)),
        ];
        for (key, command) in cases {
            let mut bytes = vec![PREFIX];
            bytes.extend_from_slice(key);
            assert_eq!(
                feed(&mut p, &bytes),
                vec![KeyInput::Command(command)],
                "{key:?}"
            );
        }
    }

    #[test]
    fn ctrl_arrows_after_prefix_grow_the_pane() {
        let mut p = KeyParser::default();
        assert_eq!(
            feed(&mut p, b"\x02\x1b[1;5A"),
            vec![KeyInput::Command(Grow(Direction::Up))]
        );
        assert_eq!(
            feed(&mut p, b"\x02\x1b[1;5D"),
            vec![KeyInput::Command(Grow(Direction::Left))]
        );
    }

    #[test]
    fn arrow_split_across_reads_after_prefix() {
        let mut p = KeyParser::default();
        assert_eq!(feed(&mut p, b"\x02"), vec![]);
        assert_eq!(feed(&mut p, b"\x1b["), vec![]);
        assert_eq!(
            feed(&mut p, b"Bab"),
            vec![
                KeyInput::Command(Focus(Direction::Down)),
                KeyInput::Forward(b"ab".to_vec())
            ]
        );
    }

    #[test]
    fn prefix_twice_forwards_a_literal_prefix() {
        let mut p = KeyParser::default();
        assert_eq!(
            feed(&mut p, b"a\x02\x02b"),
            vec![KeyInput::Forward(vec![b'a', PREFIX, b'b'])]
        );
    }

    #[test]
    fn unknown_key_after_prefix_is_named_and_not_typed() {
        let mut p = KeyParser::default();
        assert_eq!(
            feed(&mut p, b"\x02yq"),
            vec![
                KeyInput::Unknown(Some("y".into())),
                KeyInput::Forward(b"q".to_vec())
            ]
        );
        // A letter of two bytes goes whole, also when it is split across reads.
        let letter = "ş".as_bytes();
        assert_eq!(feed(&mut p, &[b"\x02", &letter[..1]].concat()), vec![]);
        assert_eq!(
            feed(&mut p, &[&letter[1..], b"q"].concat()),
            vec![
                KeyInput::Unknown(Some("ş".into())),
                KeyInput::Forward(b"q".to_vec())
            ]
        );
    }

    fn mouse(kind: MouseKind, col: u16, row: u16) -> KeyInput {
        KeyInput::Mouse(MouseEvent {
            kind,
            col,
            row,
            mods: 0,
        })
    }

    #[test]
    fn sgr_mouse_press_is_parsed_and_not_forwarded() {
        let mut p = KeyParser::default();
        assert_eq!(
            feed(&mut p, b"ab\x1b[<0;10;5Mcd"),
            vec![
                KeyInput::Forward(b"ab".to_vec()),
                mouse(MouseKind::Press(MouseButton::Left), 9, 4),
                KeyInput::Forward(b"cd".to_vec()),
            ]
        );
    }

    #[test]
    fn sgr_release_drag_wheel_and_modifiers() {
        let mut p = KeyParser::default();
        assert_eq!(
            feed(
                &mut p,
                b"\x1b[<0;1;1m\x1b[<32;2;3M\x1b[<64;5;5M\x1b[<65;5;5M\x1b[<2;7;8M"
            ),
            vec![
                mouse(MouseKind::Release(MouseButton::Left), 0, 0),
                mouse(MouseKind::Drag(MouseButton::Left), 1, 2),
                mouse(MouseKind::WheelUp, 4, 4),
                mouse(MouseKind::WheelDown, 4, 4),
                mouse(MouseKind::Press(MouseButton::Right), 6, 7),
            ]
        );
        assert_eq!(
            feed(&mut p, b"\x1b[<4;1;1M"),
            vec![KeyInput::Mouse(MouseEvent {
                kind: MouseKind::Press(MouseButton::Left),
                col: 0,
                row: 0,
                mods: 4,
            })]
        );
    }

    #[test]
    fn mouse_sequence_split_across_reads() {
        let mut p = KeyParser::default();
        assert_eq!(
            feed(&mut p, b"x\x1b[<0;1"),
            vec![KeyInput::Forward(b"x".to_vec())]
        );
        assert_eq!(
            feed(&mut p, b"0;5M"),
            vec![mouse(MouseKind::Press(MouseButton::Left), 9, 4)]
        );
    }

    #[test]
    fn lone_escape_waits_until_flushed_and_other_sequences_go_at_once() {
        let mut p = KeyParser::default();
        assert_eq!(feed(&mut p, b"\x1b"), vec![]);
        assert!(p.has_pending());
        assert_eq!(p.flush_pending(), vec![KeyInput::Forward(vec![ESC])]);
        assert!(!p.has_pending());
        assert_eq!(
            feed(&mut p, b"\x1b[A"),
            vec![KeyInput::Forward(b"\x1b[A".to_vec())]
        );
        assert_eq!(
            feed(&mut p, b"\x1ba"),
            vec![KeyInput::Forward(b"\x1ba".to_vec())]
        );
    }

    #[test]
    fn mouse_after_prefix_is_still_a_mouse_event() {
        let mut p = KeyParser::default();
        assert_eq!(
            feed(&mut p, b"\x02\x1b[<0;3;3M"),
            vec![mouse(MouseKind::Press(MouseButton::Left), 2, 2)]
        );
    }

    #[test]
    fn mouse_report_split_right_after_escape_or_bracket_stays_a_mouse_event() {
        let mut p = KeyParser::default();
        assert_eq!(
            feed(&mut p, b"a\x1b"),
            vec![KeyInput::Forward(b"a".to_vec())]
        );
        assert_eq!(
            feed(&mut p, b"[<35;40;12M"),
            vec![mouse(MouseKind::Drag(MouseButton::None), 39, 11)]
        );
        assert_eq!(feed(&mut p, b"\x1b["), vec![]);
        assert_eq!(
            feed(&mut p, b"<0;1;1M"),
            vec![mouse(MouseKind::Press(MouseButton::Left), 0, 0)]
        );
        assert!(!p.has_pending());
    }

    #[test]
    fn a_partial_mouse_report_is_dropped_not_typed_when_flushed() {
        let mut p = KeyParser::default();
        assert_eq!(feed(&mut p, b"\x1b[<0;1"), vec![]);
        assert_eq!(p.flush_pending(), vec![]);
        assert!(!p.has_pending());
        assert_eq!(feed(&mut p, b"\x1b["), vec![]);
        assert_eq!(
            p.flush_pending(),
            vec![KeyInput::Forward(b"\x1b[".to_vec())]
        );
    }

    #[test]
    fn side_buttons_are_not_left_clicks() {
        let mut p = KeyParser::default();
        assert_eq!(feed(&mut p, b"\x1b[<128;5;5M\x1b[<129;5;5M"), vec![]);
    }
}
