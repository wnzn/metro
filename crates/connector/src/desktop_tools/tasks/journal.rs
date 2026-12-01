//! Private crash records, one bounded file per task. Legacy aggregate files
//! are read only for recovery/migration; their size never gates new starts.

use super::{LIVE, ProcRecord, StateFile, boot_id, kill_if_same, lock, wire};
use crate::desktop_tools::store::{read_capped, subdir, write_atomic};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io;
use std::path::Path;

pub(in crate::desktop_tools) const DIR: &str = "task-journal-v3";
pub(super) const LEGACY: &str = "tasks-state.json";
const ARCHIVE: &str = "tasks-state.migrated.json";
const PREVIOUS_BOOT: &str = "tasks-state.previous-boot.json";
const LEGACY_CAP: u64 = 4 * 1024 * 1024;
const RECORD_CAP: u64 = 1024;

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Record {
    v: u8,
    instance: String,
    id: String,
    boot_id: Option<String>,
    process: ProcRecord,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Legacy {
    v: u8,
    boot_id: Option<String>,
    instance: Option<String>,
    tasks: Option<Vec<LegacyTask>>,
    instances: Option<Instances>,
}

struct Instances(BTreeMap<String, Vec<LegacyTask>>);

impl<'de> Deserialize<'de> for Instances {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Unique;
        impl<'de> serde::de::Visitor<'de> for Unique {
            type Value = Instances;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a task journal with unique instance ids")
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut map: A,
            ) -> Result<Instances, A::Error> {
                let mut instances = BTreeMap::new();
                while let Some((instance, tasks)) = map.next_entry()? {
                    if instances.insert(instance, tasks).is_some() {
                        return Err(serde::de::Error::custom("duplicate instance id"));
                    }
                }
                Ok(Instances(instances))
            }
        }
        d.deserialize_map(Unique)
    }
}

#[derive(Deserialize)]
struct Version {
    v: u64,
}

fn version(bytes: &[u8], supported: &[u64]) -> io::Result<()> {
    let header: Version = serde_json::from_slice(bytes).map_err(|_| invalid())?;
    if supported.contains(&header.v) {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "unsupported task recovery format",
        ))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LegacyTask {
    id: String,
    pid: i64,
    pgid: i64,
    start_time: u64,
}

#[derive(PartialEq, Eq)]
enum Boot {
    Current,
    Previous,
    Ambiguous,
}

fn boot_kind(record: Option<&str>) -> Boot {
    let Some((record, current)) = record.zip(boot_id()) else {
        return Boot::Ambiguous;
    };
    let valid = |s: &str| {
        s.len() == 36
            && s.bytes().enumerate().all(|(i, c)| {
                if [8, 13, 18, 23].contains(&i) {
                    c == b'-'
                } else {
                    c.is_ascii_hexdigit()
                }
            })
    };
    if !valid(record) || !valid(current) {
        Boot::Ambiguous
    } else if record.eq_ignore_ascii_case(current) {
        Boot::Current
    } else {
        Boot::Previous
    }
}

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid task recovery record")
}

fn name(instance: &str, id: &str) -> io::Result<String> {
    if !wire::valid_instance(instance) || !wire::valid_task_id(id) {
        return Err(invalid());
    }
    Ok(format!("{instance}_{id}.json"))
}

fn valid_process(p: &ProcRecord) -> bool {
    p.pid > 1 && p.pid == p.pgid && i32::try_from(p.pid).is_ok() && p.start_time != 0
}

fn bytes(dir: &File, name: &str, cap: u64) -> io::Result<Option<Vec<u8>>> {
    read_capped(dir, name, cap)?
        .map(|b| b.ok_or_else(invalid))
        .transpose()
}

fn read(dir: &File, file: &str) -> io::Result<Option<Record>> {
    let Some(bytes) = bytes(dir, file, RECORD_CAP)? else {
        return Ok(None);
    };
    version(&bytes, &[3])?;
    let mut record: Record = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
    if record.v != 3
        || name(&record.instance, &record.id)? != file
        || !valid_process(&record.process)
    {
        return Err(invalid());
    }
    if let Some(boot) = &mut record.boot_id {
        boot.make_ascii_lowercase();
    }
    Ok(Some(record))
}

