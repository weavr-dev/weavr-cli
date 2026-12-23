//! The language of the first start: the computer's own, when Weavr has it.

use crate::messages::LANGUAGES;
use crate::paths::StatePaths;
use crate::settings::Settings;

/// What the interface speaks where Weavr lacks the computer's language.
const DEFAULT: &str = "en";

/// The language to open the interface in when nobody chose one: neither `asked`, the value of
/// `WEAVR_LANG`, nor the settings, where it is then kept. `None` when one was chosen, or when
/// `system` cannot say.
pub(crate) fn at_first_start(
    asked: Option<&str>,
    settings: &mut Settings,
    paths: &StatePaths,
    system: impl FnOnce() -> Option<&'static str>,
) -> Option<&'static str> {
    if asked.is_some_and(|language| !language.is_empty()) || settings.language.is_some() {
        return None;
    }
    let found = system()?;
    settings.language = Some(found.to_owned());
    // The interface opens without it too; the next start looks again.
    let _ = settings.save(paths);
    Some(found)
}

/// The language of the first value that is there; the later ones are not looked at.
fn first_of(values: impl IntoIterator<Item = Option<String>>) -> Option<&'static str> {
    let mut there = values
        .into_iter()
        .flatten()
        .filter(|v| !v.trim().is_empty());
    there.next().map(|value| spoken(&value))
}

/// The first language in `tags` that Weavr has. Several are separated as `reg` prints them, by a
/// written `\0`; each is like `tr-TR` or `tr_TR.UTF-8`.
fn spoken(tags: &str) -> &'static str {
    let known = |tag: &str| {
        let language = tag.trim().split(['-', '_', '.', '@']).next()?;
        let mut all = LANGUAGES.iter().map(|(id, _)| *id);
        all.find(|id| id.eq_ignore_ascii_case(language))
    };
    tags.split("\\0").find_map(known).unwrap_or(DEFAULT)
}

/// The data of `value` in what `reg query` printed: the row with its name, its type and its data.
/// Everything else there is in the language of the computer.
#[cfg(any(windows, test))]
fn registry_value(printed: &str, value: &str) -> Option<String> {
    printed.lines().find_map(|line| {
        let mut words = line.split_whitespace();
        let named = words.next()?.eq_ignore_ascii_case(value);
        let typed = words.next()?.starts_with("REG_");
        let data = words.collect::<Vec<_>>().join(" ");
        (named && typed && !data.is_empty()).then_some(data)
    })
}

/// The language of the computer; `None` when it cannot be found out.
#[cfg(not(windows))]
pub(crate) fn of_the_system() -> Option<&'static str> {
    first_of(["LC_ALL", "LC_MESSAGES", "LANG"].map(|name| std::env::var(name).ok()))
}

#[cfg(windows)]
pub(crate) use windows::of_the_system;

