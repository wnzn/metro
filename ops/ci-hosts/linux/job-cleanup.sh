#!/bin/bash
# Job hook for the Linux runners (user metro-ci). Usage: job-cleanup.sh started|completed
# Persists only: actions-runner, ~/.rustup (toolchains), ~/.cargo registry/git download
# caches and rustup proxies, ~/.ssh, the runner's ~/.config/GitHub cache, and the
# rootless Docker daemon's config and data (~/.config/{docker,systemd},
# ~/.local/share/docker): images (unused ones older than 7 days go), build cache up to 15 GB.
# Containers, volumes, networks and CLI config (~/.docker, registry logins) go.
# Cargo target dirs are inside _work and go with it. /tmp and /var/tmp are the unit's
# private ones. started also fails the job when _work has less than METRO_CI_MIN_FREE_GB
# (set by runner-setup.sh in hooks/job-started.sh; default 40) free.
# Hygiene only: jobs run as the same user and could edit this file.
set -u
phase="${1:-completed}"
home="${METRO_CI_TEST_HOME:-/home/metro-ci}"
runner="$home/actions-runner"
export DOCKER_HOST="${DOCKER_HOST:-unix:///run/user/$(id -u)/docker.sock}"

wipe() { [ -d "$1" ] && find "$1" -mindepth 1 -maxdepth 1 -exec rm -rf -- {} + 2>/dev/null; return 0; }
prune_dir() {  # prune_dir DIR "names to keep"
  local p
  for p in "$1"/* "$1"/.[!.]* "$1"/..?*; do
    [ -e "$p" ] || [ -L "$p" ] || continue
    case " $2 " in *" ${p##*/} "*) ;; *) rm -rf -- "$p" ;; esac
  done
}

if [ -z "${METRO_CI_TEST_HOME:-}" ] && command -v docker >/dev/null; then
  ids="$(docker ps -aq 2>/dev/null)"; [ -z "$ids" ] || docker rm -f $ids >/dev/null 2>&1
  docker volume prune -af >/dev/null 2>&1
  docker network prune -f >/dev/null 2>&1
  if [ "$phase" = completed ]; then
    docker image prune -f >/dev/null 2>&1
    docker image prune -af --filter until=168h >/dev/null 2>&1
    docker builder prune -f --max-used-space 15GB >/dev/null 2>&1
  fi
fi

prune_dir "$home" "actions-runner .rustup .cargo .ssh .config .local"
prune_dir "$home/.config" "docker systemd GitHub"   # GitHub: the runner's service-location cache
prune_dir "$home/.local" "share"
prune_dir "$home/.local/share" "docker"
if [ -d "$home/.cargo" ]; then
  prune_dir "$home/.cargo" "registry git bin env"
  rm -rf -- "$home/.cargo/registry/src"
  prune_dir "$home/.cargo/bin" "cargo cargo-clippy cargo-fmt cargo-miri clippy-driver rls rust-analyzer rust-gdb rust-gdbgui rust-lldb rustc rustdoc rustfmt rustup"
fi

[ -n "${METRO_CI_TEST_HOME:-}" ] || { wipe /tmp; wipe /var/tmp; }

if [ "$phase" = started ]; then
  rm -rf -- "$runner/_work/_tool"
  # Toolchains for every later step (the runner processes the hook's file commands).
  # .env also sets PATH for the runner process; this keeps jobs right if it doesn't.
  if [ -n "${GITHUB_PATH:-}" ]; then
    printf '%s\n' "$home/.cargo/bin" >> "$GITHUB_PATH"
  fi
  echo "job PATH: rustup=$(PATH="$home/.cargo/bin:$PATH" command -v rustup || echo missing)" \
    "python3=$(PATH="$home/.cargo/bin:$PATH" command -v python3 || echo missing)"
else
  wipe "$runner/_work"
fi

# Fail the job early when the work dir's filesystem is low on space.
if [ "$phase" = started ]; then
  need_gb="${METRO_CI_MIN_FREE_GB:-40}"
  free_kb="$(df -Pk "$runner/_work" 2>/dev/null | awk 'NR==2 {print $4}')"
  if [ -n "$free_kb" ] && [ "$free_kb" -lt $((need_gb * 1024 * 1024)) ]; then
    echo "::error::Runner host is low on disk: $((free_kb / 1024 / 1024)) GB free where $runner/_work lives, $need_gb GB needed. Free space on the host, then rerun."
    df -h "$runner/_work"
    exit 1
  fi
fi
exit 0