fn sync_directory(dir: &File) -> io::Result<()> {
    #[cfg(unix)]
    {
        let mut opts = cap_primitives::fs::OpenOptions::new();
        opts.read(true);
        // Subdir handles can be O_PATH. Open "." for fsync without using an
        // ambient path or following links.
        cap_primitives::fs::open(dir, Path::new("."), &opts)?.sync_all()?;
    }
    #[cfg(not(unix))]
    let _ = dir;
    Ok(())
}

fn write(dir: &File, r: &Record) -> io::Result<()> {
    let file = name(&r.instance, &r.id)?;
    if let Some(existing) = read(dir, &file)? {
        return if &existing == r {
            Ok(())
        } else {
            Err(invalid())
        };
    }
    let data = serde_json::to_vec(r).map_err(io::Error::other)?;
    if data.len() as u64 > RECORD_CAP || !valid_process(&r.process) {
        return Err(invalid());
    }
    write_atomic(dir, &file, &format!("{file}.tmp"), &data)
}

fn remove(dir: &File, name: &str) -> io::Result<()> {
    match cap_primitives::fs::remove_file(dir, Path::new(name)) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

fn archive(identity: &File, destination: &str) -> io::Result<()> {
    if bytes(identity, destination, LEGACY_CAP)?.is_some() {
        return Err(invalid());
    }
    cap_primitives::fs::rename(
        identity,
        Path::new(LEGACY),
        identity,
        Path::new(destination),
    )?;
    sync_directory(identity)
}

fn migrate(identity: &File, dir: &File) -> io::Result<()> {
    let Some(raw) = bytes(identity, LEGACY, LEGACY_CAP)? else {
        return Ok(()); // No legacy journal.
    };
    version(&raw, &[1, 2])?;
    let old: Legacy = serde_json::from_slice(&raw).map_err(|_| invalid())?;
    let instances = match (old.v, old.instance, old.tasks, old.instances) {
        (1, Some(instance), Some(tasks), None) => BTreeMap::from([(instance, tasks)]),
        (2, None, None, Some(instances)) => instances.0,
        _ => return Err(invalid()), // Unsupported or malformed; preserve bytes.
    };
    let mut records = Vec::new();
    let mut seen = BTreeSet::new();
    for (instance, tasks) in instances {
        if !wire::valid_instance(&instance) {
            return Err(invalid());
        }
        for t in tasks {
            let file = name(&instance, &t.id)?;
            let process = ProcRecord {
                pid: t.pid,
                pgid: t.pgid,
                start_time: t.start_time,
            };
            if !seen.insert(file) || !valid_process(&process) {
                return Err(invalid());
            }
            records.push(Record {
                v: 3,
                instance: instance.clone(),
                id: t.id,
                boot_id: old.boot_id.as_ref().map(|id| id.to_ascii_lowercase()),
                process,
            });
        }
    }
    match boot_kind(old.boot_id.as_deref()) {
        Boot::Previous => return archive(identity, PREVIOUS_BOOT),
        Boot::Ambiguous => return Ok(()), // Leave original bytes in place.
        Boot::Current => {}
    }
    for r in &records {
        write(dir, r)?;
    }
    // Archive the original only once the shards and their directory entry
    // are durable. A failed migration leaves the original under its name.
    sync_directory(dir)?;
    sync_directory(identity)?;
    archive(identity, ARCHIVE)
}

impl StateFile {
    pub(super) fn save(&self, instance: &str, id: &str, process: ProcRecord) -> io::Result<()> {
        let _guard = lock(&self.store_lock);
        let identity = (self.open)(true)?;
        let dir = subdir(&identity, DIR, true)?;
        let boot = boot_id().map(str::to_ascii_lowercase);
        if cfg!(target_os = "linux") && boot_kind(boot.as_deref()) != Boot::Current {
            return Err(io::Error::other("missing Linux boot identity"));
        }
        write(
            &dir,
            &Record {
                v: 3,
                instance: instance.into(),
                id: id.into(),
                boot_id: boot,
                process,
            },
        )?;
        sync_directory(&dir)?;
        sync_directory(&identity)
    }

    /// Remove only our own verified record, after confirming the child
    /// exited. A failed write or an unsupported/corrupt record is preserved.
    pub(super) fn forget(&self, instance: &str, id: &str, process: ProcRecord) -> io::Result<()> {
        let _guard = lock(&self.store_lock);
        let identity = (self.open)(false)?;
        let dir = subdir(&identity, DIR, false)?;
        let file = name(instance, id)?;
        if read(&dir, &file)?.is_some_and(|r| {
            r.process == process
                && match (r.boot_id.as_deref(), boot_id()) {
                    (None, None) => true,
                    (record, Some(_)) => boot_kind(record) == Boot::Current,
                    _ => false,
                }
        }) {
            remove(&dir, &file)?;
            sync_directory(&dir)?;
        }
        Ok(())
    }

    pub(super) fn sweep(&self) -> io::Result<usize> {
        let _guard = lock(&self.store_lock);
        let identity = match (self.open)(false) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(0),
            other => other?,
        };
        let dir = subdir(&identity, DIR, true)?;
        if migrate(&identity, &dir).is_err() {
            eprintln!("metro-desktop: preserved an unreadable or unmigrated task recovery journal");
        }
        let live = lock(&LIVE).clone();
        let mut killed = 0;
        for entry in cap_std::fs::Dir::from_std_file(dir.try_clone()?).entries()? {
            let Ok(entry) = entry else { continue };
            let file = entry.file_name();
            let Some(file) = file.to_str().filter(|s| s.ends_with(".json")) else {
                continue;
            };
            let Ok(Some(r)) = read(&dir, file) else {
                continue;
            }; // Preserve corrupt records.
            if live.contains(&r.instance) {
                continue;
            }
            match boot_kind(r.boot_id.as_deref()) {
                Boot::Current => killed += usize::from(kill_if_same(&r.process)),
                Boot::Previous => {
                    // No process can have survived a verified reboot.
                    remove(&dir, file)?;
                    sync_directory(&dir)?;
                }
                Boot::Ambiguous => {}
            }
            // Keep evidence of possible surviving descendants (including
            // where only the leader could be signalled). No current or
            // ambiguous orphan record is discarded by the sweep.
        }
        Ok(killed)
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use serde_json::json;

    fn identity() -> (tempfile::TempDir, File, StateFile) {
        let t = tempfile::tempdir().unwrap();
        let dir = std::fs::File::open(t.path()).unwrap();
        let handle = dir.try_clone().unwrap();
        let state = StateFile {
            open: std::sync::Arc::new(move |_| handle.try_clone()),
            store_lock: Default::default(),
        };
        (t, dir, state)
    }

    const PROCESS: ProcRecord = ProcRecord {
        pid: 123,
        pgid: 123,
        start_time: 5,
    };

    fn legacy(boot: Option<&str>, instance: &str) -> Vec<u8> {
        serde_json::to_vec(&json!({
            "v":2, "boot_id":boot, "instances": { (instance): [
                {"id":wire::task_id(1), "pid":123, "pgid":123, "start_time":5},
                {"id":wire::task_id(2), "pid":123, "pgid":123, "start_time":5}
            ]}
        }))
        .unwrap()
    }

    #[test]
    fn legacy_formats_are_distinguished_and_never_gate_new_shards() {
        let (t, identity, sf) = identity();
        let dir = subdir(&identity, DIR, true).unwrap();
        let instance = wire::instance_id(10);
        let legacy_path = t.path().join(LEGACY);
        assert!(migrate(&identity, &dir).is_ok()); // Missing.
        for (raw, kind) in [
            (b"{".to_vec(), io::ErrorKind::InvalidData),
            (br#"{"v":99}"#.to_vec(), io::ErrorKind::Unsupported),
            (
                vec![b' '; LEGACY_CAP as usize + 1],
                io::ErrorKind::InvalidData,
            ),
        ] {
            std::fs::write(&legacy_path, &raw).unwrap();
            assert_eq!(migrate(&identity, &dir).unwrap_err().kind(), kind);
            sf.save(&instance, &wire::task_id(30), PROCESS).unwrap();
            assert_eq!(std::fs::read(&legacy_path).unwrap(), raw);
        }
        let ambiguous = legacy(None, &instance);
        std::fs::write(&legacy_path, &ambiguous).unwrap();
        migrate(&identity, &dir).unwrap();
        assert_eq!(std::fs::read(&legacy_path).unwrap(), ambiguous);
        assert!(
            read(&dir, &name(&instance, &wire::task_id(1)).unwrap())
                .unwrap()
                .is_none()
        );

        let old_boot = "00000000-0000-0000-0000-000000000000";
        let previous = legacy(Some(old_boot), &instance);
        std::fs::write(&legacy_path, &previous).unwrap();
        migrate(&identity, &dir).unwrap();
        assert!(!legacy_path.exists());
        assert_eq!(
            std::fs::read(t.path().join(PREVIOUS_BOOT)).unwrap(),
            previous
        );
    }

    #[test]
    fn a_partial_migration_keeps_the_original_and_never_overwrites_a_shard() {
        let (t, identity, sf) = identity();
        let dir = subdir(&identity, DIR, true).unwrap();
        let instance = wire::instance_id(11);
        let original = legacy(boot_id(), &instance);
        let legacy_path = t.path().join(LEGACY);
        std::fs::write(&legacy_path, &original).unwrap();
        let conflict = name(&instance, &wire::task_id(2)).unwrap();
        std::fs::write(t.path().join(DIR).join(&conflict), b"broken").unwrap();
        assert!(migrate(&identity, &dir).is_err());
        assert_eq!(std::fs::read(&legacy_path).unwrap(), original);
        assert_eq!(
            std::fs::read(t.path().join(DIR).join(&conflict)).unwrap(),
            b"broken"
        );
        sf.save(&instance, &wire::task_id(3), PROCESS).unwrap();

        remove(&dir, &conflict).unwrap();
        migrate(&identity, &dir).unwrap();
        assert!(!legacy_path.exists());
        assert_eq!(std::fs::read(t.path().join(ARCHIVE)).unwrap(), original);
        for n in 1..=3 {
            let r = read(&dir, &name(&instance, &wire::task_id(n)).unwrap())
                .unwrap()
                .unwrap();
            assert_eq!(r.process, PROCESS);
        }
    }

    #[test]
    fn mixed_case_current_boot_is_migrated_and_swept_as_current() {
        use std::os::unix::process::CommandExt;

        let (t, identity, sf) = identity();
        let dir = subdir(&identity, DIR, true).unwrap();
        let instance = wire::instance_id(12);
        let id = wire::task_id(1);
        let current = boot_id().unwrap();
        let upper = current.to_ascii_uppercase();
        assert!(boot_kind(Some(&upper)) == Boot::Current);
        std::fs::write(t.path().join(LEGACY), legacy(Some(&upper), &instance)).unwrap();
        migrate(&identity, &dir).unwrap();
        assert!(t.path().join(ARCHIVE).exists());
        assert!(!t.path().join(PREVIOUS_BOOT).exists());

        let mut child = std::process::Command::new("sleep")
            .arg("60")
            .process_group(0)
            .spawn()
            .unwrap();
        let pid = i64::from(child.id());
        let (pgid, start_time) = super::super::proc_identity(pid).unwrap();
        let file = name(&instance, &id).unwrap();
        let path = t.path().join(DIR).join(&file);
        // A preexisting shard can also contain uppercase UUID characters.
        let raw = Record {
            v: 3,
            instance,
            id,
            boot_id: Some(upper),
            process: ProcRecord {
                pid,
                pgid,
                start_time,
            },
        };
        std::fs::write(&path, serde_json::to_vec(&raw).unwrap()).unwrap();
        let can_signal = super::super::pidfd::open(pid as libc::pid_t).is_some_and(|fd| fd.alive());
        let count = sf.sweep().unwrap();
        let survived_as_record = path.exists();
        let _ = child.kill(); // Cleanup even on hosts without pidfds.
        let _ = child.wait();
        assert!(
            survived_as_record,
            "current-boot shards must not be dropped"
        );
        if can_signal {
            assert_eq!(count, 1);
        }
    }
}
