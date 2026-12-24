//! What a person chose for the interface on this computer (session-4 W-12).

use std::io;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::paths::StatePaths;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub theme: Option<String>,
    /// `en` or `tr`; `WEAVR_LANG` comes before it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    /// No bell when an agent finishes or waits for its owner (`adapter-2` A-6).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub quiet: bool,
    /// No short messages over the panes.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub no_messages: bool,
    /// The left column is hidden.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub no_column: bool,
    /// F1 goes to the programs instead of opening the command list.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub f1_to_programs: bool,
    /// Tools that ended with the service, by their session: the line that offers to go on with
    /// them was put away.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub not_continued: Vec<String>,
    /// What stopped with the service stays stopped until somebody starts it (`adapter-13`).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub stay_stopped: bool,
    /// Closing asks also when nothing would be lost (`session-10`).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub ask_before_closing: bool,
    /// Agents without the Weavr skill are not offered it (`adapter-12`).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub no_skill_offer: bool,
    /// The card of the first run has been seen.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub welcomed: bool,
}

fn file(paths: &StatePaths) -> PathBuf {
    paths.root.join("settings.json")
}

impl Settings {
    /// The saved settings; the defaults when there are none or they cannot be read.
    pub fn load(paths: &StatePaths) -> Settings {
        std::fs::read(file(paths))
            .ok()
            .and_then(|text| serde_json::from_slice(&text).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, paths: &StatePaths) -> io::Result<()> {
        paths.ensure_root()?;
        let text = serde_json::to_vec_pretty(self).map_err(io::Error::other)?;
        std::fs::write(file(paths), text)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn settings_are_kept_and_a_broken_file_gives_the_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let paths = StatePaths::at(dir.path());
        assert_eq!(Settings::load(&paths), Settings::default());
        let chosen = Settings {
            theme: Some("night".into()),
            language: None,
            quiet: true,
            no_messages: true,
            no_column: true,
            f1_to_programs: true,
            not_continued: vec!["ses_1".into()],
            stay_stopped: true,
            ask_before_closing: true,
            no_skill_offer: true,
            welcomed: true,
        };
        chosen.save(&paths).unwrap();
        assert_eq!(Settings::load(&paths), chosen);
        std::fs::write(file(&paths), "{bozuk").unwrap();
        assert_eq!(Settings::load(&paths), Settings::default());
    }
}
