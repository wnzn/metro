//! Release notes file names (`released-<major>.<minor>.<patch>.md`), shared
//! by `build.rs` (which bundles the newest) and the crate's tests.

/// The version of a release notes file name: exactly three numeric
/// components. `None` for any other `released-*.md` name.
pub fn release_version(file: &str) -> Option<[u64; 3]> {
    let version = file.strip_prefix("released-")?.strip_suffix(".md")?;
    let mut parts = version.split('.');
    let mut out = [0; 3];
    for slot in &mut out {
        let part = parts.next()?;
        if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        *slot = part.parse().ok()?;
    }
    parts.next().is_none().then_some(out)
}
