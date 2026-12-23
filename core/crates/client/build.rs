//! Notes which build this is: releases between two version numbers differ only in their commit.

fn main() -> Result<(), std::env::VarError> {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=GITHUB_SHA");
    let version = std::env::var("CARGO_PKG_VERSION")?;
    let build = match std::env::var("GITHUB_SHA") {
        Ok(commit) if commit.len() >= 7 && commit.bytes().all(|b| b.is_ascii_hexdigit()) => {
            format!("{version}+{}", &commit[..7])
        }
        _ => version,
    };
    // Only a release says when it was made: another build would differ each time for nothing.
    let made = if build.contains('+') {
        let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        since.map_or(String::new(), |d| d.as_secs().to_string())
    } else {
        String::new()
    };
    println!("cargo:rustc-env=WEAVR_BUILD={build}");
    println!("cargo:rustc-env=WEAVR_BUILT_AT={made}");
    Ok(())
}
