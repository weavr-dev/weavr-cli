//! User-facing text, from a catalog per language (WR-UI-08). `WEAVR_LANG=tr` selects Turkish;
//! English is the default (K-14).

use std::collections::BTreeMap;

use crate::paths::StatePaths;
use crate::settings::Settings;

const EN: &str = include_str!("../messages/en.json");
const TR: &str = include_str!("../messages/tr.json");

/// Languages with a catalog, each under its own name.
pub const LANGUAGES: [(&str, &str); 2] = [("en", "English"), ("tr", "Türkçe")];

#[derive(Debug, Clone)]
pub struct Messages {
    language: &'static str,
    map: BTreeMap<String, String>,
}

fn parse(source: &str) -> BTreeMap<String, String> {
    serde_json::from_str(source).unwrap_or_default()
}

impl Messages {
    /// The language of `WEAVR_LANG`, or else the one in the settings: chosen there, or found
    /// when the interface was first opened (`language`).
    pub fn load() -> Messages {
        let chosen = || Settings::load(&StatePaths::resolve().ok()?).language;
        let lang = std::env::var("WEAVR_LANG")
            .ok()
            .filter(|l| !l.is_empty())
            .or_else(chosen);
        Messages::for_language(&lang.unwrap_or_default())
    }

    pub fn for_language(lang: &str) -> Messages {
        let (language, source) = if lang.eq_ignore_ascii_case("tr") {
            ("tr", TR)
        } else {
            ("en", EN)
        };
        Messages {
            language,
            map: parse(source),
        }
    }

    pub fn language(&self) -> &'static str {
        self.language
    }

    /// The text for `key`; the key itself if the catalog lacks it.
    pub fn get(&self, key: &str) -> String {
        self.find(key).unwrap_or(key).to_owned()
    }

    /// The text for `key`, if the catalog has it.
    pub fn find(&self, key: &str) -> Option<&str> {
        self.map.get(key).map(String::as_str)
    }

    #[cfg(test)]
    pub(crate) fn keys(&self) -> impl Iterator<Item = &str> {
        self.map.keys().map(String::as_str)
    }

    /// The text for `key` with each `{name}` replaced.
    pub fn fmt(&self, key: &str, args: &[(&str, &str)]) -> String {
        args.iter().fold(self.get(key), |text, (name, value)| {
            text.replace(&format!("{{{name}}}"), value)
        })
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use super::*;

    #[test]
    fn catalogs_have_same_keys() {
        let en: Vec<String> = parse(EN).into_keys().collect();
        let tr: Vec<String> = parse(TR).into_keys().collect();
        assert!(!en.is_empty());
        assert_eq!(en, tr);
    }

    #[test]
    fn catalogs_use_the_same_placeholders() {
        let placeholders = |s: &str| {
            let mut found: Vec<String> = s
                .split('{')
                .skip(1)
                .filter_map(|p| p.split('}').next())
                .map(str::to_owned)
                .collect();
            found.sort();
            found
        };
        let (en, tr) = (parse(EN), parse(TR));
        for (key, text) in &en {
            assert_eq!(
                placeholders(text),
                placeholders(tr.get(key).map_or("", String::as_str)),
                "{key}"
            );
        }
    }

    /// What the interface shows is called a terminal, and it is ended, not terminated (glossary:
    /// a session is the process behind it). Commands keep the words they are typed with.
    #[test]
    fn the_interface_speaks_of_terminals() {
        let on_screen = |key: &str| {
            let words = key.starts_with("tui.words.");
            let others = [
                "ask.",
                "request_state.",
                "inbox_state.",
                "inbox.why.",
                "capability.",
            ];
            let shown = others.iter().any(|start| key.starts_with(start));
            let both = [
                "team.joined",
                "team.sessions_none",
                "notice.lost",
                "login.done",
                "login.logged_out",
                "status.disconnected",
                "error.grant_invalid",
                "error.grant_server_old",
                "error.no_agent",
                "error.not_found",
                "error.older_service",
                "error.refused_from_session",
                "error.remote_ambiguous",
                "error.remote_target",
                "error.workspace_unknown",
            ];
            !words && (shown || key.starts_with("tui.") || both.contains(&key))
        };
        for (catalog, not) in [
            (EN, &["session", "terminate"][..]),
            (TR, &["oturum", "sonlandır"]),
        ] {
            let wrong = parse(catalog).into_iter().filter(|(key, text)| {
                let text = text.to_lowercase().replace("weavr session", "");
                on_screen(key) && not.iter().any(|word| text.contains(word))
            });
            let wrong: Vec<_> = wrong.collect();
            assert!(wrong.is_empty(), "{wrong:#?}");
        }
    }

    #[test]
    fn fmt_replaces_placeholders() {
        let m = Messages::for_language("tr");
        assert_eq!(
            m.fmt("session.started", &[("alias", "api"), ("id", "ses_1")]),
            "api başlatıldı (ses_1)."
        );
        assert_eq!(
            Messages::for_language("en").get("sessions.empty"),
            "No sessions."
        );
        assert_eq!(
            Messages::for_language("xx").get("no.such.key"),
            "no.such.key"
        );
    }
}
