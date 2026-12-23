//! The folder field of a new workspace: how a typed path is read, Tab completion, and the
//! projects found on this computer that are offered under the field.

use std::collections::{HashSet, VecDeque};
use std::ffi::OsString;
use std::ops::Range;
use std::path::{MAIN_SEPARATOR, Path, PathBuf, is_separator};
use std::time::{Duration, Instant};

use weavr_types::workspace_key;

use super::field::in_sight;

/// The path `text` names: quotes around it are dropped, `~` is the home folder, and a
/// relative one starts from `base`. `None` when nothing is typed.
pub fn expand(text: &str, base: &Path, home: Option<&Path>) -> Option<PathBuf> {
    let text = text.trim().trim_matches('"');
    if text.is_empty() {
        return None;
    }
    Some(match (text.strip_prefix('~'), home) {
        (Some(rest), Some(home)) if rest.is_empty() || rest.starts_with(['/', '\\']) => {
            home.join(rest.trim_start_matches(['/', '\\']))
        }
        _ => base.join(text),
    })
}

/// A name that can be shown in the terminal and typed back.
fn usable(name: OsString) -> Option<String> {
    name.into_string()
        .ok()
        .filter(|n| !n.chars().any(char::is_control))
}

/// What Tab makes of a typed path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Completion {
    /// The new value of the field.
    pub text: String,
    /// When more than one folder fits: each one's name, and the value that names it.
    pub candidates: Vec<(String, String)>,
}

/// Completes the last part of `typed` with the folders that start with it. Hidden folders are
/// offered only once the dot is typed. What stands before the last part is kept as typed.
pub fn complete(typed: &str, base: &Path, home: Option<&Path>) -> Completion {
    let unchanged = |text: &str| Completion {
        text: text.to_owned(),
        candidates: Vec::new(),
    };
    let quote = if typed.starts_with('"') { "\"" } else { "" };
    let path = typed.trim().trim_matches('"');
    if path == "~" {
        return unchanged(&format!("{quote}~{MAIN_SEPARATOR}"));
    }
    let split = path.rfind(is_separator).map_or(0, |i| i + 1);
    let (parent, prefix) = path.split_at(split);
    let folder = expand(parent, base, home).unwrap_or_else(|| base.to_path_buf());
    let Ok(entries) = std::fs::read_dir(folder) else {
        return unchanged(typed);
    };
    let lower = prefix.to_lowercase();
    let folders: Vec<String> = entries
        .filter_map(Result::ok)
        .filter_map(|e| Some((usable(e.file_name())?, e)))
        .filter(|(n, _)| prefix.starts_with('.') || !n.starts_with('.'))
        // Before the look at the disk, so a full folder costs only its matches.
        .filter(|(n, _)| n.to_lowercase().starts_with(&lower))
        // `is_dir` follows links: a link to a folder is a folder here.
        .filter(|(_, e)| e.path().is_dir())
        .map(|(n, _)| n)
        .collect();
    let mut names: Vec<&String> = folders.iter().filter(|n| n.starts_with(prefix)).collect();
    if names.is_empty() {
        names = folders.iter().collect();
    }
    names.sort_by_key(|n| (n.to_lowercase(), (*n).clone()));
    let Some(first) = names.first() else {
        return unchanged(typed);
    };
    let separator = parent.chars().last().unwrap_or(MAIN_SEPARATOR);
    if names.len() == 1 {
        return unchanged(&format!("{quote}{parent}{first}{separator}"));
    }
    let shared = names.iter().skip(1).fold(first.chars().count(), |n, name| {
        let same = first.chars().zip(name.chars());
        n.min(same.take_while(|(a, b)| a == b).count())
    });
    // Never less than what was typed, also when names differ only in case.
    let common: String = if shared < prefix.chars().count() {
        prefix.to_owned()
    } else {
        first.chars().take(shared).collect()
    };
    Completion {
        text: format!("{quote}{parent}{common}"),
        candidates: names
            .iter()
            .map(|n| {
                let value = format!("{quote}{parent}{n}{separator}");
                (format!("{n}{separator}"), value)
            })
            .collect(),
    }
}

