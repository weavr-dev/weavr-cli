//! The prefix key (K-9): Ctrl+B, then a command key. Everything else goes to the session.

/// Ctrl+B.
pub const PREFIX: u8 = 0x02;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PrefixAction {
    /// Bytes for the session.
    Forward(Vec<u8>),
    /// Ctrl+B, then `d`.
    Detach,
}

/// Splits raw keyboard bytes into bytes for the session and prefix commands.
#[derive(Debug, Default)]
pub struct PrefixFilter {
    armed: bool,
}

impl PrefixFilter {
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<PrefixAction> {
        let mut actions = Vec::new();
        let mut forward = Vec::new();
        for &byte in bytes {
            if !self.armed {
                if byte == PREFIX {
                    self.armed = true;
                } else {
                    forward.push(byte);
                }
                continue;
            }
            self.armed = false;
            match byte {
                PREFIX => forward.push(PREFIX),
                b'd' => {
                    if !forward.is_empty() {
                        actions.push(PrefixAction::Forward(std::mem::take(&mut forward)));
                    }
                    actions.push(PrefixAction::Detach);
                }
                // Commands of the terminal interface (K-9) mean nothing in a single view.
                _ => {}
            }
        }
        if !forward.is_empty() {
            actions.push(PrefixAction::Forward(forward));
        }
        actions
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use super::*;

    #[test]
    fn prefix_then_d_detaches() {
        let mut f = PrefixFilter::default();
        assert_eq!(
            f.feed(b"ls\x02d"),
            vec![PrefixAction::Forward(b"ls".to_vec()), PrefixAction::Detach]
        );
    }

    #[test]
    fn prefix_twice_forwards_literal_prefix() {
        let mut f = PrefixFilter::default();
        assert_eq!(
            f.feed(&[PREFIX, PREFIX, b'x']),
            vec![PrefixAction::Forward(vec![PREFIX, b'x'])]
        );
    }

    #[test]
    fn prefix_split_across_reads_still_detaches() {
        let mut f = PrefixFilter::default();
        assert_eq!(f.feed(&[PREFIX]), vec![]);
        assert_eq!(f.feed(b"d"), vec![PrefixAction::Detach]);
    }

    #[test]
    fn unknown_key_after_prefix_is_dropped() {
        let mut f = PrefixFilter::default();
        assert_eq!(
            f.feed(b"\x02za"),
            vec![PrefixAction::Forward(b"a".to_vec())]
        );
    }

    #[test]
    fn other_bytes_pass_through_unchanged() {
        let mut f = PrefixFilter::default();
        let text = "çğıöşü\x03\x1b[A".as_bytes();
        assert_eq!(f.feed(text), vec![PrefixAction::Forward(text.to_vec())]);
    }
}
