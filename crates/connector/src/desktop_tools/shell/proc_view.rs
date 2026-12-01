//! Read-only Linux process-group inspection. A positive confirmation needs
//! a complete, same-namespace procfs view, not just readable PID paths.

use std::ffi::CString;
use std::fs::File;
use std::io::{self, Read};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::fs::OpenOptionsExt;
use std::time::Instant;

const STAT_CAP: usize = 8192;
const MOUNTINFO_CAP: usize = 1024 * 1024;

fn unknown() -> io::Error {
    io::Error::other("incomplete process view")
}

fn budget(deadline: Instant) -> io::Result<()> {
    if Instant::now() < deadline {
        Ok(())
    } else {
        Err(io::ErrorKind::TimedOut.into())
    }
}

/// All child opens stay on the original mount. `st_dev` or filesystem type
/// alone would miss a bind mount of a different procfs file.
fn open_at(dir: &File, path: &str, flags: i32, deadline: Instant) -> io::Result<File> {
    budget(deadline)?;
    #[repr(C)]
    struct How {
        flags: u64,
        mode: u64,
        resolve: u64,
    }
    let how = How {
        flags: (libc::O_CLOEXEC | libc::O_NONBLOCK | flags) as u64,
        mode: 0,
        // RESOLVE_BENEATH | RESOLVE_NO_SYMLINKS | RESOLVE_NO_XDEV
        resolve: 0x08 | 0x04 | 0x01,
    };
    let path = CString::new(path).map_err(io::Error::other)?;
    // SAFETY: the directory handle, NUL-terminated path and open_how are
    // valid for the call. A successful descriptor is ours.
    let fd = unsafe {
        libc::syscall(
            libc::SYS_openat2,
            dir.as_raw_fd(),
            path.as_ptr(),
            &how,
            size_of::<How>(),
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: newly opened fd, not shared or closed elsewhere.
    let file = unsafe { File::from_raw_fd(fd as i32) };
    budget(deadline)?;
    Ok(file)
}

fn read_record(mut file: File, cap: usize, deadline: Instant) -> io::Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut chunk = [0; 4096];
    loop {
        budget(deadline)?;
        let size = chunk.len().min(cap + 1 - out.len());
        let n = match file.read(&mut chunk[..size]) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            result => result?,
        };
        budget(deadline)?;
        if n == 0 {
            return Ok(out);
        }
        out.extend_from_slice(&chunk[..n]);
        if out.len() > cap {
            return Err(unknown());
        }
    }
}

fn read_at(dir: &File, path: &str, cap: usize, deadline: Instant) -> io::Result<Vec<u8>> {
    read_record(open_at(dir, path, libc::O_RDONLY, deadline)?, cap, deadline)
}

fn vanished(e: &io::Error) -> bool {
    e.kind() == io::ErrorKind::NotFound || e.raw_os_error() == Some(libc::ESRCH)
}

fn pid_stat(root: &File, name: &str, deadline: Instant) -> io::Result<Option<Vec<u8>>> {
    let proc = match open_at(root, name, libc::O_RDONLY | libc::O_DIRECTORY, deadline) {
        Ok(dir) => dir,
        Err(e) if vanished(&e) => return Ok(None),
        Err(e) => return Err(e),
    };
    match read_at(&proc, "stat", STAT_CAP, deadline) {
        Ok(stat) => Ok(Some(stat)),
        // `stat` could be masked or absent in an incomplete view. Skip
        // only if the PID itself also disappeared from the verified root.
        Err(e) if vanished(&e) => {
            match open_at(root, name, libc::O_RDONLY | libc::O_DIRECTORY, deadline) {
                Err(e) if vanished(&e) => Ok(None),
                _ => Err(unknown()),
            }
        }
        Err(e) => Err(e),
    }
}

