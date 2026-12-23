//! Puts selected text on the system clipboard (session-3 D-1): `clip.exe` on Windows, which
//! needs no new dependency and no `unsafe`; the OSC 52 escape sequence elsewhere.

use std::io;

/// UTF-16LE without a byte-order mark: `clip.exe` recognises it as Unicode, and would keep a
/// byte-order mark as an invisible first character of the copied text.
pub fn utf16(text: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len() * 2);
    for unit in text.encode_utf16() {
        out.extend_from_slice(&unit.to_le_bytes());
    }
    out
}

/// `ESC ] 52 ; c ; <base64> ESC \`: asks the terminal to set its clipboard.
pub fn osc52(text: &str) -> Vec<u8> {
    let mut out = b"\x1b]52;c;".to_vec();
    out.extend(base64(text.as_bytes()).into_bytes());
    out.extend_from_slice(b"\x1b\\");
    out
}

fn base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(char::from(TABLE[(n >> (18 - 6 * i)) as usize & 63]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// Reads UTF-8 text from standard input and puts it on the clipboard exactly as given.
#[cfg(windows)]
const SET_CLIPBOARD: &str = "[Console]::InputEncoding=[Text.Encoding]::UTF8; \
     Set-Clipboard -Value ([Console]::In.ReadToEnd())";

/// Runs `program` with `args`, writes `input` to it and waits for it to succeed.
#[cfg(windows)]
fn feed(program: &str, args: &[&str], input: &[u8]) -> io::Result<()> {
    use std::io::Write;
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};

    /// No console window flashes up.
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(input)?;
    }
    let status = child.wait()?;
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other(format!("{program} exited with {status}")))
    }
}

/// PowerShell's `Set-Clipboard` with UTF-8 input keeps every text exactly. `clip.exe` guesses
/// the encoding of text without a byte-order mark (Chinese-only text comes out garbled) and
/// keeps a byte-order mark as a character, so it is only the fallback where PowerShell is
/// not available.
#[cfg(windows)]
pub fn copy(text: &str) -> io::Result<()> {
    feed(
        "powershell.exe",
        &["-NoProfile", "-NonInteractive", "-Command", SET_CLIPBOARD],
        text.as_bytes(),
    )
    .or_else(|_| feed("clip.exe", &[], &utf16(text)))
}

/// The clipboard's text (F-14). PowerShell prints it in UTF-8 followed by one line break,
/// which is not part of the text.
#[cfg(windows)]
pub fn paste() -> io::Result<String> {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let out = Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "[Console]::OutputEncoding=[Text.Encoding]::UTF8; Get-Clipboard -Raw",
        ])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .output()?;
    if !out.status.success() {
        return Err(io::Error::other("Get-Clipboard failed"));
    }
    let text = String::from_utf8(out.stdout).map_err(io::Error::other)?;
    Ok(text
        .strip_suffix("\r\n")
        .or_else(|| text.strip_suffix('\n'))
        .unwrap_or(&text)
        .to_owned())
}

/// Terminals do not let programs read the clipboard; pasting uses the terminal's own key.
#[cfg(not(windows))]
pub fn paste() -> io::Result<String> {
    Err(io::Error::from(io::ErrorKind::Unsupported))
}

#[cfg(not(windows))]
pub fn copy(text: &str) -> io::Result<()> {
    use std::io::Write;
    let mut out = io::stdout();
    out.write_all(&osc52(text))?;
    out.flush()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use super::*;

    #[test]
    fn clip_exe_gets_utf16_without_a_byte_order_mark() {
        assert_eq!(utf16("aş"), vec![b'a', 0, 0x5f, 0x01]);
    }

    #[test]
    fn osc52_carries_base64_text() {
        assert_eq!(osc52("hi"), b"\x1b]52;c;aGk=\x1b\\".to_vec());
        assert_eq!(base64(b"Man"), "TWFu");
        assert_eq!(base64(b"Ma"), "TWE=");
        assert_eq!(base64("çğ".as_bytes()), "w6fEnw==");
    }

    /// Writes the real clipboard, so it runs only on request:
    /// `cargo test -p weavr-cli --lib clipboard -- --ignored`. The previous text is put back.
    #[cfg(windows)]
    #[test]
    #[ignore = "changes the user's clipboard"]
    fn copy_puts_unicode_text_on_the_windows_clipboard() {
        use std::os::windows::process::CommandExt;
        let read = || {
            let out = std::process::Command::new("powershell.exe")
                .args([
                    "-NoProfile",
                    "-Command",
                    "[Console]::OutputEncoding=[Text.Encoding]::UTF8; Get-Clipboard -Raw",
                ])
                .creation_flags(0x0800_0000)
                .output()
                .unwrap();
            String::from_utf8(out.stdout).unwrap()
        };
        let before = read();
        let texts = [
            "çğüşöı İ\nikinci satır",
            "x",
            "ab",
            "İ",
            "┌──┐\n└──┘",
            "中文测试",
            "🙂 tamam ✅",
        ];
        let mut got = Vec::new();
        for text in texts {
            let copied = copy(text);
            got.push((
                copied.is_ok(),
                read().trim_end_matches(['\r', '\n']).replace("\r\n", "\n"),
            ));
        }
        let restored = before
            .trim_start_matches('\u{feff}')
            .trim_end_matches(['\r', '\n']);
        if !restored.is_empty() {
            let _ = copy(restored);
        }
        let expected: Vec<(bool, String)> = texts.iter().map(|t| (true, (*t).to_owned())).collect();
        copy("yapıştır\nçğ").unwrap();
        let pasted = paste().unwrap();
        if !restored.is_empty() {
            let _ = copy(restored);
        }
        assert_eq!(pasted, "yapıştır\nçğ");
        assert_eq!(got, expected);
    }
}
