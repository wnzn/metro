#!/usr/bin/env bash
# Native screenshots of screens that need the desktop launcher, which the live
# capture (capture.sh) doesn't run: fixture-shots.tsx.in, against the test
# fake server and a fake launcher bridge, on NSH's Linux (GTK 4) host under
# Xvfb. Fake tokens only (the test fixtures'); no server, model or network.
# The fake bridge token goes to the container in a mode-600 env file, never
# in argv, and the script ends by checking that it reached neither the
# output nor NSH's log, like capture.sh.
#
#   docker build -t metro-desktop-shots:trixie apps/desktop/dev/screenshots
#   apps/desktop/dev/screenshots/capture-fixtures.sh [OUT_DIR]   # default: docs/screenshots
#
# Env: NSH_DIST (default: from `nsh` on PATH), IMAGE (default metro-desktop-shots:trixie).
# Writes runner-mcp-skills.png and local-workspace.png.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
app="$(cd "$here/../.." && pwd)"
repo="$(cd "$app/../.." && pwd)"
out_arg="${1:-$repo/docs/screenshots}"
mkdir -p "$out_arg"
out="$(cd "$out_arg" && pwd)"
image="${IMAGE:-metro-desktop-shots:trixie}"
if [ -z "${NSH_DIST:-}" ]; then
  nsh_path="$(readlink -f "$(command -v nsh)")" || { echo "nsh not on PATH; set NSH_DIST" >&2; exit 1; }
  NSH_DIST="$(dirname "$(dirname "$nsh_path")")"
fi
[ -x "$NSH_DIST/bin/nsh" ] && [ -x "$NSH_DIST/runtime/linux/nsh-linux-host" ] || { echo "no NSH Linux distribution at $NSH_DIST" >&2; exit 1; }
docker image inspect "$image" >/dev/null 2>&1 || { echo "build the image first: docker build -t $image $here" >&2; exit 1; }

umask 077
tmp="$(mktemp -d "${TMPDIR:-/tmp}/metro-fixture-shots-XXXXXX")"
trap 'rm -rf "$tmp"' EXIT INT TERM
stage="$tmp/app"; mkdir -p "$stage/.nsh"
tar -C "$app" --exclude=.nsh --exclude=target --exclude=node_modules -cf - . | tar -C "$stage" -xf -
cp "$here/fixture-shots.tsx.in" "$stage/FixtureShots.capture.test.tsx"
chmod -R a+rX,go-w "$stage"

# The fake bridge's address and test token (src/device/test/fakeBridge.ts), as
# the launcher would pass them; the proxy route is the launcher's.
bridge_url="$(sed -n 's/^export const BRIDGE = "\(.*\)";$/\1/p' "$app/src/device/test/fakeBridge.ts")"
bridge_token="$(node -e 'const s=require("fs").readFileSync(process.argv[1],"utf8");const m=/BRIDGE_TOKEN = "(\w+)"\.repeat\((\d+)\)/.exec(s);process.stdout.write(m[1].repeat(+m[2]))' "$app/src/device/test/fakeBridge.ts")"
[ -n "$bridge_url" ] && [ -n "$bridge_token" ] || { echo "couldn't read the fake bridge's address and token" >&2; exit 1; }
printf '%s\n' "$bridge_token" >"$tmp/bridge-token" # printf is a builtin: not in any argv
printf 'METRO_DESKTOP_BRIDGE_URL=%s\nMETRO_DESKTOP_BRIDGE_TOKEN=%s\n' "$bridge_url" "$bridge_token" >"$tmp/bridge.env"
unset bridge_token

run() { # run <attempt>
  docker run --rm -i --init --network none --user "$(id -u):$(id -g)" -e HOME=/tmp \
    -e DISPLAY_NUM=$((200 + RANDOM % 600)) -e SCREEN=1600x1000x24 \
    -e METRO_PROXY_ROUTE=direct -e METRO_PROXY_DIRECT_FOR=localhost,127.0.0.1,::1,[::1] \
    --env-file "$tmp/bridge.env" \
    -v "$NSH_DIST":/opt/nsh:ro -v "$stage":/app:ro \
    --tmpfs "/app/.nsh:rw,exec,mode=0700,uid=$(id -u),gid=$(id -g)" \
    -v "$out":/shots -w /app "$image" \
    sh /app/dev/screenshots/with-display.sh /opt/nsh/bin/nsh test FixtureShots.capture.test.tsx --target linux </dev/null
}
# One retry: Xvfb sometimes isn't ready for the host's first connection.
run >"$tmp/run.log" 2>&1 || { grep -q "Failed to open display" "$tmp/run.log" && run >"$tmp/run.log" 2>&1; } || { cat "$tmp/run.log" >&2; exit 1; }
# The token only ever lived in $tmp; make sure none reached the output or NSH's log.
if grep -rqF -f "$tmp/bridge-token" -- "$out" "$tmp/run.log"; then # -f: the token never reaches argv
  echo "the bridge token was found in $out or NSH's output; refusing to keep the output" >&2
  exit 1
fi
cat "$tmp/run.log"
echo "== wrote"; ls -l "$out"/runner-mcp-skills.png "$out"/local-workspace.png