/// What a folder holds: the way up and the folders in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Inside {
    /// The part of the field that names the folder, as typed.
    pub of: String,
    /// The folder above it; a drive or the root has none.
    pub up: Option<PathBuf>,
    /// Name and path of each, by name.
    pub folders: Vec<(String, PathBuf)>,
    /// Those of them that are projects.
    pub projects: HashSet<PathBuf>,
}

/// So many folders of one are looked at for what makes them projects.
const LOOKED_AT: usize = 200;

/// Whether `name`, in a folder, makes it a project.
fn marks(name: &str) -> bool {
    MARKERS.contains(&name) || MARKER_ENDINGS.iter().any(|end| name.ends_with(end))
}

fn is_project(folder: &Path) -> bool {
    let entries = std::fs::read_dir(folder).into_iter().flatten();
    let mut names = entries.filter_map(|e| usable(e.ok()?.file_name()));
    names.any(|name| marks(&name))
}

/// The part of `typed` that names a folder, and the start of a name after it.
fn split(typed: &str) -> (&str, &str) {
    let at = typed.rfind(is_separator).map_or(0, |i| i + 1);
    typed.split_at(at)
}

/// Looks into the folder that `of` names.
pub fn look_into(of: &str, base: &Path, home: Option<&Path>) -> Inside {
    let folder = expand(of, base, home).unwrap_or_else(|| base.to_path_buf());
    let is_folder = |entry: &std::fs::DirEntry| match entry.file_type() {
        // A link to a folder is a folder here.
        Ok(kind) if kind.is_symlink() => entry.path().is_dir(),
        kind => kind.is_ok_and(|k| k.is_dir()),
    };
    let mut folders: Vec<(String, PathBuf)> = std::fs::read_dir(&folder)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter(is_folder)
        .filter_map(|e| Some((usable(e.file_name())?, e.path())))
        .collect();
    folders.sort_by_cached_key(|(name, _)| (name.to_lowercase(), name.clone()));
    let started = Instant::now();
    let near = folders.iter().take(LOOKED_AT).map(|(_, path)| path);
    let near = near.take_while(|_| started.elapsed() < MAX_TIME / 4);
    let projects = near.filter(|path| is_project(path)).cloned().collect();
    Inside {
        of: of.to_owned(),
        up: folder.parent().map(Path::to_path_buf),
        folders,
        projects,
    }
}

/// Folders of the home folder where projects usually are, in any case.
const ROOTS: &[&str] = &[
    "projects",
    "dev",
    "code",
    "src",
    "developer",
    "documents",
    "work",
    "workspace",
    "repos",
    // Visual Studio keeps them in `source/repos`.
    "source",
    "git",
];
/// A folder holding one of these is a project.
const MARKERS: &[&str] = &[
    ".git",
    ".hg",
    "Cargo.toml",
    "package.json",
    "pyproject.toml",
    "setup.py",
    "go.mod",
    "pom.xml",
    "build.gradle",
    "build.gradle.kts",
    "CMakeLists.txt",
    "Gemfile",
    "composer.json",
    "mix.exs",
    "deno.json",
    "Package.swift",
    "pubspec.yaml",
];
const MARKER_ENDINGS: &[&str] = &[".sln", ".csproj"];
/// Folders of dependencies and build output; hidden ones are skipped too.
const SKIPPED: &[&str] = &["node_modules", "target", "venv", "vendor", "__pycache__"];
/// How far below a root a project is looked for.
const DEPTH: usize = 3;
/// The search stops here, with what it has: a huge or slow disk must not keep it going.
const MAX_FOLDERS: usize = 5000;
const MAX_TIME: Duration = Duration::from_secs(2);