#[cfg(windows)]
mod windows {
    use std::io::Read;
    use std::os::windows::process::CommandExt;
    use std::path::PathBuf;
    use std::process::{Command, Stdio};
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    /// Where Windows keeps the language: the one the person chose for its texts, the one it came
    /// with, and the one of dates and numbers.
    const PLACES: [(&str, &str); 3] = [
        (r"HKCU\Control Panel\Desktop", "PreferredUILanguages"),
        (
            r"HKCU\Control Panel\Desktop\MuiCached",
            "MachinePreferredUILanguages",
        ),
        (r"HKCU\Control Panel\International", "LocaleName"),
    ];
    /// For all of them together: the start does not wait longer.
    const LIMIT: Duration = Duration::from_secs(2);
    /// No console window flashes up.
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    /// The language of the computer; `None` when it cannot be found out.
    pub(crate) fn of_the_system() -> Option<&'static str> {
        let until = Instant::now() + LIMIT;
        super::first_of(PLACES.into_iter().map(|(key, value)| {
            let printed = query(key, value, until)?;
            super::registry_value(&printed, value)
        }))
    }

    /// What `reg query` prints about `value`. Reading the registry directly would need `unsafe`
    /// or another dependency.
    fn query(key: &str, value: &str, until: Instant) -> Option<String> {
        let windows = PathBuf::from(std::env::var_os("SystemRoot")?);
        let mut child = Command::new(windows.join("System32").join("reg.exe"))
            .args(["query", key, "/v", value])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .ok()?;
        let mut out = child.stdout.take()?;
        let (tell, told) = mpsc::channel();
        std::thread::spawn(move || {
            let mut printed = Vec::new();
            let _ = out.read_to_end(&mut printed);
            let _ = tell.send(printed);
        });
        let printed = told.recv_timeout(until.saturating_duration_since(Instant::now()));
        // It has said everything, or it takes too long.
        let _ = child.kill();
        let _ = child.wait();
        Some(String::from_utf8_lossy(&printed.ok()?).into_owned())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use super::*;

    /// `reg` prints its headings and errors in the language of Windows.
    fn printed(row: &str) -> String {
        format!("\r\nHKEY_CURRENT_USER\\Control Panel\\Desktop\\MuiCached\r\n    {row}\r\n\r\n")
    }

    #[test]
    fn a_value_is_read_from_its_row_alone() {
        let name = "MachinePreferredUILanguages";
        for (row, wanted) in [
            (
                "MachinePreferredUILanguages    REG_MULTI_SZ    tr-TR",
                Some("tr-TR"),
            ),
            (
                "MachinePreferredUILanguages    REG_MULTI_SZ    de-DE\\0tr-TR",
                Some("de-DE\\0tr-TR"),
            ),
            ("MachinePreferredUILanguages    REG_MULTI_SZ    ", None),
            ("PreferredUILanguages    REG_SZ    tr-TR", None),
            ("(Standard)    REG_SZ    MachinePreferredUILanguages", None),
            ("1 eşleşme bulundu.", None),
        ] {
            let read = registry_value(&printed(row), name);
            assert_eq!(read.as_deref(), wanted, "{row}");
        }
        assert_eq!(registry_value("", name), None);
    }

    #[test]
    fn a_language_is_known_by_its_tag() {
        for (tags, wanted) in [
            ("tr-TR", "tr"),
            ("tr_TR.UTF-8", "tr"),
            ("tr", "tr"),
            ("TR-tr", "tr"),
            ("en-GB", "en"),
            ("de-DE", "en"),
            // Not the language that only begins like it.
            ("trv-TW", "en"),
            ("C", "en"),
            ("C.UTF-8", "en"),
            ("POSIX", "en"),
            // The first of several that Weavr has.
            ("de-DE\\0tr-TR\\0en-US", "tr"),
            ("en-US\\0tr-TR", "en"),
        ] {
            assert_eq!(spoken(tags), wanted, "{tags}");
        }
    }

    #[test]
    fn the_first_place_that_says_something_decides() {
        let some = |text: &str| Some(text.to_owned());
        assert_eq!(first_of([None, some("tr-TR"), some("en-US")]), Some("tr"));
        assert_eq!(first_of([some(""), some("tr-TR")]), Some("tr"));
        assert_eq!(first_of([some("de-DE"), some("tr-TR")]), Some("en"));
        assert_eq!(first_of([None, None]), None);
        // No later place is looked at.
        let places = [some("tr"), None].into_iter().enumerate();
        let looked = places.map(|(i, value)| if i > 0 { panic!("looked") } else { value });
        assert_eq!(first_of(looked), Some("tr"));
    }

    #[test]
    fn it_is_looked_for_once_and_kept() {
        let dir = tempfile::tempdir().unwrap();
        let paths = StatePaths::at(dir.path());
        let never = || -> Option<&'static str> { panic!("looked for") };
        let mut settings = Settings {
            quiet: true,
            ..Settings::default()
        };
        assert_eq!(
            at_first_start(Some("en"), &mut settings, &paths, never),
            None
        );
        // Nobody could say: nothing is kept, and the next start looks again.
        assert_eq!(at_first_start(None, &mut settings, &paths, || None), None);
        assert_eq!(Settings::load(&paths), Settings::default());
        let found = at_first_start(Some(""), &mut settings, &paths, || Some("tr"));
        assert_eq!(found, Some("tr"));
        assert_eq!(Settings::load(&paths), settings);
        assert!(settings.quiet && settings.language.as_deref() == Some("tr"));
        assert_eq!(at_first_start(None, &mut settings, &paths, never), None);
    }

    #[test]
    fn it_is_used_also_when_it_cannot_be_kept() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("file");
        std::fs::write(&file, "").unwrap();
        // No folder can be made there.
        let paths = StatePaths::at(&file.join("state"));
        let mut settings = Settings::default();
        let found = at_first_start(None, &mut settings, &paths, || Some("tr"));
        assert_eq!(found, Some("tr"));
        assert_eq!(settings.language.as_deref(), Some("tr"));
    }

    #[cfg(windows)]
    #[test]
    fn windows_says_its_language_in_time() {
        let start = std::time::Instant::now();
        let found = of_the_system();
        assert!(found.is_none_or(|id| LANGUAGES.iter().any(|(known, _)| *known == id)));
        assert!(start.elapsed() < std::time::Duration::from_secs(10));
    }
}
