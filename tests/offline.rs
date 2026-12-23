//! AC-2 (WR-PRD-01, WR-ARC-03): `weavr` is a surface of the service on this computer. It reaches
//! no network and holds nothing of the service, however indirectly.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

const NETWORK: &[&str] = &[
    "hyper",
    "reqwest",
    "ureq",
    "h2",
    "rustls",
    "native-tls",
    "openssl",
    "tungstenite",
    "axum",
    "curl",
    "isahc",
    "surf",
];

/// The service's alone (ADR-0014): the service itself, its rules, and what reaches the relay,
/// the secure store, the database or a pseudo terminal.
const THE_CORES: &[&str] = &[
    "weavr-core",
    "weavr-session",
    "weavr-policy",
    "weavr-adapter",
    "weavr-protocol",
    "tokio-tungstenite",
    "keyring",
    "snow",
    "rusqlite",
    "portable-pty",
];

const SOCKET_TYPES: &[&str] = &["TcpStream", "TcpListener", "UdpSocket"];

/// Runs cargo on this package.
fn cargo(args: &[&str]) -> String {
    let out = std::process::Command::new(env!("CARGO"))
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args(args)
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{said}");
    String::from_utf8(out.stdout).unwrap()
}

/// Everything `weavr` is built with on any system, tests left out.
fn built_with() -> BTreeSet<String> {
    let of = ["tree", "-p", "weavr-cli", "-e", "normal", "--target", "all"];
    let tree = cargo(&[&of[..], &["--prefix", "none", "--format", "{p}"]].concat());
    let names = tree.lines().filter_map(|l| l.split_whitespace().next());
    names.map(str::to_owned).collect()
}

#[test]
fn the_command_line_has_no_network_and_nothing_of_the_core() {
    let built = built_with();
    assert!(built.contains("weavr-client"));
    for name in NETWORK.iter().chain(THE_CORES) {
        assert!(!built.contains(*name), "{name} in weavr-cli");
    }
}

/// This package can live in a repository of its own: of ours it needs what surfaces share, in
/// its tests as well.
#[test]
fn it_needs_only_the_client_and_the_types_of_the_core() {
    let read = cargo(&["metadata", "--no-deps", "--format-version", "1"]);
    let read: serde_json::Value = serde_json::from_str(&read).unwrap();
    let packages = read["packages"].as_array().unwrap();
    let ours = packages.iter().find(|p| p["name"] == "weavr-cli").unwrap();
    let needs = ours["dependencies"].as_array().unwrap().iter();
    let names = needs.map(|d| d["name"].as_str().unwrap());
    let of_the_core: BTreeSet<&str> = names.filter(|n| n.starts_with("weavr")).collect();
    assert_eq!(of_the_core, ["weavr-client", "weavr-types"].into());
}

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

#[test]
fn the_sources_stay_inside_and_name_no_socket() {
    let package = Path::new(env!("CARGO_MANIFEST_DIR"));
    let up_and_out = concat!("../", "..");
    let mut files = vec![package.join("build.rs")];
    for folder in ["src", "tests", "examples"] {
        rust_files(&package.join(folder), &mut files);
    }
    assert!(files.len() > 20);
    for file in files {
        let text = std::fs::read_to_string(&file).unwrap();
        let shown = file.display();
        assert!(!text.contains(up_and_out), "{shown} leaves the package");
        if !file.starts_with(package.join("src")) {
            continue;
        }
        for name in SOCKET_TYPES {
            assert!(!text.contains(name), "{name} used in {shown}");
        }
    }
}
