//! Session identity (D-2): an id belongs to one process and is never reused.

use std::fmt;

use serde::{Deserialize, Serialize};

const PREFIX: &str = "ses_";
const HEX_LEN: usize = 32;

/// Identity of one session: `ses_` followed by 32 lowercase hex characters (128 random bits).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct SessionId(String);

/// The text is not a session id, or none could be made.
#[derive(Debug, PartialEq, Eq)]
pub enum IdError {
    Malformed,
    Random,
}

impl fmt::Display for IdError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            IdError::Malformed => "not a session id",
            IdError::Random => "the operating system random source failed",
        })
    }
}

impl std::error::Error for IdError {}

impl SessionId {
    pub fn parse(text: &str) -> Result<SessionId, IdError> {
        let hex = text.strip_prefix(PREFIX).ok_or(IdError::Malformed)?;
        let valid =
            hex.len() == HEX_LEN && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
        if valid {
            Ok(SessionId(text.to_owned()))
        } else {
            Err(IdError::Malformed)
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for SessionId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl TryFrom<String> for SessionId {
    type Error = IdError;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        SessionId::parse(&value)
    }
}

impl From<SessionId> for String {
    fn from(id: SessionId) -> String {
        id.0
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;

    #[test]
    fn parse_rejects_wrong_prefix_and_length() {
        let upper = format!("ses_{}", "A".repeat(32));
        let wrong_prefix = format!("sez_{}", "a".repeat(32));
        for text in ["abc", "ses_123", upper.as_str(), wrong_prefix.as_str()] {
            assert_eq!(SessionId::parse(text), Err(IdError::Malformed), "{text}");
        }
        assert!(SessionId::parse(&format!("ses_{}", "0f".repeat(16))).is_ok());
    }
}
