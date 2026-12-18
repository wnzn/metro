//! The folder a job runs in, when its assignment has a chosen one.
//!
//! The server stores the choice and sends it with each job; this runner is
//! the authority on whether it may be used. Before every job it is checked
//! again (`metro_runner_ext::chosen`): an existing absolute directory that is
//! no link and has none in its path, not a filesystem root or the home folder
//! itself, not around or inside a folder this runner keeps for itself, inside
//! the operator's `folder_roots` when set, and not overlapping the folder of
//! any other assignment of this runner. A job that fails any of it fails
//! visibly. It never runs in the default folder instead.
//!
//! The protected folders are the workspace base of a reusable credential
//! (default Space and Chat folders live under it), the runner config file,
//! its skills folder, the task state folder, and the folder this program is
//! installed in: an agent must never be able to write what configures or
//! replaces the runner.

use std::path::{Path, PathBuf};

use metro_runner_ext::chosen::{self, Limits};

use crate::client::Job;
use crate::config::{Config, Credential};
use crate::confine::Workspace;

/// The docker sockets as protected paths: resolved, or with only their
/// folder resolved when the socket doesn't exist (yet).
fn docker_sockets(get: &impl Fn(&str) -> Option<String>) -> Vec<PathBuf> {
    crate::config::docker_socket_candidates(get)
        .into_iter()
        .map(|sock| {
            std::fs::canonicalize(&sock)
                .ok()
                .or_else(|| {
                    let name = sock.file_name()?;
                    let dir = std::fs::canonicalize(sock.parent()?).ok()?;
                    Some(dir.join(name))
                })
                .unwrap_or(sock)
        })
        .collect()
}

pub struct FolderPolicy {
    home: Option<PathBuf>,
    /// The folder of this program, the first protected path.
    data_root: PathBuf,
    protected: Vec<PathBuf>,
    /// Canonical `folder_roots`, if set.
    roots: Option<Vec<PathBuf>>,
}

impl FolderPolicy {
    /// Build the policy for `cfg`. `get` reads the environment (the task state
    /// folder may come from it). Fails, so the runner doesn't start, when
    /// `folder_roots` can't be used.
    pub fn for_config(cfg: &Config, get: impl Fn(&str) -> Option<String>) -> Result<Self, String> {
        let exe = std::env::current_exe()
            .and_then(|e| e.canonicalize())
            .map_err(|e| format!("can't resolve this program's own folder: {}", e.kind()))?;
        let data_root = exe
            .parent()
            .ok_or("this program has no folder")?
            .to_path_buf();
        let mut protected = Vec::new();
        if cfg.credential == Credential::Reusable {
            protected.push(cfg.workspace.clone());
        }
        protected.extend(cfg.runner_config.iter().cloned());
        protected.extend(cfg.caps.skills_dir.iter().cloned());
        // Best effort: when no state folder can be named, background tasks
        // are off and there is nothing to protect.
        if let Ok(dir) = crate::tasks::state_dir(cfg, &get) {
            protected.push(std::fs::canonicalize(&dir).unwrap_or(dir));
        }
        // With docker, a chosen folder is bind-mounted into containers: one
        // that holds the daemon's socket would hand the daemon to them. The
        // same sockets the workspace base is checked against are refused
        // (compared resolved, so `/var/run` → `/run` is caught).
        if matches!(cfg.sandbox, crate::config::Sandbox::Docker(_)) {
            protected.extend(docker_sockets(&get));
        }
        let mut policy = FolderPolicy {
            home: Limits::home_from_env(),
            data_root,
            protected,
            roots: None,
        };
        if let Some(roots) = &cfg.folder_roots {
            let canon = chosen::validate_roots(roots, &policy.limits())
                .map_err(|e| format!("{}: {e}", crate::config::env::RUNNER_CONFIG))?;
            policy.roots = Some(canon);
        }
        Ok(policy)
    }

    #[cfg(test)]
    fn protected(&self) -> &[PathBuf] {
        &self.protected
    }

