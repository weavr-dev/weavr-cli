//! The help and what is said about a wrong command line, from the message catalogs (WR-UI-08).
//! Clap reads the command line; its own English texts are replaced here before it does.
//!
//! A command's text is `help.cmd.<path>`, with the words of the path separated by dots, and
//! `help.more.<path>` adds to it on the command's own page. An argument's text is
//! `help.arg.<path>.<id>`, or one that several commands share: the path is shortened from its
//! end until the catalog has the text.

use std::ffi::OsString;
use std::io::Write as _;
use std::num::ParseIntError;
use std::process::ExitCode;

use clap::error::{ContextKind, ContextValue, ErrorKind};
use clap::{Arg, CommandFactory, FromArgMatches};

use crate::Cli;
use crate::commands::printable;
use crate::messages::Messages;
use crate::output::aligned;

/// Clap writes this into a usage line and offers no way to change it.
const CLAP_OPTIONS: &str = "[OPTIONS]";

/// The name of the whole command line; none of its commands has it.
const PROGRAM: &str = "weavr";

/// The commands of the first page by what a person wants to do.
const GROUPS: [(&str, &[&str]); 5] = [
    ("help.group.start", &["sessions", "session", "workspace"]),
    ("help.group.agents", &["agents", "ask", "skill", "mcp"]),
    (
        "help.group.team",
        &[
            "grant",
            "grants",
            "revoke",
            "inbox",
            "conversation",
            "teams",
            "team",
        ],
    ),
    (
        "help.group.computer",
        &[
            "login", "logout", "whoami", "status", "devices", "remote", "daemon",
        ],
    ),
    ("help.group.current", &["update"]),
];

/// The command line of `weavr` with the texts of one language.
pub(crate) fn command(m: &Messages) -> clap::Command {
    let mut cmd = Cli::command();
    // Adds what Clap brings itself (`--help`, `help`), so that it gets its text too.
    cmd.build();
    with_texts(cmd, m, &[])
}

/// Reads a command line. When there is nothing to run, the help or what is wrong was printed.
pub(crate) fn read(args: Vec<OsString>, m: &Messages) -> Result<Cli, ExitCode> {
    let mut cmd = command(m);
    if asks_for_the_build(&args) {
        // Nobody may be reading any more here either.
        _ = writeln!(std::io::stdout(), "weavr {}", weavr_client::BUILD);
        return Err(ExitCode::SUCCESS);
    }
    let read = cmd
        .try_get_matches_from_mut(&args)
        .and_then(|mut found| Cli::from_arg_matches_mut(&mut found));
    read.map_err(|e| {
        match e.kind() {
            // Nobody may be reading any more, for example after `| head`.
            ErrorKind::DisplayHelp
            | ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand
            | ErrorKind::DisplayVersion => _ = e.print(),
            _ => eprintln!("{}", problem(&e, m, &cmd, &args)),
        }
        u8::try_from(e.exit_code()).map_or(ExitCode::FAILURE, ExitCode::from)
    })
}

/// `weavr --version --verbose`: what a program is told, for a report.
fn asks_for_the_build(args: &[OsString]) -> bool {
    let mut words: Vec<_> = args.iter().skip(1).filter_map(|a| a.to_str()).collect();
    words.sort_unstable_by_key(|w| *w == "--verbose");
    args.len() == 3 && matches!(words[..], ["--version" | "-V", "--verbose"])
}

/// `path` are the words that lead to `cmd`, without `weavr`.
fn with_texts(cmd: clap::Command, m: &Messages, path: &[String]) -> clap::Command {
    let name = command_name(&cmd, path);
    let mut cmd = cmd
        .about(m.get(&format!("help.cmd.{name}")))
        .subcommand_value_name(m.get("help.value.command"))
        .mut_args(|arg| arg_with_texts(arg, m, path))
        .mut_subcommands(|sub| {
            let mut below = path.to_vec();
            // `help` holds a copy of every command, for `weavr help help ask`: the same texts.
            if sub.get_name() != "help" {
                below.push(sub.get_name().to_owned());
            }
            with_texts(sub, m, &below)
        });
    let usage = match m.find(&format!("help.usage.{name}")) {
        Some(usage) => usage.to_owned(),
        None => {
            let drawn = cmd.render_usage().ansi().to_string();
            without_heading(&drawn).replace(CLAP_OPTIONS, &m.get("help.value.options"))
        }
    };
    let page = page(&cmd, m, &name);
    cmd.override_usage(usage).help_template(page)
}

