#!/bin/bash
# Root part of a Linux CI host (Debian 13, bare metal or LXC).
# Run: sudo bash ops/ci-hosts/linux/host-setup.sh [PUBKEY_FILE]
#   (no keyword)  packages, user metro-ci, subuid/subgid, linger, slice limits, units,
#                 and PUBKEY_FILE (default: the sudo user's ~/.ssh/id_rsa.pub) as
#                 metro-ci's only SSH key.
#   finalize      removes metro-ci's SSH key and sets its shell to nologin.
# Limits (one budget for the runner, the rootless dockerd and its containers), from the
# environment; size them per host (README):
#   METRO_CI_MEMORY_HIGH (15G)  METRO_CI_MEMORY_MAX (16G)  METRO_CI_SWAP_MAX (1G)
#   METRO_CI_CPU_QUOTA (1200%)  METRO_CI_TASKS_MAX (8192)
# Refuses a kernel without Landlock. METRO_CI_TEST_SKIP_LANDLOCK=1 skips that check; it
# exists only for testing this script, never for a real CI host.
set -euo pipefail
[ "$(id -u)" = 0 ] || { echo "run as root" >&2; exit 1; }
U=metro-ci
H=/home/$U

if [ "${1:-}" = finalize ]; then
  rm -f "$H/.ssh/authorized_keys"
  usermod --shell /usr/sbin/nologin "$U"
  echo "finalized: no SSH login for $U"; exit 0
fi

# shellcheck source=/dev/null
. /etc/os-release
if [ "${ID:-}" != debian ] || [ "${VERSION_ID:-}" != 13 ]; then echo "needs Debian 13" >&2; exit 1; fi
# Landlock: Metro's sandboxed services (the embeddinggemma2 image in the containers job)
# fail closed without it. An LXC can't change it: it's the host kernel's LSM list
# (lsm=... on the kernel command line). securityfs is often not mounted in an LXC, so
# fall back to asking the kernel (landlock_create_ruleset VERSION query, syscall 444).
landlock_abi() {  # prints the ABI version (or "lsm"), 0 when disabled, or "unknown"
  if [ -r /sys/kernel/security/lsm ]; then
    if tr ',' '\n' < /sys/kernel/security/lsm | grep -qx landlock; then echo lsm; else echo 0; fi
  elif command -v python3 >/dev/null; then
    python3 -I -c 'import ctypes; l = ctypes.CDLL(None, use_errno=True)
print(max(l.syscall(444, None, ctypes.c_size_t(0), ctypes.c_uint32(1)), 0))' 2>/dev/null || echo unknown
  else
    echo unknown
  fi
}
if [ "${METRO_CI_TEST_SKIP_LANDLOCK:-}" = 1 ]; then
  echo "WARNING: METRO_CI_TEST_SKIP_LANDLOCK=1: Landlock check skipped (for testing this script only)" >&2
else
  ll="$(landlock_abi)"
  if [ "$ll" = 0 ]; then
    echo "refusing: Landlock isn't enabled in this kernel ($(uname -r)), so the containers job" \
      "fails closed here. Enable it in the (Proxmox) host kernel's lsm= list and reboot, or" \
      "use another host." >&2
    exit 1
  elif [ "$ll" = unknown ]; then
    echo "refusing: can't tell whether Landlock is enabled (no /sys/kernel/security/lsm, no" \
      "python3). Install python3 or mount securityfs, then rerun." >&2
    exit 1
  fi
fi

key="${1:-$(getent passwd "${SUDO_USER:-}" | cut -d: -f6)/.ssh/id_rsa.pub}"
[ -s "$key" ] || { echo "no SSH public key at $key; pass PUBKEY_FILE" >&2; exit 1; }

export DEBIAN_FRONTEND=noninteractive
apt-get update -qq
# Rootless Docker needs uidmap, slirp4netns and a user D-Bus; the rest is what CI jobs
# would otherwise sudo apt-get install (metro-ci has no sudo).
apt-get install -y -qq --no-install-recommends \
  uidmap slirp4netns dbus-user-session \
  libicu76 git curl ca-certificates build-essential pkg-config libasound2-dev xz-utils zstd unzip jq \
  python3 python3-yaml desktop-file-utils libglib2.0-bin shellcheck chromium file
command -v dockerd-rootless-setuptool.sh >/dev/null ||
  { echo "install docker-ce-rootless-extras (Docker's apt repo) first" >&2; exit 1; }

