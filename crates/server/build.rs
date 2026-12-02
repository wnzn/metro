//! Lists Metro's docs for `crate::metro_docs`: every `docs/*.md` except
//! [`EXCLUDED`] and older release notes. The newest `released-<version>.md`
//! is chosen here, so a release needs no manual bump.

use std::fmt::Write as _;
use std::path::Path;

/// `docs/` files never bundled: verification records, and source builds
/// (user docs never ask anyone to compile). packaging/ci_changes.py lists
/// the same files as not needing Rust CI; packaging/test_ci_changes.py
/// reads this list and checks they agree.
const EXCLUDED: &[&str] = &["acceptance.md", "development.md"];

#[path = "src/metro_docs/release_name.rs"]
mod release_name;
use release_name::release_version as version;

fn main() {
    let manifest = std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR");
    let dir = Path::new(&manifest).join("../../docs");
    // A directory: Cargo reruns when anything in it changes. Watching only
    // the bundled files would skip edits to excluded ones, but Cargo checks
    // a directory by the newest mtime of everything inside it, never by the
    // directory's own entries, so a new docs/*.md would go unnoticed.
    println!("cargo::rerun-if-changed={}", dir.display());
    let entries = std::fs::read_dir(&dir).unwrap_or_else(|e| {
        panic!(
            "metro-server compiles Metro's docs from {} ({e}); copy docs/ into the build",
            dir.display()
        )
    });
    let mut files: Vec<String> = entries
        .map(|e| {
            e.expect("reading docs/")
                .file_name()
                .into_string()
                .expect("UTF-8 file name")
        })
        .filter(|f| f.ends_with(".md"))
        .collect();
    files.sort();
    let releases: Vec<&String> = files
        .iter()
        .filter(|f| f.starts_with("released-"))
        .collect();
    for f in &releases {
        assert!(
            version(f).is_some(),
            "docs/{f}: release notes must be named released-<major>.<minor>.<patch>.md \
             (three numbers without leading zeros, e.g. released-0.7.3.md); rename it or move it out of docs/"
        );
    }
    let newest = releases
        .iter()
        .max_by_key(|f| version(f))
        .expect("docs/ has no released-<version>.md")
        .to_string();
    // Release candidates can have draft notes before a release exists.
    let newest_is_draft = std::fs::read_to_string(dir.join(&newest))
        .unwrap_or_else(|e| panic!("reading docs/{newest}: {e}"))
        .lines()
        .next()
        .is_some_and(|title| title.ends_with("(draft)"));

    let mut out = String::new();
    writeln!(
        out,
        "/// The newest release notes (possibly draft), the only `released-*.md` bundled."
    )
    .unwrap();
    writeln!(out, "pub const RELEASE_NOTES: &str = {newest:?};").unwrap();
    writeln!(out, "/// `docs/` files deliberately not bundled.").unwrap();
    writeln!(out, "pub const EXCLUDED: &[&str] = &{EXCLUDED:?};").unwrap();
    writeln!(out, "const DOCS: &[Doc] = &[").unwrap();
    for f in &files {
        if EXCLUDED.contains(&f.as_str()) || (f.starts_with("released-") && *f != newest) {
            continue;
        }
        let status = if *f == newest {
            format!("ReleaseNotes {{ draft: {newest_is_draft} }}")
        } else if f == "next-source.md" {
            "Unreleased".to_owned()
        } else {
            "Current".to_owned()
        };
        let path = dir.join(f);
        let path = path.to_str().expect("UTF-8 path");
        writeln!(
            out,
            "    Doc {{ file: {f:?}, status: Status::{status}, text: include_str!({path:?}) }},"
        )
        .unwrap();
    }
    writeln!(out, "];").unwrap();
    let dest = Path::new(&std::env::var("OUT_DIR").expect("OUT_DIR")).join("metro_docs_list.rs");
    std::fs::write(dest, out).expect("writing metro_docs_list.rs");
}
