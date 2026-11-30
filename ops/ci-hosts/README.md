# CI hosts

Self-hosted GitHub Actions runners for `wnzn/metro`, from 0.6.5 on:

- Linux and macOS jobs (CI and release builds) ran on these hosts in
  0.6.5. Since 0.7.0, only the jobs that gain from a warm cache do:
  `rust`, `containers`, `runner-linux`, `desktop-linux` and the Mac build. The single Linux runner runs them one at a time. `desktop`,
  `packaging` and release.yml's `meta`, `ui` and `assets` moved to GitHub's
  `ubuntu-24.04` so they don't wait in that queue.
- Jobs that need Windows stay on GitHub-hosted `windows-2025`.
- Fork pull requests run only on hosted runners. Workflows must never send a
  fork PR to these labels, because jobs here run with the host user's access.

| Host | Label (only label) | User | Service |
| --- | --- | --- | --- |
| Linux: `services-2`, Debian 13 in a Proxmox LXC | `metro-ci-linux-docker` (runner `metro-ci-linux-docker-services-2`) | `metro-ci`: system user, no sudo, not in `docker`, password locked | `metro-ci-runner.service` (system unit, `User=metro-ci`) |
| Mac (arm64) | `metro-ci-macos-arm64` | `metro-ci` | LaunchDaemon `dev.metro.ci-runner` |

Never print or log a runner token. Write it to a mode-600 file on the host,
and let the script delete it after use.

## Linux

The Linux runner moved from the `debian` workstation to `services-2` in the
0.6.5 release. The old Docker Compose runner (`ops/github-runner`, label
`metro-ci-linux-x64`) is stopped and deregistered there; its files are kept.

### Isolation on services-2: read this first

`services-2` is a **privileged** LXC container (identity uid map, AppArmor
unconfined). Its root is root on the Proxmox host, which also runs every
other container on that node. Jobs run as the unprivileged `metro-ci` with
rootless Docker, so they can't use root's Docker or read `/root`. But **one
local root exploit (kernel or setuid) in a job reaches Proxmox root**, and
with it pihole, pocketid and every other service on the node. Jobs can also
reach the LAN, the tailnet and the services `services-2` publishes.

Running the runner itself in Docker doesn't help here. A privileged dind
sidecar gives a job host root with no exploit at all. `docker:dind-rootless`
still needs a `--privileged` outer container, so it's the same one exploit
away. Sysbox would need FUSE and Proxmox config changes.

**Recommended:** a dedicated VM for CI, or at least an unprivileged LXC
with `nesting=1,keyctl=1`. Until then, only same-repo pull requests and
pushes by verified writers run here (see `docs/deploy.md`).

**Landlock:** the 0.6.5, 0.7.0, 0.7.1 and 0.7.2 releases' `containers`
jobs verified ABI 8 on `services-2`. Metro's sandboxed embeddinggemma2 service fails closed
without it, so the job fails if Landlock is not enabled in the Proxmox
kernel's `lsm=` list. `host-setup.sh` refuses a kernel without Landlock.
`METRO_CI_TEST_SKIP_LANDLOCK=1` skips that check and is only for testing
the script.

### Setup

1. As root on the host (Debian 13, Docker's `docker-ce-rootless-extras`
   installed), with that host's limits:

   ```sh
   METRO_CI_MEMORY_HIGH=15G METRO_CI_MEMORY_MAX=16G METRO_CI_SWAP_MAX=1G \
     METRO_CI_CPU_QUOTA=1200% bash linux/host-setup.sh /path/to/admin-key.pub
   ```

   This script:
   - checks Landlock
   - installs `uidmap`, `slirp4netns`, `dbus-user-session` and the packages
     that jobs would otherwise `sudo apt-get install`
   - creates `metro-ci` with subuid/subgid `231072:65536` (it refuses an
     overlapping range) and linger
   - installs the given public key (default: the sudo user's
     `~/.ssh/id_rsa.pub`) as metro-ci's only SSH key
   - if `/dev/net/tun` isn't mode 0666 (an LXC's node can be 0660, which
     breaks rootless networking), adds `metro-ci-tun.service` to fix it at
     boot. It's a unit, not `tmpfiles.d`, because tmpfiles refuses paths on
     services-2, whose rootfs is owned by uid 100000.
   - writes the units: the runner service, plus `metro-ci-runner.path`, which
     starts the service once `~/actions-runner/.metro-configured` exists
2. As metro-ci, with no sudo:

   ```sh
   scp ops/ci-hosts/linux/*.sh metro-ci@services-2:ci-hosts-src/
   gh api -X POST repos/wnzn/metro/actions/runners/registration-token --jq .token \
     | ssh metro-ci@services-2 'umask 077; cat > .reg-token'
   ssh metro-ci@services-2 \
     'bash ci-hosts-src/runner-setup.sh ~/.reg-token metro-ci-linux-docker-services-2 40'
   ```

   `runner-setup.sh TOKEN_FILE NAME [MIN_FREE_GB]` does the following:
   - sets up rootless Docker as a systemd `--user` unit, and masks the
     pipewire and wireplumber user services
   - installs rustup 1.29.3 and Rust 1.98.1, checked by sha256
   - installs actions/runner 2.338.2, checked by the release asset's sha256
   - installs the hooks, with `MIN_FREE_GB` (default 40) in
     `hooks/job-started.sh`
   - registers runner `NAME` with the single label `metro-ci-linux-docker`
     and `--no-default-labels`, passing the token in its environment
   - writes `.env` (hooks, `DOCKER_HOST`, `PATH`), then the marker file