if ! getent passwd "$U" >/dev/null; then
  useradd --system --user-group --create-home --home-dir "$H" --shell /bin/bash "$U"
fi
usermod --password '*' "$U"          # no password: key-only SSH, no su, no sudo
chmod 750 "$H"
for g in docker sudo; do gpasswd --delete "$U" "$g" >/dev/null 2>&1 || true; done

SUB_START=231072 SUB_COUNT=65536     # after a first user's usual 100000-165535
for f in /etc/subuid /etc/subgid; do
  touch "$f"
  if ! grep -q "^$U:" "$f"; then
    if awk -F: -v s=$SUB_START -v n=$SUB_COUNT '$2 < s+n && s < $2+$3 {bad=1} END {exit !bad}' "$f"; then
      echo "$f: another entry overlaps $SUB_START+$SUB_COUNT" >&2; exit 1
    fi
    echo "$U:$SUB_START:$SUB_COUNT" >> "$f"
  fi
done

install -d -o "$U" -g "$U" -m 700 "$H/.ssh"
install -o "$U" -g "$U" -m 600 "$key" "$H/.ssh/authorized_keys"

# Rootless Docker's network (slirp4netns) opens /dev/net/tun from a user namespace, where
# root:root 0660 counts as no access. Debian's udev default is 0666; LXC's node may not be.
# A unit, not tmpfiles.d: tmpfiles refuses the path when / isn't owned by root (seen on a
# privileged LXC converted from unprivileged).
if [ -c /dev/net/tun ] && [ "$(stat -c %a /dev/net/tun)" != 666 ]; then
  cat > /etc/systemd/system/metro-ci-tun.service <<'EOF'
[Unit]
Description=Make /dev/net/tun usable from user namespaces (rootless Docker)
ConditionPathExists=/dev/net/tun

[Service]
Type=oneshot
ExecStart=/bin/chmod 0666 /dev/net/tun

[Install]
WantedBy=multi-user.target
EOF
  systemctl daemon-reload
  systemctl enable --now metro-ci-tun.service
fi

UID_N="$(id -u "$U")"
loginctl enable-linger "$U"

install -d "/etc/systemd/system/user-$UID_N.slice.d"
cat > "/etc/systemd/system/user-$UID_N.slice.d/50-metro-ci.conf" <<EOF
[Slice]
MemoryHigh=${METRO_CI_MEMORY_HIGH:-15G}
MemoryMax=${METRO_CI_MEMORY_MAX:-16G}
MemorySwapMax=${METRO_CI_SWAP_MAX:-1G}
CPUQuota=${METRO_CI_CPU_QUOTA:-1200%}
TasksMax=${METRO_CI_TASKS_MAX:-8192}
EOF

cat > /etc/systemd/system/metro-ci-runner.service <<EOF
[Unit]
Description=Metro GitHub Actions runner (metro-ci-linux-docker)
Wants=network-online.target user@$UID_N.service
After=network-online.target user@$UID_N.service

[Service]
User=$U
Group=$U
Slice=user-$UID_N.slice
WorkingDirectory=$H/actions-runner
ExecStart=$H/actions-runner/run.sh
Environment=XDG_RUNTIME_DIR=/run/user/$UID_N
Environment=DOCKER_HOST=unix:///run/user/$UID_N/docker.sock
KillMode=process
KillSignal=SIGTERM
TimeoutStopSec=5min
Restart=always
RestartSec=10
NoNewPrivileges=yes
PrivateTmp=yes
ProtectSystem=full
ProtectHome=tmpfs
BindPaths=$H /run/user/$UID_N

[Install]
WantedBy=multi-user.target
EOF

# Starts the runner once runner-setup.sh has written its marker (no second root step).
cat > /etc/systemd/system/metro-ci-runner.path <<EOF
[Unit]
Description=Start metro-ci-runner once configured

[Path]
PathExists=$H/actions-runner/.metro-configured
Unit=metro-ci-runner.service

[Install]
WantedBy=multi-user.target
EOF

systemctl daemon-reload
systemctl start "user@$UID_N.service"
systemctl enable metro-ci-runner.service
systemctl enable --now metro-ci-runner.path
echo "done: uid $UID_N; next as $U: linux/runner-setup.sh TOKEN_FILE NAME [MIN_FREE_GB] (README)"