/// The name under which the catalog has the texts of a command.
fn command_name(cmd: &clap::Command, path: &[String]) -> String {
    match cmd.get_name() {
        "help" => "help".to_owned(),
        _ if path.is_empty() => cmd.get_name().to_owned(),
        _ => path.join("."),
    }
}

/// The key of an argument's text: its own, or else the nearest one it shares.
fn arg_key(m: &Messages, path: &[String], id: &str) -> Option<String> {
    (0..=path.len()).rev().find_map(|words| {
        let key = [&["help.arg".to_owned()], &path[..words], &[id.to_owned()]]
            .concat()
            .join(".");
        m.find(&key).map(|_| key)
    })
}

/// The keys of what stands for an argument's value, `<NAME>`; none for one that takes no value.
fn value_keys(arg: &Arg) -> Vec<String> {
    if !arg.get_action().takes_values() {
        return Vec::new();
    }
    let names = arg.get_value_names().unwrap_or_default();
    let key = |name: &clap::builder::Str| format!("help.value.{}", name.to_lowercase());
    names.iter().map(key).collect()
}

fn arg_with_texts(arg: Arg, m: &Messages, path: &[String]) -> Arg {
    let key = arg_key(m, path, arg.get_id().as_str());
    let names: Vec<String> = value_keys(&arg).iter().map(|key| m.get(key)).collect();
    let arg = arg
        .help(key.map(|key| m.get(&key)).unwrap_or_default())
        // Clap would say it in English; the text says it.
        .hide_default_value(true);
    match names.is_empty() {
        true => arg,
        false => arg.value_names(names),
    }
}

/// The page of one command as a template of Clap: `{…}` is filled in by it.
fn page(cmd: &clap::Command, m: &Messages, name: &str) -> String {
    let style = cmd.get_styles().get_header();
    let heading = |key: &str| format!("{style}{}:{style:#}", m.get(key));
    let mut parts = vec![m.get(&format!("help.cmd.{name}"))];
    parts.extend(m.find(&format!("help.more.{name}")).map(str::to_owned));
    parts.push(format!("{style}{}{style:#} {{usage}}", m.get("help.usage")));
    if name == PROGRAM {
        parts.push(groups(cmd, &heading));
        let examples = aligned(&m.get("help.examples")).replace('\n', "\n  ");
        parts.push(format!("{}\n  {examples}", heading("help.example")));
        // Without a heading: the page has to fit a small window.
        parts.push("{options}".to_owned());
        return parts.join("\n\n");
    }
    if cmd.has_subcommands() {
        parts.push(format!("{}\n{{subcommands}}", heading("help.commands")));
    }
    if cmd.get_positionals().next().is_some() {
        parts.push(format!("{}\n{{positionals}}", heading("help.arguments")));
    }
    if cmd.get_arguments().any(|a| !a.is_positional()) {
        parts.push(format!("{}\n{{options}}", heading("help.options")));
    }
    parts.join("\n\n")
}

/// Every command of the first page under the heading of its group.
fn groups(cmd: &clap::Command, heading: &impl Fn(&str) -> String) -> String {
    let style = cmd.get_styles().get_literal();
    let names = GROUPS.iter().flat_map(|(_, names)| names.iter());
    let wide = names.map(|name| name.len()).max().unwrap_or_default();
    let mut lines = Vec::new();
    for (group, names) in GROUPS {
        lines.push(heading(group));
        for sub in names.iter().filter_map(|name| cmd.find_subcommand(name)) {
            let about = sub.get_about().map(ToString::to_string);
            let name = sub.get_name();
            lines.push(format!(
                "  {style}{name}{style:#}{:gap$}{}",
                "",
                about.unwrap_or_default(),
                gap = wide + 2 - name.len(),
            ));
        }
    }
    lines.join("\n")
}

/// A usage line as Clap draws it, without its "Usage: ".
fn without_heading(usage: &str) -> &str {
    usage.split_once(' ').map_or(usage, |(_, rest)| rest)
}

/// The command a person meant, as far as its words are right, and those words:
/// `weavr team invite`.
fn meant<'a>(cmd: &'a clap::Command, args: &[OsString]) -> (&'a clap::Command, String) {
    let mut at = cmd;
    let mut words = vec![cmd.get_name()];
    for word in args.iter().skip(1).filter_map(|a| a.to_str()) {
        match at.find_subcommand(word) {
            Some(sub) if sub.get_name() != "help" => at = sub,
            _ => break,
        }
        words.push(at.get_name());
    }
    (at, words.join(" "))
}

