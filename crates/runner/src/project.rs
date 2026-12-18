//! `project_v1` on this runner: the job's folder as a
//! [`metro_runner_ext::project::ProjectDir`]. Every name is opened with
//! `openat2(RESOLVE_BENEATH | RESOLVE_NO_SYMLINKS)` relative to the open
//! directory ([`Workspace`]'s strict calls), so no link is followed and
//! nothing outside the folder can be named.

use metro_runner_ext::project::{EntryKind, FsError, ProjectDir};

use crate::confine::{ConfineError, Workspace};

/// A plain child name: no separator, not `.` or `..`, no NUL.
fn plain(name: &str) -> Result<&str, FsError> {
    if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\0']) {
        return Err(FsError::Unreadable);
    }
    Ok(name)
}

fn map(e: ConfineError) -> FsError {
    match e {
        ConfineError::NotFound => FsError::Missing,
        // `RESOLVE_NO_SYMLINKS` answers ELOOP on a link.
        ConfineError::Escape => FsError::Link,
        ConfineError::NotADirectory => FsError::NotDir,
        ConfineError::NotAFile => FsError::NotFile,
        _ => FsError::Unreadable,
    }
}

impl ProjectDir for Workspace {
    fn open_dir(&self, name: &str) -> Result<Self, FsError> {
        self.open_dir_strict(plain(name)?).map_err(map)
    }

    fn read_prefix(&self, name: &str, max: usize) -> Result<(Vec<u8>, u64), FsError> {
        self.read_prefix_strict(plain(name)?, max).map_err(map)
    }

    fn entries(&self) -> Result<Vec<(String, EntryKind)>, FsError> {
        let l = self.list(".").map_err(map)?;
        Ok(l.entries
            .into_iter()
            .map(|e| {
                let k = match e.kind {
                    "dir" => EntryKind::Dir,
                    "file" => EntryKind::File,
                    "symlink" => EntryKind::Link,
                    _ => EntryKind::Other,
                };
                (e.name, k)
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn links_and_non_files_map_to_the_shared_errors() {
        let d = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(d.path()).unwrap();
        let o = tempfile::tempdir().unwrap();
        std::fs::write(o.path().join("f"), "x").unwrap();
        std::fs::create_dir(root.join("dir")).unwrap();
        std::fs::write(root.join("file"), "hello").unwrap();
        symlink(o.path().join("f"), root.join("flink")).unwrap();
        symlink(o.path(), root.join("dlink")).unwrap();
        let ws = Workspace::open(&root).unwrap();
        assert_eq!(ws.read_prefix("file", 3).unwrap(), (b"hel".to_vec(), 5));
        assert_eq!(ws.read_prefix("flink", 9).unwrap_err(), FsError::Link);
        assert_eq!(ws.read_prefix("dir", 9).unwrap_err(), FsError::NotFile);
        assert_eq!(ws.read_prefix("none", 9).unwrap_err(), FsError::Missing);
        assert_eq!(ws.open_dir("dlink").unwrap_err(), FsError::Link);
        assert_eq!(ws.open_dir("file").unwrap_err(), FsError::NotDir);
        assert!(ws.open_dir("dir").is_ok());
        for bad in ["..", ".", "", "a/b", "../x"] {
            assert!(ws.open_dir(bad).is_err(), "{bad}");
            assert!(ws.read_prefix(bad, 1).is_err(), "{bad}");
        }
        let mut e = ws.entries().unwrap();
        e.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(
            e,
            [
                ("dir".to_string(), EntryKind::Dir),
                ("dlink".to_string(), EntryKind::Link),
                ("file".to_string(), EntryKind::File),
                ("flink".to_string(), EntryKind::Link),
            ]
        );
    }
}