/// Projects under the usual folders of `home`, nearest the top first, then by name. A project's
/// own folders are not searched, and links below a root are not followed.
fn scan(home: &Path) -> Vec<PathBuf> {
    let started = Instant::now();
    let mut seen = HashSet::new();
    let mut queue: VecDeque<(PathBuf, usize)> = std::fs::read_dir(home)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter(|e| {
            let name = e.file_name().to_string_lossy().to_lowercase();
            ROOTS.contains(&name.as_str()) && e.path().is_dir()
        })
        .map(|e| e.path())
        .filter(|p| seen.insert(std::fs::canonicalize(p).unwrap_or_else(|_| p.clone())))
        .map(|p| (p, 0))
        .collect();
    queue.make_contiguous().sort();
    let mut found: Vec<(usize, String, PathBuf)> = Vec::new();
    let mut read = 0;
    while let Some((folder, depth)) = queue.pop_front() {
        if read == MAX_FOLDERS || started.elapsed() > MAX_TIME {
            break;
        }
        read += 1;
        let Ok(entries) = std::fs::read_dir(&folder) else {
            continue;
        };
        let mut below = Vec::new();
        let mut project = false;
        for entry in entries.filter_map(Result::ok) {
            let Some(name) = usable(entry.file_name()) else {
                continue;
            };
            project |= marks(&name);
            if depth < DEPTH
                && !name.starts_with('.')
                && !SKIPPED.contains(&name.as_str())
                && entry.file_type().is_ok_and(|t| t.is_dir())
            {
                below.push(entry.path());
            }
        }
        // A root that is itself a repository still has the projects in it.
        if project && let Some(name) = folder.file_name().and_then(|n| n.to_str()) {
            found.push((depth.min(1), name.to_lowercase(), folder.clone()));
            if depth > 0 {
                continue;
            }
        }
        below.sort();
        queue.extend(below.into_iter().map(|p| (p, depth + 1)));
    }
    found.sort();
    found.into_iter().map(|(_, _, path)| path).collect()
}

/// What is offered: the `recent` workspaces that are still there, then the projects found.
pub fn projects(home: Option<&Path>, recent: &[PathBuf]) -> Vec<PathBuf> {
    let mut seen = HashSet::new();
    recent
        .iter()
        .filter(|p| p.is_dir() && p.to_str().is_some_and(|s| !s.chars().any(char::is_control)))
        .cloned()
        .chain(home.map(scan).unwrap_or_default())
        .filter(|p| seen.insert(workspace_key(p)))
        .collect()
}

/// What a row under the field stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A click opens it.
    Project,
    /// A click looks into it.
    Folder,
    /// The folder above, `..`.
    Up,
}

/// A row under the field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub kind: Kind,
    pub label: String,
    /// What the field would hold to name it.
    pub value: String,
}

/// The list under the folder field: projects and the folders of the typed path, or what Tab
/// found.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Picker {
    /// What the field held when it opened: not something typed to search for.
    start: String,
    home: Option<PathBuf>,
    /// `None` while they are looked for.
    projects: Option<Vec<PathBuf>>,
    /// The folder last asked for, and what the last answer said is in one.
    asked: Option<String>,
    inside: Option<Inside>,
    pub rows: Vec<Row>,
    /// The rows are what Tab found.
    completing: bool,
    /// The row Enter opens; with none, Enter opens what is typed.
    pub selected: Option<usize>,
    /// The first row to be seen while none is picked.
    top: usize,
}

impl Picker {
    pub fn new(start: &str) -> Picker {
        Picker {
            start: start.to_owned(),
            ..Picker::default()
        }
    }

    pub fn looking(&self) -> bool {
        self.projects.is_none()
    }

    /// Takes the search's result; `typed` is what the field holds by now. A list from Tab, or a
    /// row already picked, stays.
    pub fn found(&mut self, projects: Vec<PathBuf>, home: Option<PathBuf>, typed: &str) {
        self.projects = Some(projects);
        self.home = home;
        // Rows that can be seen do not move away from under the mouse.
        if self.rows.is_empty() {
            self.filter(typed);
        }
    }

    /// Shows the folders Tab found instead of the projects, until the field changes.
    pub fn candidates(&mut self, candidates: Vec<(String, String)>) {
        self.selected = None;
        self.top = 0;
        self.completing = true;
        self.rows = candidates
            .into_iter()
            .map(|(label, value)| Row {
                kind: Kind::Folder,
                label,
                value,
            })
            .collect();
    }

    pub fn step(&mut self, down: bool) {
        let count = self.rows.len();
        self.selected = match self.selected {
            _ if count == 0 => None,
            None => Some(if down { self.top } else { count - 1 }),
            // Past either end is the field again.
            Some(i) if down => Some(i + 1).filter(|i| *i < count),
            Some(i) => i.checked_sub(1),
        };
    }

    pub fn picked(&self) -> Option<&Row> {
        self.rows.get(self.selected?)
    }

    /// The rows that can be seen where `room` fit.
    pub fn in_sight(&self, room: usize) -> Range<usize> {
        match self.selected {
            Some(_) => in_sight(self.rows.len(), self.selected, room),
            None => self.top..self.rows.len().min(self.top + room),
        }
    }

