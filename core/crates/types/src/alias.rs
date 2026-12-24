//! Session aliases (§3.2 item 2).

use std::fmt;
use std::path::Path;

use serde::{Deserialize, Serialize};

const MAX_CHARS: usize = 64;

/// A name the owner gives a session. Not unique and not an identity (D-2).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Alias(String);

/// The text cannot be used as an alias.
#[derive(Debug, PartialEq, Eq)]
pub enum AliasError {
    Empty,
    TooLong,
    InvalidCharacter,
}

impl fmt::Display for AliasError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            AliasError::Empty => "an alias cannot be empty",
            AliasError::TooLong => "an alias can have at most 64 characters",
            AliasError::InvalidCharacter => {
                "an alias cannot contain spaces, invisible characters, '@' or '/'"
            }
        })
    }
}

impl std::error::Error for AliasError {}

/// Whether `c` is seen where it stands. Not so control characters, separators of lines,
/// Unicode's format characters (category Cf), which turn, join or hide the letters around them,
/// and others that are drawn as nothing: fillers, and selectors of a variant other than the two
/// that choose between a sign's text and its picture.
pub fn is_shown(c: char) -> bool {
    !c.is_control()
        && !matches!(c,
            '\u{ad}' | '\u{34f}' | '\u{600}'..='\u{605}' | '\u{61c}' | '\u{6dd}' | '\u{70f}'
            | '\u{115f}'..='\u{1160}' | '\u{17b4}'..='\u{17b5}' | '\u{180b}'..='\u{180d}'
            | '\u{180f}' | '\u{3164}' | '\u{fe00}'..='\u{fe0d}' | '\u{ffa0}'
            | '\u{e0100}'..='\u{e01ef}'
            | '\u{890}'..='\u{891}' | '\u{8e2}' | '\u{180e}' | '\u{200b}'..='\u{200f}'
            | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}'
            | '\u{fff9}'..='\u{fffb}' | '\u{110bd}' | '\u{110cd}' | '\u{13430}'..='\u{1343f}'
            | '\u{1bca0}'..='\u{1bca3}' | '\u{1d173}'..='\u{1d17a}' | '\u{e0000}'..='\u{e007f}')
}

/// Text of somebody else as every reader gets it, person or agent: what cannot be seen is not
/// there. Row ends and tabs stay.
pub fn shown_text(text: &str) -> String {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let selects = |c: char| matches!(c, '\u{fe0e}' | '\u{fe0f}');
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        // One selector belongs to the sign before it; a row of them can carry a message.
        let hides = selects(c) && out.chars().next_back().is_none_or(selects);
        if matches!(c, '\n' | '\t') || (is_shown(c) && !hides) {
            out.push(c);
        }
    }
    out
}

/// The name a terminal with the default shell gets when nobody names it.
pub fn default_name() -> Alias {
    Alias::of_program(None)
}

/// Whether an alias may contain `c`.
fn fits(c: char) -> bool {
    is_shown(c) && !c.is_whitespace() && c != '@' && c != '/'
}

impl Alias {
    pub fn new(text: &str) -> Result<Alias, AliasError> {
        if text.is_empty() {
            return Err(AliasError::Empty);
        }
        if text.chars().count() > MAX_CHARS {
            return Err(AliasError::TooLong);
        }
        if !text.chars().all(fits) {
            return Err(AliasError::InvalidCharacter);
        }
        Ok(Alias(text.to_owned()))
    }

    /// A name made from free text such as a tab's: what an alias cannot contain becomes `-`.
    /// `None` if nothing usable is left.
    pub fn from_text(text: &str) -> Option<Alias> {
        let words: Vec<&str> = text.split(|c| !fits(c)).filter(|w| !w.is_empty()).collect();
        let name: String = words.join("-").chars().take(MAX_CHARS).collect();
        Alias::new(&name).ok()
    }

    /// A name saved by an earlier version, whose rules allowed more.
    pub fn from_saved(text: &str) -> Alias {
        Alias::new(text)
            .ok()
            .or_else(|| Alias::from_text(text))
            .unwrap_or_else(Alias::fallback)
    }

