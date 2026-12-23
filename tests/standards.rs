//! Coding standards that the compiler alone does not enforce.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// WR-RS-08: this package has no unsafe code at all; what it needs of that lies in
/// `weavr-client`.
#[test]
fn wr_rs_08_there_is_no_unsafe_code() {
    let package = Path::new(env!("CARGO_MANIFEST_DIR"));
    let keyword = concat!("un", "safe");
    let mut files = vec![package.join("build.rs")];
    for folder in ["src", "tests", "examples"] {
        rust_files(&package.join(folder), &mut files);
    }
    for file in files.iter().filter(|f| !f.ends_with("tests/standards.rs")) {
        let text = std::fs::read_to_string(file).unwrap();
        let used = text.match_indices(keyword).any(|(i, _)| {
            let after = text[i + keyword.len()..].chars().next();
            let before = text[..i].chars().next_back();
            matches!(after, Some(' ' | '_' | '{')) && !before.is_some_and(|c| c.is_alphanumeric())
        });
        assert!(!used, "{keyword} used in {}", file.display());
    }
}