/// What Clap knows about an error, as text without control characters.
fn detail(e: &clap::Error, kind: ContextKind) -> Option<String> {
    let text = match e.get(kind)? {
        ContextValue::String(one) => one.clone(),
        ContextValue::Strings(several) if !several.is_empty() => several.join(", "),
        _ => return None,
    };
    Some(printable(&text))
}

/// What is wrong with a command line, how it is written, and where to read more (WR-UI-05).
fn problem(e: &clap::Error, m: &Messages, cmd: &clap::Command, args: &[OsString]) -> String {
    let mut said = what_is_wrong(e, m);
    let (cmd, words) = meant(cmd, args);
    if let Some(tip) = tip(e, m, cmd) {
        said = format!("{said} {tip}");
    }
    let usage = cmd.clone().render_usage().to_string();
    let usage = format!("{} {}", m.get("help.usage"), without_heading(&usage));
    let more = m.fmt("help.error.more", &[("command", &words)]);
    format!("{said}\n\n{usage}\n\n{more}")
}

fn what_is_wrong(e: &clap::Error, m: &Messages) -> String {
    let arg = detail(e, ContextKind::InvalidArg);
    let value = detail(e, ContextKind::InvalidValue).unwrap_or_default();
    let about = |key: &str, arg: &str| m.fmt(key, &[("arg", arg), ("value", &value)]);
    let not_a_number = std::error::Error::source(e).is_some_and(|s| s.is::<ParseIntError>());
    match (e.kind(), arg) {
        (ErrorKind::InvalidSubcommand, _) => {
            let given = detail(e, ContextKind::InvalidSubcommand).unwrap_or_default();
            about("help.error.command", &given)
        }
        (ErrorKind::MissingSubcommand, _) => {
            let known = detail(e, ContextKind::ValidSubcommand).unwrap_or_default();
            about("help.error.missing", &known)
        }
        (ErrorKind::MissingRequiredArgument, Some(arg)) => about("help.error.missing", &arg),
        (ErrorKind::UnknownArgument, Some(arg)) if arg.starts_with('-') => {
            about("help.error.option", &arg)
        }
        (ErrorKind::UnknownArgument, Some(arg)) => about("help.error.extra", &arg),
        (ErrorKind::ArgumentConflict, Some(arg)) => match detail(e, ContextKind::PriorArg) {
            Some(other) if other != arg => {
                m.fmt("help.error.conflict", &[("arg", &arg), ("other", &other)])
            }
            _ => about("help.error.twice", &arg),
        },
        (ErrorKind::InvalidValue, Some(arg)) if value.is_empty() => {
            about("help.error.no_value", &arg)
        }
        (ErrorKind::ValueValidation, Some(arg)) if not_a_number => about("help.error.number", &arg),
        (ErrorKind::InvalidValue | ErrorKind::ValueValidation, Some(arg)) => {
            about("help.error.value", &arg)
        }
        (ErrorKind::TooManyValues, Some(arg)) => about("help.error.takes_none", &arg),
        _ => m.get("help.error.other"),
    }
}

/// Words for a command that are nothing like its name.
const OTHER_NAMES: &[(&str, &str)] = &[("share", "grant"), ("unshare", "revoke")];

