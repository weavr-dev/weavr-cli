//! What a session is for, in its owner's words (`session-5`).

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::is_shown;

/// The most characters a description has.
pub const DESCRIPTION_MAX_CHARS: usize = 160;

/// One line that says what a session looks after. It grants nothing and names nothing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Description(String);

/// The text cannot be used as a description.
#[derive(Debug, PartialEq, Eq)]
pub enum DescriptionError {
    Empty,
    TooLong,
    InvalidCharacter,
}

impl fmt::Display for DescriptionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DescriptionError::Empty => f.write_str("a description cannot be empty"),
            DescriptionError::TooLong => write!(
                f,
                "a description can have at most {DESCRIPTION_MAX_CHARS} characters"
            ),
            DescriptionError::InvalidCharacter => {
                f.write_str("a description is one line without invisible characters")
            }
        }
    }
}

impl std::error::Error for DescriptionError {}

impl Description {
    pub fn new(text: &str) -> Result<Description, DescriptionError> {
        let text = text.trim();
        if text.is_empty() {
            return Err(DescriptionError::Empty);
        }
        if text.chars().count() > DESCRIPTION_MAX_CHARS {
            return Err(DescriptionError::TooLong);
        }
        if !text.chars().all(is_shown) {
            return Err(DescriptionError::InvalidCharacter);
        }
        Ok(Description(text.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for Description {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl TryFrom<String> for Description {
    type Error = DescriptionError;

    fn try_from(text: String) -> Result<Description, DescriptionError> {
        Description::new(&text)
    }
}

impl From<Description> for String {
    fn from(description: Description) -> String {
        description.0
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn a_description_is_one_short_visible_line() {
        let of = |text: &str| Description::new(text).map(String::from);
        assert_eq!(
            of("  Ödeme servisine bakar, @elif ile  "),
            Ok("Ödeme servisine bakar, @elif ile".into())
        );
        assert_eq!(of(" "), Err(DescriptionError::Empty));
        assert_eq!(of(&"ö".repeat(160)), Ok("ö".repeat(160)));
        assert_eq!(of(&"ö".repeat(161)), Err(DescriptionError::TooLong));
        for text in ["iki\nsatır", "renk\u{1b}[31m", "ters\u{202e}yazı"] {
            assert_eq!(
                of(text),
                Err(DescriptionError::InvalidCharacter),
                "{text:?}"
            );
        }
    }
}