    /// Moves the list, never the choice: the wheel must not change what Enter opens.
    pub fn wheel(&mut self, up: bool, room: usize) {
        if self.selected.is_none() {
            let last = self.rows.len().saturating_sub(room);
            let moved = if up {
                self.top.saturating_sub(3)
            } else {
                self.top + 3
            };
            self.top = moved.min(last);
        }
    }

    /// The folder to look into for what is typed, if it was not asked for yet.
    pub fn wanted(&mut self, typed: &str) -> Option<String> {
        let (of, _) = split(typed);
        if self.asked.as_deref() == Some(of) {
            return None;
        }
        self.asked = Some(of.to_owned());
        self.asked.clone()
    }

    /// Takes what is in a folder; one the field left meanwhile says nothing any more.
    pub fn looked_into(&mut self, inside: Inside, typed: &str) {
        let late = split(typed).0 != inside.of;
        if late {
            return;
        }
        self.inside = Some(inside);
        // While projects are looked for they would push the folders away; they come together.
        if !self.completing && (!self.looking() || typed != self.start) {
            let (selected, top) = (self.selected, self.top);
            self.filter(typed);
            (self.selected, self.top) = (selected, top);
        }
    }

    /// The folders that start with what is typed after the last separator, less the `shown`
    /// projects; hidden ones need the dot. Projects come first, then the way up.
    fn folders(&self, typed: &str, shown: &HashSet<String>) -> Vec<Row> {
        let (of, start) = split(typed);
        let start = start.trim_end_matches('"');
        let Some(inside) = self.inside.as_ref().filter(|i| i.of == of) else {
            return Vec::new();
        };
        let up = inside.up.iter().filter(|_| start.is_empty()).map(|path| {
            let value = path.join("").display().to_string();
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned());
            Row {
                kind: Kind::Up,
                label: format!("..  {}", name.as_ref().unwrap_or(&value)),
                value,
            }
        });
        let separator = of.chars().last().unwrap_or(MAIN_SEPARATOR);
        let lower = start.to_lowercase();
        let below = inside.folders.iter().filter(|(name, path)| {
            name.to_lowercase().starts_with(&lower)
                && (start.starts_with('.') || !name.starts_with('.'))
                && !shown.contains(&workspace_key(path))
        });
        let (projects, others): (Vec<_>, Vec<_>) =
            below.partition(|(_, path)| inside.projects.contains(path));
        let others = others.into_iter().map(|(name, _)| Row {
            kind: Kind::Folder,
            label: format!("{name}{separator}"),
            value: format!("{of}{name}{separator}"),
        });
        let projects = projects.into_iter().map(|(_, path)| self.row(path));
        projects.chain(up).chain(others).collect()
    }

    /// Lists the projects that fit what is typed, the best first, and the folders under them.
    pub fn filter(&mut self, typed: &str) {
        let text = typed.trim().trim_matches('"');
        let query = if typed == self.start {
            ""
        } else {
            text.strip_prefix(self.start.as_str()).unwrap_or(text)
        };
        let query = match (query.strip_prefix('~'), &self.home) {
            (Some(rest), Some(home)) => format!("{}{rest}", home.display()),
            _ => query.to_owned(),
        };
        let query = plain(&query);
        let mut rows: Vec<(u8, &PathBuf)> = self
            .projects
            .iter()
            .flatten()
            .filter_map(|p| Some((rank(p, &query)?, p)))
            .collect();
        rows.sort_by_key(|(rank, _)| *rank);
        let shown = rows.iter().map(|(_, p)| workspace_key(p)).collect();
        let mut rows: Vec<Row> = rows.into_iter().map(|(_, p)| self.row(p)).collect();
        rows.extend(self.folders(typed, &shown));
        self.rows = rows;
        self.top = 0;
        self.completing = false;
        self.selected = None;
    }

    fn row(&self, path: &Path) -> Row {
        let value = path.display().to_string();
        let name = path.file_name().and_then(|n| n.to_str());
        let parent = path.parent().map(|parent| {
            match self.home.as_ref().and_then(|h| parent.strip_prefix(h).ok()) {
                Some(rest) if rest.as_os_str().is_empty() => "~".to_owned(),
                Some(rest) => format!("~{MAIN_SEPARATOR}{}", rest.display()),
                None => parent.display().to_string(),
            }
        });
        let label = match (name, parent) {
            (Some(name), Some(parent)) => format!("{name}  {parent}"),
            _ => value.clone(),
        };
        Row {
            kind: Kind::Project,
            label,
            value,
        }
    }
}