    fn limits(&self) -> Limits<'_> {
        Limits {
            home: self.home.clone(),
            data_root: &self.data_root,
            protected: &self.protected,
            roots: self.roots.as_deref(),
        }
    }

    /// Answer `folder.check` and `folder.list`; `None` for any other job.
    pub fn control(&self, job: &Job) -> Option<(bool, String)> {
        chosen::run_job(&job.tool, &job.arguments, &self.limits())
    }

    /// Open the folder a job carries, after checking it again. `None` when
    /// the job carries none; the caller decides what that means (the default
    /// folder for a Space, a refusal for a Chat).
    pub fn open(&self, job: &Job) -> Option<Result<Workspace, String>> {
        let folder = job.folder.as_deref()?;
        let what = if job.chat { "this Chat" } else { "this Space" };
        let sid = job.space_id.as_deref().unwrap_or_default();
        let others: Vec<(String, PathBuf)> = job
            .others
            .iter()
            .map(|(s, f)| (s.clone(), PathBuf::from(f)))
            .collect();
        let refused = |why: &str| {
            format!(
                "refusing job: the folder chosen for {what} can't be used: {why} Choose \
                 another folder in its settings."
            )
        };
        let stored = Path::new(folder);
        if let Err(r) = chosen::recheck(stored, sid, &self.limits(), &others) {
            return Some(Err(refused(&r.message)));
        }
        let opened = Workspace::open(stored).and_then(|ws| {
            ws.verify_root_path()?;
            Ok(ws)
        });
        Some(opened.map_err(|_| refused("Metro can't open it safely.")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn job(tool: &str, args: serde_json::Value, folder: Option<&Path>, chat: bool) -> Job {
        Job {
            id: "j1".into(),
            tool: tool.into(),
            arguments: args,
            space_id: Some("s-a".into()),
            chat,
            folder: folder.map(|f| f.to_string_lossy().into_owned()),
            others: Vec::new(),
        }
    }

    fn policy(base: &Path, roots: Option<Vec<PathBuf>>) -> FolderPolicy {
        FolderPolicy {
            home: Some(base.join("home")),
            data_root: base.join("bin"),
            protected: vec![base.join("ws"), base.join("cfg.json")],
            roots,
        }
    }

    fn tree() -> (tempfile::TempDir, PathBuf) {
        let d = tempfile::tempdir().unwrap();
        let base = std::fs::canonicalize(d.path()).unwrap();
        for p in ["home/p1", "home/p2", "ws/spaces/s-a", "bin"] {
            std::fs::create_dir_all(base.join(p)).unwrap();
        }
        (d, base)
    }

    #[test]
    fn a_job_without_a_folder_has_nothing_to_open() {
        let (_d, base) = tree();
        let p = policy(&base, None);
        assert!(
            p.open(&job("workspace.list", json!({}), None, false))
                .is_none()
        );
    }

    #[test]
    fn a_chosen_folder_is_checked_again_before_every_job() {
        let (_d, base) = tree();
        let p = policy(&base, None);
        let ok = base.join("home/p1");
        let ws = p
            .open(&job("workspace.list", json!({}), Some(&ok), false))
            .unwrap()
            .unwrap();
        assert_eq!(ws.root_path(), ok);
        // The default Space folder lives under the protected base.
        let default = base.join("ws/spaces/s-a");
        let err = p
            .open(&job("workspace.list", json!({}), Some(&default), false))
            .unwrap()
            .unwrap_err();
        assert!(
            err.contains("can't be used") && err.contains("this Space"),
            "{err}"
        );
        // The home folder itself, a missing folder, and a link are refused.
        for bad in [base.join("home"), base.join("home/nope")] {
            assert!(
                p.open(&job("workspace.list", json!({}), Some(&bad), true))
                    .unwrap()
                    .is_err()
            );
        }
        let link = base.join("home/link");
        std::os::unix::fs::symlink(&ok, &link).unwrap();
        let err = p
            .open(&job("workspace.list", json!({}), Some(&link), true))
            .unwrap()
            .unwrap_err();
        assert!(err.contains("this Chat"), "{err}");
        // Another assignment's folder, even a parent of it.
        let mut j = job("workspace.list", json!({}), Some(&base.join("home")), false);
        j.others = vec![("s-b".into(), ok.to_string_lossy().into_owned())];
        let _ = j;
        let mut j = job("workspace.list", json!({}), Some(&ok), false);
        j.others = vec![(
            "s-b".into(),
            base.join("home/p1").to_string_lossy().into_owned(),
        )];
        assert!(p.open(&j).unwrap().is_err());
        let mut j = job(
            "workspace.list",
            json!({}),
            Some(&base.join("home/p2")),
            false,
        );
        j.others = vec![("s-b".into(), ok.to_string_lossy().into_owned())];
        assert!(p.open(&j).unwrap().is_ok());
    }

    #[test]
    fn with_docker_a_chosen_folder_holding_the_daemon_socket_is_refused() {
        let (_d, base) = tree();
        std::fs::create_dir_all(base.join("run/user")).unwrap();
        std::fs::create_dir_all(base.join("xdg")).unwrap();
        // Not a real socket: only its path matters.
        std::fs::write(base.join("run/docker.sock"), "").unwrap();
        let host = format!("unix://{}", base.join("run/docker.sock").display());
        let xdg = base.join("xdg").to_string_lossy().into_owned();
        let ws = base.join("ws").to_string_lossy().into_owned();
        let env = |docker: bool| {
            let (host, xdg, ws) = (host.clone(), xdg.clone(), ws.clone());
            move |k: &str| -> Option<String> {
                match k {
                    "METRO_RUNNER_TOKEN" => Some("metro_rt_v2_test-credential".into()),
                    "METRO_WORKSPACE" => Some(ws.clone()),
                    "METRO_SANDBOX" if docker => Some("docker".into()),
                    "METRO_SANDBOX_IMAGE" if docker => Some(
                        "img@sha256:0000000000000000000000000000000000000000000000000000000000000000"
                            .into(),
                    ),
                    "DOCKER_HOST" => Some(host.clone()),
                    "XDG_RUNTIME_DIR" => Some(xdg.clone()),
                    _ => None,
                }
            }
        };
        let cfg = Config::from_lookup(env(true)).unwrap();
        let p = FolderPolicy::for_config(&cfg, env(true)).unwrap();
        // Around `DOCKER_HOST`'s socket, and around the rootless one even
        // before it exists.
        for bad in [base.join("run"), base.join("xdg")] {
            let err = p
                .open(&job("workspace.list", json!({}), Some(&bad), false))
                .unwrap()
                .unwrap_err();
            assert!(err.contains("can't be used"), "{bad:?}: {err}");
            let check = job(
                chosen::CHECK_JOB,
                json!({"scope": "s-a", "folder": bad.to_str().unwrap()}),
                None,
                false,
            );
            let (ok, out) = p.control(&check).unwrap();
            assert!(!ok, "{bad:?}: {out}");
        }
        // A sibling of the socket's folder is fine.
        assert!(
            p.open(&job(
                "workspace.list",
                json!({}),
                Some(&base.join("run/user")),
                false
            ))
            .unwrap()
            .is_ok()
        );
        assert!(
            p.protected()
                .contains(&base.join("xdg").join("docker.sock"))
        );
        // Without docker nothing is mounted: the socket isn't protected.
        let cfg = Config::from_lookup(env(false)).unwrap();
        let p = FolderPolicy::for_config(&cfg, env(false)).unwrap();
        assert!(
            p.open(&job(
                "workspace.list",
                json!({}),
                Some(&base.join("run")),
                false
            ))
            .unwrap()
            .is_ok()
        );
    }

    #[test]
    fn folder_roots_apply_to_every_job() {
        let (_d, base) = tree();
        let roots = vec![base.join("home/p1")];
        let p = policy(&base, Some(roots));
        let inside = base.join("home/p1");
        assert!(
            p.open(&job("workspace.list", json!({}), Some(&inside), false))
                .unwrap()
                .is_ok()
        );
        let outside = base.join("home/p2");
        let err = p
            .open(&job("workspace.list", json!({}), Some(&outside), false))
            .unwrap()
            .unwrap_err();
        assert!(err.contains("allows"), "{err}");
    }

    #[test]
    fn the_folder_jobs_are_answered_and_others_are_not() {
        let (_d, base) = tree();
        let p = policy(&base, None);
        let check = job(
            chosen::CHECK_JOB,
            json!({"scope": "s-a", "folder": base.join("home/p1").to_str().unwrap()}),
            None,
            false,
        );
        let (ok, out) = p.control(&check).unwrap();
        assert!(ok, "{out}");
        assert!(
            p.control(&job("workspace.list", json!({}), None, false))
                .is_none()
        );
    }

    #[test]
    fn a_program_installed_inside_the_workspace_only_limits_chosen_folders() {
        // A dedicated runner's workspace is its default folder, and the
        // binary may sit inside it.
        let (_d, base) = tree();
        std::fs::create_dir_all(base.join("ws/bin")).unwrap();
        std::fs::create_dir_all(base.join("ws/proj")).unwrap();
        let p = FolderPolicy {
            home: Some(base.join("home")),
            data_root: base.join("ws/bin"),
            protected: Vec::new(),
            roots: None,
        };
        // No folder in the job: nothing here is involved; the default
        // folder is used.
        assert!(
            p.open(&job("workspace.list", json!({}), None, false))
                .is_none()
        );
        // Chosen folders: around the binary's folder, or it, are refused;
        // a sibling below the workspace is fine.
        for bad in [base.join("ws"), base.join("ws/bin")] {
            assert!(
                p.open(&job("workspace.list", json!({}), Some(&bad), false))
                    .unwrap()
                    .is_err(),
                "{bad:?}"
            );
        }
        assert!(
            p.open(&job(
                "workspace.list",
                json!({}),
                Some(&base.join("ws/proj")),
                false
            ))
            .unwrap()
            .is_ok()
        );
    }
}
