use std::env;
use std::fs;
use std::path::Path;

fn main() {
    let manifest = env::var("CARGO_MANIFEST_DIR").expect("Cargo manifest directory is unavailable");
    let package_version =
        env::var("CARGO_PKG_VERSION").expect("Cargo package version is unavailable");
    let release_file = Path::new(&manifest).join("../../REMUS_VERSION");
    println!("cargo:rerun-if-changed={}", release_file.display());
    let release =
        fs::read_to_string(&release_file).expect("Cannot read shared Remus release version");
    assert!(
        versions_match(&package_version, &release),
        "Native Remus package version must match REMUS_VERSION"
    );
}

fn versions_match(package: &str, release: &str) -> bool {
    !package.is_empty() && package == release.trim()
}

#[cfg(test)]
mod tests {
    use super::versions_match;

    #[test]
    fn rejects_empty_or_mismatched_release_versions() {
        assert!(versions_match("0.1.0-experimental", "0.1.0-experimental\n"));
        assert!(!versions_match("0.1.0", "0.1.0-experimental\n"));
        assert!(!versions_match("", ""));
    }
}