    /// This name, or with the first number from 2 on that `taken` does not refuse.
    pub fn free(&self, taken: impl Fn(&str) -> bool) -> Alias {
        if !taken(&self.0) {
            return self.clone();
        }
        let numbered = (2u32..).map(|n| {
            let end = format!("-{n}");
            let kept = self.0.chars().take(MAX_CHARS - end.len());
            kept.collect::<String>() + &end
        });
        let mut free = numbered.filter(|name| !taken(name));
        free.next().map_or_else(|| self.clone(), Alias)
    }

    /// Whether this is `base`, or `base` with a number as [`Alias::free`] adds it.
    pub fn is_numbered(&self, base: &Alias) -> bool {
        self.0.strip_prefix(base.as_str()).is_some_and(|rest| {
            let number = rest.strip_prefix('-').and_then(|n| n.parse::<u32>().ok());
            rest.is_empty() || number.is_some_and(|n| n > 1)
        })
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The name of a session that nobody named (K-5): its program's file name (`cmd`, `bash`),
    /// or the default shell's.
    pub fn of_program(program: Option<&str>) -> Alias {
        let program = program.map(str::to_owned).or_else(|| {
            let var = if cfg!(windows) { "COMSPEC" } else { "SHELL" };
            std::env::var(var).ok()
        });
        program
            .as_deref()
            .and_then(|p| Path::new(p).file_stem())
            .and_then(|stem| Alias::new(&stem.to_string_lossy()).ok())
            .unwrap_or_else(Alias::fallback)
    }

    /// `shell`: used when no other name can be derived. A valid alias by construction.
    pub fn fallback() -> Alias {
        Alias("shell".to_owned())
    }
}

impl fmt::Display for Alias {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl TryFrom<String> for Alias {
    type Error = AliasError;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        Alias::new(&value)
    }
}

impl From<Alias> for String {
    fn from(alias: Alias) -> String {
        alias.0
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn alias_accepts_turkish_letters() {
        assert_eq!(Alias::new("ön-yüz").unwrap().as_str(), "ön-yüz");
        assert_eq!(Alias::new(""), Err(AliasError::Empty));
        assert_eq!(Alias::new("a b"), Err(AliasError::InvalidCharacter));
        assert_eq!(Alias::new("a\u{7}"), Err(AliasError::InvalidCharacter));
        assert_eq!(Alias::new("@deniz/api"), Err(AliasError::InvalidCharacter));
        assert_eq!(
            Alias::new(&"ş".repeat(64))
                .unwrap()
                .as_str()
                .chars()
                .count(),
            64
        );
        assert_eq!(Alias::new(&"a".repeat(65)), Err(AliasError::TooLong));
    }

    /// A name must not turn, hide or join what is written around it.
    #[test]
    fn a_name_has_no_invisible_characters_and_saved_ones_are_cleaned() {
        for hidden in [
            '\u{202e}', '\u{200b}', '\u{2066}', '\u{feff}', '\u{2028}', '\u{ad}',
        ] {
            let name = format!("api{hidden}yedek");
            assert_eq!(Alias::new(&name), Err(AliasError::InvalidCharacter));
            assert_eq!(Alias::from_saved(&name).as_str(), "api-yedek");
        }
        assert_eq!(Alias::from_saved("\u{202e}").as_str(), "shell");
        assert_eq!(Alias::from_saved("ön-yüz").as_str(), "ön-yüz");
    }

    #[test]
    fn text_that_cannot_be_seen_is_taken_out() {
        let tags: String = "push".chars().map(|c| tag(c, 0xe0000)).collect();
        let selectors: String = "push".chars().map(|c| tag(c, 0xe0100)).collect();
        let hidden = format!("Which\u{200b} port?{tags}{selectors}\u{202e}\u{fe01}\u{115f}\u{34f}");
        assert_eq!(shown_text(&hidden), "Which port?");
        assert_eq!(shown_text("a\r\nb\rc\td\u{1b}[2J"), "a\nb\nc\td[2J");
        let kept = "çğü İ şu: 你好 a\u{301} ❤\u{fe0f} 👍🏽 → `x` │";
        assert_eq!(shown_text(kept), kept);
        // One selector belongs to its sign, a row of them is a message.
        assert_eq!(shown_text("❤\u{fe0f}\u{fe0e}\u{fe0f}"), "❤\u{fe0f}");
    }

    fn tag(c: char, from: u32) -> char {
        char::from_u32(from + u32::from(c)).unwrap()
    }
}
