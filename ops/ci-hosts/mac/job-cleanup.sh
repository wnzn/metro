#!/bin/bash
# Job hook for the macOS runner (user metro-ci). Usage: job-cleanup.sh started|completed
# Removes what a job may leave behind. Persists only: actions-runner itself,
# ~/.rustup (toolchains), ~/.cargo registry/git download caches and rustup proxies,
# ~/.local/opt (pinned Python), ~/.ssh, ~/Library (minus Caches) and the macOS
# standard folders. Hygiene only: jobs run as the same user and could edit this file.
set -u
phase="${1:-completed}"
home="${METRO_CI_TEST_HOME:-/Users/metro-ci}"
runner="$home/actions-runner"

wipe() { [ -d "$1" ] && find "$1" -mindepth 1 -maxdepth 1 -exec rm -rf -- {} + 2>/dev/null; return 0; }

# HOME: allowlist of top-level entries.
keep=" actions-runner .rustup .cargo .local .ssh Library .CFUserTextEncoding Desktop Documents Downloads Movies Music Pictures Public .Trash "
for p in "$home"/* "$home"/.[!.]* "$home"/..?*; do
  [ -e "$p" ] || [ -L "$p" ] || continue
  case "$keep" in *" ${p##*/} "*) ;; *) rm -rf -- "$p" ;; esac
done
# ~/.cargo: keep download caches and the rustup proxies only (no config, no cargo-installed bins).
if [ -d "$home/.cargo" ]; then
  for p in "$home"/.cargo/* "$home"/.cargo/.[!.]*; do
    [ -e "$p" ] || [ -L "$p" ] || continue
    case "${p##*/}" in registry|git|bin|env) ;; *) rm -rf -- "$p" ;; esac
  done
  rm -rf -- "$home/.cargo/registry/src"   # unpacked sources; re-extracted from registry/cache
  proxies=" cargo cargo-clippy cargo-fmt cargo-miri clippy-driver rls rust-analyzer rust-gdb rust-gdbgui rust-lldb rustc rustdoc rustfmt rustup "
  for p in "$home"/.cargo/bin/* "$home"/.cargo/bin/.[!.]*; do
    [ -e "$p" ] || [ -L "$p" ] || continue
    case "$proxies" in *" ${p##*/} "*) ;; *) rm -rf -- "$p" ;; esac
  done
fi
# ~/.local: only the pinned toolchains under opt.
for p in "$home"/.local/* "$home"/.local/.[!.]*; do
  [ -e "$p" ] || continue
  [ "${p##*/}" = opt ] || rm -rf -- "$p"
done
for d in Desktop Documents Downloads Movies Music Pictures Public .Trash; do wipe "$home/$d"; done
wipe "$home/Library/Caches"

# Per-user temp dirs and this user's files in the shared /tmp.
if [ -z "${METRO_CI_TEST_HOME:-}" ]; then
  wipe "$(getconf DARWIN_USER_TEMP_DIR 2>/dev/null || echo /nonexistent)"
  find /private/tmp /private/var/tmp -mindepth 1 -maxdepth 1 -user "$(id -u)" -exec rm -rf -- {} + 2>/dev/null
fi

# Work dir: started clears the tool cache; completed clears everything.
if [ "$phase" = started ]; then
  rm -rf -- "$runner/_work/_tool"
  # Toolchains for every later step (the runner processes the hook's file commands;
  # each line is prepended, so python ends up first). .env also sets PATH.
  if [ -n "${GITHUB_PATH:-}" ]; then
    printf '%s\n' "$home/.cargo/bin" "$home/.local/opt/python/bin" >> "$GITHUB_PATH"
  fi
  p="$home/.local/opt/python/bin:$home/.cargo/bin:$PATH"
  echo "job PATH: rustup=$(PATH="$p" command -v rustup || echo missing)" \
    "python3=$(PATH="$p" command -v python3 || echo missing)"
else
  wipe "$runner/_work"
fi

# Fail the job early when the work dir's filesystem is low on space.
if [ "$phase" = started ]; then
  need_gb="${METRO_CI_TEST_MIN_FREE_GB:-20}"   # override for tests only
  free_kb="$(df -Pk "$runner/_work" 2>/dev/null | awk 'NR==2 {print $4}')"
  if [ -n "$free_kb" ] && [ "$free_kb" -lt $((need_gb * 1024 * 1024)) ]; then
    echo "::error::Runner host is low on disk: $((free_kb / 1024 / 1024)) GB free where $runner/_work lives, $need_gb GB needed. Free space on the host, then rerun."
    df -h "$runner/_work"
    exit 1
  fi
fi
exit 0