fn validate_root(root: &File, deadline: Instant) -> io::Result<()> {
    budget(deadline)?;
    // SAFETY: writable storage and an open directory descriptor.
    let mut fs: libc::statfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstatfs(root.as_raw_fd(), &mut fs) } != 0
        || fs.f_type != libc::PROC_SUPER_MAGIC
    {
        return Err(unknown());
    }
    let pid = std::process::id().to_string();
    let mut link = [0u8; 32];
    // SAFETY: the directory, fixed link name and bounded buffer are valid.
    let n = unsafe {
        libc::readlinkat(
            root.as_raw_fd(),
            c"self".as_ptr(),
            link.as_mut_ptr().cast(),
            link.len(),
        )
    };
    budget(deadline)?;
    if n != pid.len() as isize || &link[..pid.len()] != pid.as_bytes() {
        return Err(unknown());
    }
    let own = open_at(root, &pid, libc::O_RDONLY | libc::O_DIRECTORY, deadline)?;
    let status = read_at(&own, "status", STAT_CAP, deadline)?;
    let in_namespace = std::str::from_utf8(&status)
        .ok()
        .and_then(|s| s.lines().find_map(|l| l.strip_prefix("NSpid:")))
        .is_some_and(|ids| ids.trim() == pid);
    if !in_namespace {
        return Err(unknown());
    }
    let fdinfo = read_at(
        &own,
        &format!("fdinfo/{}", root.as_raw_fd()),
        STAT_CAP,
        deadline,
    )?;
    let id = std::str::from_utf8(&fdinfo)
        .ok()
        .and_then(|s| s.lines().find_map(|l| l.strip_prefix("mnt_id:")))
        .ok_or_else(unknown)?
        .trim();
    let mounts = read_at(&own, "mountinfo", MOUNTINFO_CAP, deadline)?;
    let info = std::str::from_utf8(&mounts)
        .ok()
        .and_then(|s| s.lines().find(|l| l.split_whitespace().next() == Some(id)))
        .ok_or_else(unknown)?;
    let (left, right) = info.split_once(" - ").ok_or_else(unknown)?;
    let mut fs = right.split_whitespace();
    if left.split_whitespace().nth(3) != Some("/")
        || fs.next() != Some("proc")
        || !fs.nth(1).is_some_and(|opts| {
            opts.split(',').all(|opt| {
                !opt.starts_with("hidepid") || matches!(opt, "hidepid=0" | "hidepid=off")
            })
        })
    {
        return Err(unknown());
    }
    budget(deadline)
}

fn group_member(stat: &[u8], expected_pid: u32, pg: libc::pid_t) -> Option<(bool, bool)> {
    let (pid, _) = stat.split_at(stat.iter().position(|b| *b == b' ')?);
    if std::str::from_utf8(pid).ok()?.parse::<u32>().ok()? != expected_pid {
        return None;
    }
    let rest = std::str::from_utf8(&stat[stat.iter().rposition(|b| *b == b')')? + 1..]).ok()?;
    let mut fields = rest.split_whitespace();
    let state = fields.next()?;
    let group: libc::pid_t = fields.nth(1)?.parse().ok()?;
    if group != pg {
        return Some((false, false));
    }
    let threads: usize = fields.nth(14)?.parse().ok()?;
    // A zombie thread-group leader can still have live threads.
    Some((
        true,
        !matches!(state, "X" | "x") && (state != "Z" || threads != 1),
    ))
}

pub(super) fn live_group(pg: libc::pid_t, deadline: Instant) -> Option<bool> {
    budget(deadline).ok()?;
    let root = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open("/proc")
        .ok()?;
    validate_root(&root, deadline).ok()?;
    let listing = cap_std::fs::Dir::from_std_file(root.try_clone().ok()?);
    let mut entries = listing.entries().ok()?;
    let mut saw_leader = false;
    loop {
        budget(deadline).ok()?;
        let Some(entry) = entries.next() else { break };
        let name = entry.ok()?.file_name();
        let Some((name, pid)) = name
            .to_str()
            .and_then(|s| s.parse::<u32>().ok().map(|p| (s, p)))
        else {
            continue;
        };
        let Some(stat) = pid_stat(&root, name, deadline).ok()? else {
            continue;
        };
        let (member, live) = group_member(&stat, pid, pg)?;
        if live {
            return Some(true);
        }
        saw_leader |= member && pid == pg as u32;
    }
    // The pinned leader must have been visible in the actual walk.
    validate_root(&root, deadline).ok()?;
    budget(deadline).ok()?;
    saw_leader.then_some(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
    use std::time::Duration;

    #[test]
    fn hidden_or_substituted_stat_is_not_a_disappeared_pid() {
        let t = tempfile::tempdir().unwrap();
        let root = File::open(t.path()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        assert!(pid_stat(&root, "17", deadline).unwrap().is_none());
        let dir = t.path().join("17");
        std::fs::create_dir(&dir).unwrap();
        assert!(pid_stat(&root, "17", deadline).is_err());
        symlink("/dev/null", dir.join("stat")).unwrap();
        assert!(pid_stat(&root, "17", deadline).is_err());
        assert!(validate_root(&root, deadline).is_err());
        assert!(group_member(b"18 (fake) Z 0 17", 17, 17).is_none());
    }

    #[test]
    fn expired_or_oversized_reads_cannot_complete_a_probe() {
        let t = tempfile::tempfile().unwrap();
        t.set_len(64).unwrap();
        assert_eq!(
            read_record(t.try_clone().unwrap(), 8, Instant::now())
                .unwrap_err()
                .kind(),
            io::ErrorKind::TimedOut
        );
        assert!(read_record(t, 8, Instant::now() + Duration::from_secs(1)).is_err());
        assert_eq!(live_group(123, Instant::now()), None);
    }
}