/// For comparing: lower case, and one kind of separator where there are two.
fn plain(text: &str) -> String {
    let text = text.to_lowercase();
    if cfg!(windows) {
        text.replace('\\', "/")
    } else {
        text
    }
}

/// How well `path` fits `query` (lower is better): the start of its name, inside its name,
/// inside its path, or the query's letters in order in its name.
fn rank(path: &Path, query: &str) -> Option<u8> {
    if query.is_empty() {
        return Some(0);
    }
    // With the separator, a completed path still finds its own project.
    let whole = format!("{}/", plain(&path.to_string_lossy()));
    if query.contains('/') {
        return whole.contains(query).then_some(0);
    }
    let name = plain(&path.file_name().unwrap_or_default().to_string_lossy());
    if name.starts_with(query) {
        Some(0)
    } else if name.contains(query) {
        Some(1)
    } else if whole.contains(query) {
        Some(2)
    } else {
        let mut letters = name.chars();
        query.chars().all(|q| letters.any(|c| c == q)).then_some(3)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use super::*;

    fn tree(paths: &[&str]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for path in paths {
            let full = dir.path().join(path);
            if path.ends_with('/') {
                std::fs::create_dir_all(full).unwrap();
            } else {
                std::fs::create_dir_all(full.parent().unwrap()).unwrap();
                std::fs::write(full, "").unwrap();
            }
        }
        dir
    }

    fn done(text: &str) -> Completion {
        Completion {
            text: text.to_owned(),
            candidates: Vec::new(),
        }
    }

    #[test]
    fn tab_completes_one_folder_and_leaves_files_alone() {
        let dir = tree(&["bir iki/", "birfile"]);
        let (base, s) = (dir.path(), MAIN_SEPARATOR);
        assert_eq!(complete("bi", base, None), done(&format!("bir iki{s}")));
        assert_eq!(complete("\"bi", base, None), done(&format!("\"bir iki{s}")));
        assert_eq!(complete("BI", base, None), done(&format!("bir iki{s}")));
        assert_eq!(complete("yok", base, None), done("yok"));
        assert_eq!(complete("yok/x", base, None), done("yok/x"));
        let full = format!("{}{s}bi", base.display());
        let completed = format!("{}{s}bir iki{s}", base.display());
        assert_eq!(complete(&full, Path::new("/"), None), done(&completed));
    }

    #[test]
    fn tab_completes_what_several_folders_share_and_lists_them() {
        let dir = tree(&["proje-şu/", "proje-şa/", "other/"]);
        let found = complete("p", dir.path(), None);
        assert_eq!(found.text, "proje-ş");
        let s = MAIN_SEPARATOR;
        let names: Vec<&str> = found.candidates.iter().map(|c| c.0.as_str()).collect();
        assert_eq!(names, [format!("proje-şa{s}"), format!("proje-şu{s}")]);
        assert_eq!(found.candidates[0].1, format!("proje-şa{s}"));
        assert_eq!(complete("", dir.path(), None).candidates.len(), 3);
    }

    #[test]
    fn tab_keeps_what_was_typed_when_names_differ_in_case() {
        let dir = tree(&["Documents/", "docs/"]);
        let found = complete("DOC", dir.path(), None);
        assert_eq!(found.text, "DOC");
        assert_eq!(found.candidates.len(), 2);
    }

    #[test]
    fn tab_reads_home_and_offers_hidden_folders_after_a_dot() {
        let dir = tree(&["proje/", ".gizli/"]);
        let home = Some(dir.path());
        let base = Path::new("/");
        let s = MAIN_SEPARATOR;
        assert_eq!(complete("~", base, home), done(&format!("~{s}")));
        assert_eq!(complete("~/", base, home), done("~/proje/"));
        assert_eq!(complete("~/.g", base, home), done("~/.gizli/"));
    }

    #[cfg(unix)]
    #[test]
    fn tab_follows_a_link_to_a_folder() {
        let dir = tree(&["asil/"]);
        std::os::unix::fs::symlink(dir.path().join("asil"), dir.path().join("kisayol")).unwrap();
        assert_eq!(complete("kis", dir.path(), None), done("kisayol/"));
    }

    fn scanned(home: &Path) -> Vec<String> {
        scan(home)
            .iter()
            .map(|p| {
                p.strip_prefix(home)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/")
            })
            .collect()
    }

    #[test]
    fn projects_are_found_by_their_markers_under_the_usual_folders() {
        let dir = tree(&[
            "Documents/a/b/derin/.git/",
            "Documents/a/b/c/cok-derin/go.mod",
            "Projects/web/package.json",
            "Projects/web/packages/ic/package.json",
            "Projects/agac/.git",
            "Projects/node_modules/x/package.json",
            "Projects/.gizli/y/Cargo.toml",
            "Projects/duz/readme.txt",
            "dev/app/App.sln",
            "Music/proje/Cargo.toml",
        ]);
        assert_eq!(
            scanned(dir.path()),
            [
                "Projects/agac",
                "dev/app",
                "Documents/a/b/derin",
                "Projects/web"
            ]
        );
    }

    #[test]
    fn a_root_that_is_a_project_is_still_searched() {
        let dir = tree(&["code/.git/", "code/alt/go.mod"]);
        assert_eq!(scanned(dir.path()), ["code", "code/alt"]);
    }

    #[test]
    fn recent_workspaces_come_first_and_only_once() {
        let dir = tree(&["code/a/go.mod", "code/b/go.mod", "eski/"]);
        let at = |p: &str| dir.path().join(p);
        let recent = [at("eski"), at("yok"), at("code").join("b")];
        assert_eq!(
            projects(Some(dir.path()), &recent),
            [at("eski"), at("code").join("b"), at("code").join("a")]
        );
    }

    fn names(picker: &Picker) -> Vec<String> {
        let name = |r: &Row| r.label.split("  ").next().unwrap().to_owned();
        picker.rows.iter().map(name).collect()
    }

    #[test]
    fn the_list_narrows_as_one_types() {
        let mut picker = Picker::new("/h/code/");
        let list = ["/h/code/api", "/h/code/weavr", "/h/other/web-app"];
        let list: Vec<PathBuf> = list.iter().map(PathBuf::from).collect();
        assert!(picker.looking());
        picker.found(list, Some("/h".into()), "/h/code/");
        assert_eq!(names(&picker), ["api", "weavr", "web-app"]);
        assert_eq!(
            picker.rows[0].label.split("  ").nth(1).map(plain),
            Some("~/code".into())
        );
        picker.filter("/h/code/we");
        assert_eq!(names(&picker), ["weavr", "web-app"]);
        picker.filter("ap");
        assert_eq!(names(&picker), ["api", "web-app"]);
        picker.filter("wvr");
        assert_eq!(names(&picker), ["weavr"]);
        picker.filter("~/other/");
        assert_eq!(names(&picker), ["web-app"]);
        picker.filter("~/code/api/");
        assert_eq!(names(&picker), ["api"]);
        picker.filter("");
        assert_eq!(names(&picker).len(), 3);
        picker.filter("yok");
        assert!(picker.rows.is_empty());
    }

    fn inside(of: &str, up: &str, names: &[&str]) -> Inside {
        let folder = |name: &&str| ((*name).to_owned(), Path::new(of).join(name));
        Inside {
            of: of.into(),
            up: Some(up.into()),
            folders: names.iter().map(folder).collect(),
            projects: HashSet::new(),
        }
    }

    #[test]
    fn the_folders_of_the_typed_path_stand_under_the_projects() {
        let mut picker = Picker::new("/h/code/");
        assert_eq!(picker.wanted("/h/code/"), Some("/h/code/".into()));
        assert_eq!(picker.wanted("/h/code/ap"), None, "asked once");
        let here = inside("/h/code/", "/h", &[".git", "api", "docs", "Web"]);
        picker.looked_into(here, "/h/code/");
        assert!(picker.rows.is_empty(), "nothing that would move away");
        picker.found(vec!["/h/code/api".into()], None, "/h/code/");
        let s = MAIN_SEPARATOR;
        // A project is listed once.
        assert_eq!(names(&picker), ["api", "..", "docs/", "Web/"]);
        let kinds: Vec<Kind> = picker.rows.iter().map(|r| r.kind).collect();
        assert_eq!(kinds[..3], [Kind::Project, Kind::Up, Kind::Folder]);
        assert_eq!(picker.rows[1].value, format!("/h{s}"));
        assert_eq!(picker.rows[2].value, "/h/code/docs/");
        picker.filter("/h/code/we");
        assert_eq!(names(&picker), ["Web/"]);
        picker.filter("/h/code/.");
        assert_eq!(names(&picker), [".git/"]);
        // Another folder: nothing of the last one, until its own list comes.
        assert_eq!(picker.wanted("/h/code/docs/"), Some("/h/code/docs/".into()));
        picker.filter("/h/code/docs/");
        assert!(picker.rows.is_empty());
        picker.looked_into(inside("/h/", "/", &["late"]), "/h/code/docs/");
        assert!(picker.rows.is_empty());
        picker.looked_into(inside("/h/code/docs/", "/h/code", &[]), "/h/code/docs/");
        assert_eq!(names(&picker), [".."]);
    }

    #[test]
    fn the_wheel_moves_the_list_and_not_the_choice() {
        let mut picker = Picker::new("/h/");
        picker.found(Vec::new(), None, "/h/");
        let many = ["a", "b", "c", "d", "e", "f"];
        picker.looked_into(inside("/h/", "/", &many), "/h/");
        assert_eq!(picker.in_sight(4), 0..4);
        picker.wheel(false, 4);
        picker.wheel(false, 4);
        assert_eq!((picker.in_sight(4), picker.selected), (3..7, None));
        picker.wheel(true, 4);
        assert_eq!(picker.in_sight(4), 0..4);
    }

    #[test]
    fn a_folder_is_looked_into_without_its_files() {
        let dir = tree(&["b/", "A/x", "file"]);
        let of = format!("{}{MAIN_SEPARATOR}", dir.path().display());
        let found = look_into(&of, Path::new("/"), None);
        let names: Vec<&str> = found.folders.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["A", "b"]);
        assert_eq!(found.up.as_deref(), dir.path().parent());
        assert_eq!(look_into("", dir.path(), None).folders.len(), 2);
        let none = look_into("none/", dir.path(), None);
        assert_eq!(
            (none.folders.len(), none.up.as_deref()),
            (0, Some(dir.path()))
        );
    }

    #[test]
    fn the_choice_starts_on_the_field_and_returns_to_it() {
        let mut picker = Picker::new("");
        picker.step(true);
        assert_eq!(picker.selected, None);
        picker.candidates(vec![("a/".into(), "a/".into()), ("b/".into(), "b/".into())]);
        picker.step(true);
        assert_eq!(picker.picked().map(|r| r.value.as_str()), Some("a/"));
        picker.step(true);
        picker.step(true);
        assert_eq!(picker.picked(), None);
        picker.step(false);
        assert_eq!(picker.picked().map(|r| r.value.as_str()), Some("b/"));
        // Searches that end late do not replace what Tab listed.
        picker.found(vec!["/x".into()], None, "");
        picker.found(vec!["/y".into()], None, "");
        assert_eq!(picker.picked().map(|r| r.value.as_str()), Some("b/"));
    }

    #[test]
    fn a_project_beside_the_open_one_is_opened_and_not_looked_into() {
        let dir = tree(&["web/package.json", "docs/", "api/.git/"]);
        let of = format!("{}{MAIN_SEPARATOR}", dir.path().display());
        let mut picker = Picker::new(&of);
        picker.found(Vec::new(), None, &of);
        picker.looked_into(look_into(&of, Path::new("/"), None), &of);
        let kinds: Vec<(String, Kind)> = names(&picker)
            .into_iter()
            .zip(picker.rows.iter().map(|r| r.kind))
            .collect();
        let row = |name: &str, kind| (name.to_owned(), kind);
        assert_eq!(kinds[0], row("api", Kind::Project));
        assert_eq!(kinds[1], row("web", Kind::Project));
        assert_eq!(kinds[2].1, Kind::Up);
        assert_eq!(
            kinds[3],
            row(&format!("docs{MAIN_SEPARATOR}"), Kind::Folder)
        );
        assert_eq!(picker.rows[1].value, format!("{of}web"));
    }
}
