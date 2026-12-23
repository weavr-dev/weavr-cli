//! A session that ended: what it showed last, printed like any other output.

use std::num::NonZeroU16;

use crate::commands::{Outcome, unexpected};
use crate::ipc::{AttachEvent, AttachReader, SessionView};
use crate::messages::Messages;

/// "api ended (exit code 1)."
pub(super) fn line(m: &Messages, alias: &str, code: Option<i32>) -> String {
    let code = code.map_or_else(|| "?".to_owned(), |c| c.to_string());
    m.fmt("session.ended", &[("alias", alias), ("code", &code)])
}

/// Prints the last screen and how the session ended.
pub(super) async fn print(
    mut reader: AttachReader,
    m: &Messages,
    session: &SessionView,
) -> Outcome {
    let mut size = (80, 24);
    loop {
        match reader.next_event().await.map_err(|e| unexpected(m, e))? {
            AttachEvent::Resized { cols, rows, .. } => size = (cols, rows),
            AttachEvent::Snapshot(bytes) => {
                for row in screen_rows(&bytes, size) {
                    println!("{row}\x1b[m");
                }
            }
            AttachEvent::Output(_) => {}
            AttachEvent::Ended { exit_code, .. } => {
                println!("{}", line(m, &session.alias, exit_code));
                return Ok(());
            }
        }
    }
}

/// The screen's rows with their colours, without the empty ones below. The screen was drawn for
/// a size of its own, so it is not written to this terminal as it is.
fn screen_rows(bytes: &[u8], (cols, rows): (u16, u16)) -> Vec<String> {
    let side = |n| NonZeroU16::new(n).unwrap_or(NonZeroU16::MIN);
    let mut parser = vt100::Parser::new(side(rows), side(cols), 0);
    parser.process(bytes);
    let screen = parser.screen();
    let plain: Vec<String> = screen.rows(0, cols).collect();
    let used = plain.iter().rposition(|row| !row.trim().is_empty());
    let used = used.map_or(0, |last| last + 1);
    screen.rows_formatted(0, cols).take(used).collect()
}

#[cfg(test)]
mod tests {
    use super::screen_rows;

    #[test]
    fn rows_keep_their_place_and_the_empty_end_is_left_out() {
        let rows = screen_rows(b"\x1b[31mhata\x1b[m\r\n\r\nbitti\r\n", (20, 10));
        assert_eq!(rows.len(), 3);
        assert!(rows[0].contains("\x1b[31mhata"), "{:?}", rows[0]);
        assert_eq!((rows[1].as_str(), rows[2].as_str()), ("", "bitti"));
    }
}