/// What the person may have meant.
fn tip(e: &clap::Error, m: &Messages, cmd: &clap::Command) -> Option<String> {
    let similar = detail(e, ContextKind::SuggestedSubcommand)
        .or_else(|| detail(e, ContextKind::SuggestedArg))
        .map(|names| names.replace(", ", "', '"))
        .or_else(|| {
            let given = detail(e, ContextKind::InvalidSubcommand)?;
            let (_, name) = OTHER_NAMES.iter().find(|(other, _)| *other == given)?;
            Some((*name).to_owned())
        });
    if let Some(names) = similar {
        return Some(m.fmt("help.error.similar", &[("names", &names)]));
    }
    let ends_in_a_program = cmd.get_positionals().any(Arg::is_last_set);
    if e.kind() == ErrorKind::UnknownArgument && ends_in_a_program {
        return Some(m.get("help.error.as_text"));
    }
    // Clap gives the others only as English sentences: "to pass '…' as a value, use '-- …'" and
    // "'grant --ask' exists".
    let Some(ContextValue::StyledStrs(sentences)) = e.get(ContextKind::Suggested) else {
        return None;
    };
    let sentence = sentences.first()?.to_string();
    if sentence.starts_with("to pass ") {
        return Some(m.get("help.error.as_text"));
    }
    let command = sentence.strip_prefix('\'')?.split('\'').next()?;
    Some(m.fmt("help.error.elsewhere", &[("command", command)]))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use std::collections::BTreeSet;

    use clap::Parser;

    use super::*;

    const LANGUAGES: [&str; 2] = ["en", "tr"];

    fn args(line: &str) -> Vec<OsString> {
        let words = line.split('"').enumerate();
        words
            .flat_map(|(i, part)| match i % 2 {
                0 => part.split_whitespace().map(OsString::from).collect(),
                _ => vec![OsString::from(part)],
            })
            .collect()
    }

    /// Every command below `cmd` with the words that lead to it, itself included. The copies
    /// that `help` holds are left out.
    fn tree(cmd: &clap::Command, path: &[String]) -> Vec<(Vec<String>, clap::Command)> {
        let mut found = vec![(path.to_vec(), cmd.clone())];
        for sub in cmd.get_subcommands() {
            let path = [path, &[sub.get_name().to_owned()]].concat();
            if sub.get_name() == "help" {
                found.push((path, sub.clone()));
            } else {
                found.extend(tree(sub, &path));
            }
        }
        found
    }

    /// Every page of the help: the words that lead to it, and what it shows.
    fn pages(m: &Messages) -> Vec<(String, String)> {
        let whole = tree(&command(m), &[]);
        let shown = |(path, mut cmd): (Vec<String>, clap::Command)| {
            (path.join(" "), cmd.render_help().to_string())
        };
        whole.into_iter().map(shown).collect()
    }

    fn error(line: &str, language: &str) -> String {
        let m = Messages::for_language(language);
        let mut cmd = command(&m);
        let words = args(line);
        let e = cmd.try_get_matches_from_mut(&words).unwrap_err();
        assert_eq!(e.exit_code(), 2, "{line}");
        problem(&e, &m, &cmd, &words)
    }

    /// WR-UI-08: a command, argument or option without a text, and a text nothing shows.
    #[test]
    fn wr_ui_08_every_command_and_option_has_a_text_and_every_text_is_used() {
        let mut plain = Cli::command();
        plain.build();
        for language in LANGUAGES {
            let m = Messages::for_language(language);
            let mut used = BTreeSet::new();
            let mut missing = Vec::new();
            for (path, cmd) in tree(&plain, &[]) {
                let name = command_name(&cmd, &path);
                match m.find(&format!("help.cmd.{name}")) {
                    Some(_) => _ = used.insert(format!("help.cmd.{name}")),
                    None => missing.push(name.clone()),
                }
                used.insert(format!("help.more.{name}"));
                used.insert(format!("help.usage.{name}"));
                for arg in cmd.get_arguments() {
                    // A `///` of several paragraphs would be shown by `--help`, in English.
                    assert!(arg.get_long_help().is_none(), "{name}: {}", arg.get_id());
                    match arg_key(&m, &path, arg.get_id().as_str()) {
                        Some(key) => _ = used.insert(key),
                        None => missing.push(format!("{name}: {}", arg.get_id())),
                    }
                    for key in value_keys(arg) {
                        match m.find(&key) {
                            Some(_) => _ = used.insert(key),
                            None => missing.push(key),
                        }
                    }
                }
            }
            assert!(missing.is_empty(), "{language}, no text: {missing:#?}");
            // The rest is named in this file.
            let source = include_str!("help.rs").split("mod tests").next().unwrap();
            let unused: Vec<&str> = m
                .keys()
                .filter(|k| k.starts_with("help."))
                .filter(|k| !used.contains(*k) && !source.contains(&format!("\"{k}\"")))
                .collect();
            assert!(unused.is_empty(), "{language}, nothing uses: {unused:#?}");
        }
    }

    /// Clap's own "[default: …]" is hidden: the text has to say it.
    #[test]
    fn a_default_value_is_said_in_the_text() {
        let mut plain = Cli::command();
        plain.build();
        let mut checked = 0;
        for (path, cmd) in tree(&plain, &[]) {
            let valued = |a: &&Arg| a.get_action().takes_values();
            for arg in cmd.get_arguments().filter(valued) {
                for default in arg.get_default_values() {
                    for m in LANGUAGES.map(Messages::for_language) {
                        let text = m.get(&arg_key(&m, &path, arg.get_id().as_str()).unwrap());
                        assert!(text.contains(default.to_str().unwrap()), "{text}");
                        checked += 1;
                    }
                }
            }
        }
        assert!(checked > 0);
    }

    #[test]
    fn every_page_is_in_one_language_and_fits_100_columns() {
        for language in LANGUAGES {
            let m = Messages::for_language(language);
            let pages = pages(&m);
            assert!(pages.len() > 60, "{}", pages.len());
            for (path, page) in pages {
                assert!(!page.contains("help."), "a key instead of a text: {page}");
                assert!(!page.contains("[default"), "{page}");
                for line in page.lines() {
                    assert!(line.chars().count() <= 100, "{language} {path}: {line}");
                }
                if language == "tr" {
                    for english in ["Usage", "Options", "OPTIONS", "Command", "Print", "COMMAND"] {
                        assert!(!page.contains(english), "{path}: {english} in {page}");
                    }
                }
            }
        }
    }

    #[test]
    fn the_first_page_shows_every_command_once_on_one_screen() {
        for language in LANGUAGES {
            let m = Messages::for_language(language);
            let cmd = command(&m);
            let page = cmd.clone().render_help().to_string();
            assert!(page.lines().count() <= 40, "{}", page.lines().count());
            for sub in cmd.get_subcommands().filter(|s| s.get_name() != "help") {
                let name = format!("  {} ", sub.get_name());
                let rows = page.lines().filter(|l| l.starts_with(&name)).count();
                assert_eq!(rows, 1, "{name} in {page}");
            }
            for (heading, _) in GROUPS {
                assert!(page.contains(&m.get(heading)), "{heading}");
            }
        }
    }

    #[test]
    fn the_examples_on_the_first_page_are_commands_that_work() {
        for language in LANGUAGES {
            let examples = Messages::for_language(language).get("help.examples");
            assert_eq!(examples.lines().count(), 3);
            for line in examples.lines() {
                let command = line.split('\t').next().unwrap();
                assert!(Cli::try_parse_from(args(command)).is_ok(), "{command}");
            }
        }
    }

    #[test]
    fn pages_in_both_languages() {
        let page = |language: &str, path: &str| {
            let m = Messages::for_language(language);
            let found = pages(&m).into_iter().find(|(p, _)| p == path);
            found.unwrap().1
        };
        let rename = "\
Give a terminal a new name; its id stays the same

Usage: weavr session rename <TERMINAL> <NAME>

Arguments:
  <TERMINAL>  The terminal's name or id, as weavr sessions shows them
  <NAME>      Its new name, without spaces, @ or /

Options:
  -h, --help  Show this help
";
        assert_eq!(page("en", "session rename"), rename);
        let rename = "\
Terminale yeni bir ad ver; kimliği aynı kalır

Kullanım: weavr session rename <TERMİNAL> <AD>

Argümanlar:
  <TERMİNAL>  Terminalin adı ya da kimliği; weavr sessions gösterir
  <AD>        Yeni adı; boşluk, @ ve / olmaz

Seçenekler:
  -h, --help  Bu yardımı göster
";
        assert_eq!(page("tr", "session rename"), rename);
        assert!(page("en", "ask").contains("Usage: weavr ask [OPTIONS] <TERMINAL> <QUESTION>\n"));
        assert!(page("tr", "ask").contains("Kullanım: weavr ask [SEÇENEKLER] <TERMİNAL> <SORU>\n"));
        assert!(page("tr", "team").contains("Kullanım: weavr team <KOMUT>\n"));
        let opens = "Plain `weavr` opens the interface in this folder.";
        assert!(page("en", "").contains(opens));
        assert!(page("tr", "").contains("Yalın `weavr` bu klasörde arayüzü açar."));
    }

    #[test]
    fn help_after_a_command_and_before_it_show_the_same_page() {
        for language in LANGUAGES {
            let m = Messages::for_language(language);
            let shown = |line: &str| {
                let e = command(&m).try_get_matches_from(args(line)).unwrap_err();
                assert_eq!(e.exit_code(), 0, "{line}");
                e.render().to_string()
            };
            let page = shown("weavr team invite --help");
            assert_eq!(shown("weavr team invite -h"), page);
            assert_eq!(shown("weavr help team invite"), page);
            assert_eq!(shown("weavr team help invite"), page);
            assert_eq!(shown("weavr help"), shown("weavr --help"));
            assert!(shown("weavr --version").starts_with("weavr 1."));
        }
    }

    #[test]
    fn the_commit_is_shown_to_whoever_asks_for_it() {
        for line in ["weavr --version --verbose", "weavr --verbose -V"] {
            assert!(asks_for_the_build(&args(line)), "{line}");
        }
        for line in [
            "weavr --version",
            "weavr --verbose",
            "weavr ask --version --verbose",
        ] {
            assert!(!asks_for_the_build(&args(line)), "{line}");
        }
    }

    #[test]
    fn a_wrong_command_line_is_explained_in_both_languages() {
        let cases = [
            (
                "weavr sesions",
                "No such command: 'sesions'. Did you mean 'sessions'",
                "Böyle bir komut yok: 'sesions'. Şunu mu demek istedin: 'sessions'",
            ),
            (
                "weavr share",
                "No such command: 'share'. Did you mean 'grant'?",
                "Böyle bir komut yok: 'share'. Şunu mu demek istedin: 'grant'?",
            ),
            (
                "weavr unshare",
                "No such command: 'unshare'. Did you mean 'revoke'?",
                "Böyle bir komut yok: 'unshare'. Şunu mu demek istedin: 'revoke'?",
            ),
            ("weavr ask api", "Missing: <QUESTION>.", "Eksik: <SORU>."),
            (
                "weavr grant @deniz --ask",
                "Missing: <TERMINAL|--workspace [<FOLDER>]|--everything>.",
                "Eksik: <TERMİNAL|--workspace [<KLASÖR>]|--everything>.",
            ),
            (
                "weavr sessions --jsn",
                "No such option: '--jsn'. Did you mean '--json'?",
                "Böyle bir seçenek yok: '--jsn'. Şunu mu demek istedin: '--json'?",
            ),
            (
                "weavr ask api why --timeout soon",
                "--timeout <SECONDS> takes a whole number, not 'soon'.",
                "--timeout <SANİYE> tam sayı ister; 'soon' olmaz.",
            ),
            (
                "weavr ask api why --timeout",
                "--timeout <SECONDS> needs a value after it.",
                "--timeout <SANİYE> kendisinden sonra bir değer ister.",
            ),
            (
                "weavr update --on --off",
                "--on and --off do not go together.",
                "--on ile --off birlikte kullanılamaz.",
            ),
            (
                "weavr update --on --on",
                "--on can be given only once.",
                "--on yalnızca bir kez yazılabilir.",
            ),
            (
                "weavr session start claude",
                "Not expected here: 'claude'. To pass it on as it is, write -- before it.",
                "Burada beklenmiyor: 'claude'. Olduğu gibi iletmek için önüne -- yaz.",
            ),
            (
                "weavr sessions --json=yes",
                "--json takes no value: 'yes'.",
                "--json değer almaz: 'yes'.",
            ),
        ];
        for (line, english, turkish) in cases {
            for (language, start) in [("en", english), ("tr", turkish)] {
                let said = error(line, language);
                assert!(said.starts_with(start), "{line}: {said}");
                let usage = Messages::for_language(language).get("help.usage");
                let usage = format!("\n\n{usage} weavr");
                assert!(!said.contains("Usage:") || language == "en", "{said}");
                assert!(said.contains(&usage), "{said}");
            }
        }
        let said = error("weavr ask api --why", "en");
        assert!(said.contains("write -- before it"), "{said}");
        let said = error("weavr --ask grant @deniz api", "en");
        assert!(said.contains("It belongs to: weavr grant --ask"), "{said}");
        let said = error("weavr team invit", "en");
        assert!(said.ends_with("More: weavr team --help"), "{said}");
        let said = error("weavr help nosuch", "tr");
        assert!(said.ends_with("Ayrıntı: weavr --help"), "{said}");
    }

    /// The words are new, the reading is not: the same values from the same line.
    #[test]
    fn the_same_command_lines_are_read_as_before() {
        let lines = [
            "weavr",
            "weavr sessions --json",
            "weavr session start --name api --cwd /code -- npm run dev",
            "weavr session describe api --clear",
            "weavr ask @deniz/frontend \"why so?\" --timeout 5",
            "weavr ask api why",
            "weavr grant @deniz api --ask --duration 2h --yes",
            "weavr grant everyone --workspace --capability ask --capability status",
            "weavr revoke --all api",
            "weavr revoke @deniz --workspace shop",
            "weavr team invite @elif --team Web --expires 7d",
            "weavr update --check",
            "weavr daemon run",
        ];
        for line in lines {
            let before = Cli::try_parse_from(args(line)).unwrap();
            for language in LANGUAGES {
                let read = read(args(line), &Messages::for_language(language)).unwrap();
                assert_eq!(format!("{read:?}"), format!("{before:?}"), "{line}");
            }
        }
    }
}