3. Optional: `bash linux/host-setup.sh finalize` as root removes the SSH key
   and sets the shell to nologin.

Limits apply to `user-<uid>.slice`, which holds the runner, the rootless
dockerd and its containers. On services-2 (20 cores, 20 GB RAM):
`MemoryHigh=15G`, `MemoryMax=16G`, `MemorySwapMax=1G`, `CPUQuota=1200%`,
`TasksMax=8192`.

Free space: the `started` hook fails a job when `_work`'s filesystem has
less than 40 GB free. services-2 has a 250 GB disk. To change the threshold
on a host, set `METRO_CI_MIN_FREE_GB=` in `~/actions-runner/hooks/job-started.sh`
as metro-ci, or pass `MIN_FREE_GB` when rerunning `runner-setup.sh`. A rerun
without it resets the threshold to 40.

The unit uses `NoNewPrivileges`, `PrivateTmp`, `ProtectSystem=full`, and
`ProtectHome=tmpfs` with only `/home/metro-ci` and `/run/user/<uid>` bound.
The rootless dockerd runs outside that unit, so a job's `docker run -v` can
reach anything metro-ci can read. Keep other homes and `/root` at mode 700.

To retire a Linux runner: as metro-ci, pipe a token from
`gh api -X POST repos/wnzn/metro/actions/runners/remove-token --jq .token`
into a mode-600 file, run `./config.sh remove` with it in
`ACTIONS_RUNNER_INPUT_TOKEN`, then as root
`systemctl disable --now metro-ci-runner.service metro-ci-runner.path`.

## Mac

As metro-ci on the Mac:

```sh
scp mac/* metro-ci@100.109.87.53:actions-runner/ci-hosts-src/
ssh metro-ci@100.109.87.53 'bash ~/actions-runner/ci-hosts-src/install.sh'
```

This installs the following:
- Python 3.13.18 (python-build-standalone, checked by sha256) in
  `~/.local/opt/python`. The system Python is 3.9, and the build needs 3.11 or
  later.
- Rust 1.98.1 with the target `aarch64-apple-darwin`.
- The hooks and `PATH`, set in `.env`.

Xcode Command Line Tools provide `codesign`, `plutil` and `git`. Jobs
download NSH themselves, pinned by digest.

Restart the runner to load `.env`. Use either:
- `sudo launchctl kickstart -k system/dev.metro.ci-runner`
- or, as metro-ci while the runner is idle, `pkill -TERM -f Runner.Listener`.
  launchd's `KeepAlive` starts it again.

## Job hooks

`linux/job-cleanup.sh` and `mac/job-cleanup.sh` run as both
`ACTIONS_RUNNER_HOOK_JOB_STARTED` (`started`) and
`ACTIONS_RUNNER_HOOK_JOB_COMPLETED` (`completed`).

| Phase | What it clears |
| --- | --- |
| `started` | the tool cache (`_work/_tool`) |
| `completed` | all of `_work` |
| both | temp dirs, and everything in HOME outside the persist list below |

The `started` hook then fails the job with an `::error::` and `df -h` when the
filesystem holding `_work` has less than 40 GB free (Linux; set per host, above) or 20 GB (Mac).
Cargo `target/` dirs are inside `_work`, so `completed` removes them.

Job PATH: the runner loads `.env` into its own environment (v2.338.2
`Runner.Listener/Program.cs`), so `PATH` there reaches every step. It never
reads `.path`, which `env.sh` only writes. The `started` hook also prepends
the toolchains through `$GITHUB_PATH`, which the runner processes for hooks
(`Runner.Worker/JobHookProvider.cs`), and logs `command -v rustup python3`:

- Linux: `~/.cargo/bin`
- Mac: `~/.local/opt/python/bin`, then `~/.cargo/bin`

On Linux, temp is the unit's private `/tmp` and `/var/tmp`. On the Mac, it's
the per-user `DARWIN_USER_TEMP_DIR` and metro-ci's own entries in `/private/tmp`.

What persists between jobs:
- `~/.rustup` (toolchains).
- `~/.cargo/registry` and `~/.cargo/git`: download caches, without unpacked
  `registry/src`.
- `~/.cargo/bin`, trimmed to the rustup proxies.
- `~/.ssh`.
- Linux only:
  - rootless Docker config and data (`~/.config/docker`,
    `~/.config/systemd`, `~/.local/share/docker`), and the runner's own
    `~/.config/GitHub` cache
  - pulled images; unused ones older than 7 days are deleted
  - build cache, capped at 15 GB
- Mac only:
  - `~/.local/opt` (Python)
  - `~/Library`, without `Caches`

What doesn't persist:
- On Linux, containers, volumes and networks are removed.
- `~/.docker` (registry logins), cargo config, `cargo install` binaries,
  Node, npm and pip caches are removed.

The persistent caches assume trusted jobs: same-repo branches only, never
forks. A job could poison an image tag or a toolchain for the next job.
Jobs run as the same user as the hooks, so the hooks are hygiene, not an
isolation boundary.
