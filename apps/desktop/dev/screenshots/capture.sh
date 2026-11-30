#!/usr/bin/env bash
# Live screenshots of the desktop app in NSH's native Linux (GTK 4) host,
# against the real metro-server and metro-runner on loopback: the room, the
# inspector and its tabs, a thread, agent activity, the Chat, Space settings,
# the icon picker, Settings (runners, model connections, device onboarding,
# profile, appearance), Pages and the connect screen. steps.mjs says which
# scenario writes which file, and in which theme.
#
# Everything is throwaway and removed on exit: a temp directory with the
# database, the runner's workspace and config, logs, and the secrets
# (mode-600 files: two dev users' tokens, the Space's runner token, the
# registered runners' tokens and the provider master key). Tokens are read
# from those files only: never printed, never in argv, never typed while a
# screenshot is taken. The GTK window runs on a private Xvfb display inside a
# container, so the developer's desktop is not touched.
#
# `nsh test` writes the steps it was fed, typed tokens included, to
# <app>/.nsh/test/. So the app runs from a staged copy in the temp directory,
# mounted read-only, with a tmpfs at /app/.nsh that dies with the container;
# the checkout is never mounted. NSH's output is redacted before it is shown.
#
#   docker build -t metro-desktop-shots:trixie apps/desktop/dev/screenshots
#   apps/desktop/dev/screenshots/capture.sh [OUT_DIR]       # default: docs/screenshots
#
# Env:
#   NSH_DIST   NSH distribution dir (bin/nsh, runtime/linux); default: from `nsh` on PATH
#   METRO_BIN  dir with metro-server and metro-runner; default: target/debug
#   IMAGE      the screenshot image; default metro-desktop-shots:trixie
#   THEMES     the themes to run, default "dark light" (each shot is taken in one of them)
#   ONLY       optional space-separated scenarios (default: all; see steps.mjs)
#   REVIEW=1   every shot in every theme, named <file>-<theme>.png, for review
#              (0.7.1 scenarios also take 720px-wide review shots)
#   FAKE_MCP   the MCP server the Space runner offers; default: the runner
#              tests' fixture, crates/runner/tests/fixtures/fake_mcp.py
#   MODEL_HOLD_SECONDS  how long the scripted model holds an answer (default 8),
#              so the "thinking" shot can be taken
#
# Agent replies come from scripted_model.py, a deterministic local
# OpenAI-compatible double of the model only: server, Rig, tool calls, the
# runner, its MCP server and its skills are real. No vendor is called.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
app="$(cd "$here/../.." && pwd)"
repo="$(cd "$app/../.." && pwd)"
out_arg="${1:-$repo/docs/screenshots}"
mkdir -p "$out_arg"
out="$(cd "$out_arg" && pwd)"
bin="$(cd "${METRO_BIN:-$repo/target/debug}" && pwd)" # absolute: launch tells the program from VAR=value by its leading /
image="${IMAGE:-metro-desktop-shots:trixie}"
fake_mcp="${FAKE_MCP:-$repo/crates/runner/tests/fixtures/fake_mcp.py}"
if [ -z "${NSH_DIST:-}" ]; then
  nsh_path="$(readlink -f "$(command -v nsh)")" || { echo "nsh not on PATH; set NSH_DIST" >&2; exit 1; }
  NSH_DIST="$(dirname "$(dirname "$nsh_path")")"
fi
[ -x "$NSH_DIST/bin/nsh" ] && [ -x "$NSH_DIST/runtime/linux/nsh-linux-host" ] || { echo "no NSH Linux distribution at $NSH_DIST" >&2; exit 1; }
for b in metro-server metro-runner; do [ -x "$bin/$b" ] || { echo "missing $bin/$b (cargo build)" >&2; exit 1; }; done
[ -f "$fake_mcp" ] || { echo "no MCP fixture at $fake_mcp (set FAKE_MCP)" >&2; exit 1; }
docker image inspect "$image" >/dev/null 2>&1 || { echo "build the image first: docker build -t $image $here" >&2; exit 1; }
for tool in node openssl curl python3; do command -v "$tool" >/dev/null || { echo "$tool is required" >&2; exit 1; }; done

umask 077
tmp="$(mktemp -d "${TMPDIR:-/tmp}/metro-shots-XXXXXX")"
sec="$tmp/secrets"; mkdir -m 700 "$sec"
pids=()
cleanup() {
  for p in "${pids[@]:-}"; do [ -n "$p" ] && kill "$p" 2>/dev/null || true; done
  wait 2>/dev/null || true
  rm -rf "$tmp"
}
trap cleanup EXIT INT TERM

# The app as the container sees it: a copy without .nsh, target or node_modules, read-only.
stage="$tmp/app"; mkdir -p "$stage/.nsh" # .nsh: only the tmpfs mountpoint
tar -C "$app" --exclude=.nsh --exclude=target --exclude=node_modules -cf - . | tar -C "$stage" -xf - # at any depth
chmod -R a+rX,go-w "$stage"

# --- secrets (files only) ------------------------------------------------
# launch VAR@FILE... -- [VAR=value...] PROGRAM [ARG...]
# Starts PROGRAM with only the given environment. Each VAR@FILE value is read
# from its mode-600 file inside the launcher and handed over by execve, so no
# secret is ever in an argv (no `env VAR=$(cat file)`), and nothing is printed.
launch() {
  env -i PATH=/usr/bin:/bin python3 -I -c '
import os, stat, sys
args = sys.argv[1:]
cut = args.index("--")
env = {}
for spec in args[:cut]:
    name, path = spec.split("@", 1)
    st = os.stat(path)
    if st.st_uid != os.getuid() or stat.S_IMODE(st.st_mode) & 0o077:
        sys.exit(f"launch: {name} must come from a private (mode 600) file")
    with open(path, encoding="utf-8") as f:
        env[name] = f.read().strip()
rest = args[cut + 1:]
while rest and "=" in rest[0] and not rest[0].startswith("/"):
    name, value = rest.pop(0).split("=", 1)
    env[name] = value
os.execve(rest[0], rest, env)
' "$@"
}
openssl rand -hex 24 >"$sec/alice"
openssl rand -hex 24 >"$sec/bob"
for u in alice bob; do printf 'Authorization: Bearer %s\n' "$(cat "$sec/$u")" >"$sec/$u.hdr"; done
python3 - "$sec" >"$sec/dev-users.json" <<'PY'
import json, sys, pathlib
d = pathlib.Path(sys.argv[1])
print(json.dumps({u: (d / u).read_text().strip() for u in ("alice", "bob")}))
PY
openssl rand -base64 32 >"$sec/provider.key" # the provider master key (a file, never argv)

port="$(python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1])')"
url="http://127.0.0.1:$port"
api() { # api <user> <method> <path> [json] — prints the response body
  local user="$1" method="$2" path="$3" body="${4:-}"
  if [ -n "$body" ]; then
    curl -fsS -X "$method" -H @"$sec/$user.hdr" -H 'Content-Type: application/json' --data-binary "$body" "$url$path"
  else
    curl -fsS -X "$method" -H @"$sec/$user.hdr" "$url$path"
  fi
}
field() { node -e 'let s="";process.stdin.on("data",d=>s+=d).on("end",()=>{let v=JSON.parse(s);for(const k of process.argv[1].split("."))v=v[k];process.stdout.write(String(v))})' "$1"; }

# --- the scripted model (a local double of the model only) ----------------
python3 "$here/scripted_model.py" "$tmp/model.port" "${MODEL_HOLD_SECONDS:-8}" >"$tmp/model.log" 2>&1 &
pids+=($!)
for _ in $(seq 50); do [ -s "$tmp/model.port" ] && break; sleep 0.1; done
[ -s "$tmp/model.port" ] || { echo "scripted model did not start" >&2; exit 1; }
fixture_url="http://127.0.0.1:$(cat "$tmp/model.port")/v1"

# --- server ---------------------------------------------------------------
launch -- PATH=/usr/bin:/bin HOME="$tmp" \
  METRO_BIND="127.0.0.1:$port" METRO_DB="$tmp/metro.sqlite" \
  METRO_DEV_USERS_FILE="$sec/dev-users.json" \
  METRO_MODEL=metro-scripted-test-model "METRO_MODEL_BASE_URL=$fixture_url" METRO_MODEL_API_KEY=local-not-a-real-key \
  "METRO_PROVIDER_ALLOWED_BASE_URLS=[\"$fixture_url\"]" \
  METRO_ORG_ADMINS='["alice"]' METRO_PROVIDER_KEY_FILE="$sec/provider.key" \
  "$bin/metro-server" >"$tmp/server.log" 2>&1 &
pids+=($!)
for _ in $(seq 150); do curl -fs -o /dev/null "$url/healthz" && break; sleep 0.1; done
curl -fs -o /dev/null "$url/healthz" || { echo "server did not start" >&2; tail -20 "$tmp/server.log" >&2; exit 1; }

# --- people: names and drawn pictures (fixtures, not photos) ---------------
python3 - "$tmp" <<'PY'
import math, struct, sys, zlib
def png(w, h, f):
    raw = b"".join(b"\x00" + b"".join(bytes(f(x, y)) for x in range(w)) for y in range(h))
    chunk = lambda t, d: struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d) & 0xffffffff)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(raw, 9)) + chunk(b"IEND", b"")
def alice(x, y):
    cx, cy = x - 64, y - 64
    if math.hypot(cx, cy + 16) < 24: return (241, 200, 160)
    if math.hypot(cx, cy + 24) < 36 and y < 52: return (70, 40, 30)
    if math.hypot(cx, cy - 60) < 52 and y > 80: return (200, 70, 90)
    return (int(230 - y * 0.6), int(180 - x * 0.3), int(120 + y * 0.5))
def bob(x, y):
    cx, cy = x - 64, y - 64
    if math.hypot(cx, cy + 12) < 24: return (250, 214, 165)
    if math.hypot(cx, cy - 58) < 52 and y > 84: return (40, 120, 200)
    return (int(90 + x * 0.8), int(60 + y * 0.8), 170)
for name, f in (("alice", alice), ("bob", bob)):
    open(f"{sys.argv[1]}/{name}.png", "wb").write(png(128, 128, f))
PY
api alice PATCH /v1/me/profile '{"display_name":"Alice Moreno","bio":"Release manager for Acme. Ask me about rollouts."}' >/dev/null
api bob PATCH /v1/me/profile '{"display_name":"Bob Tan"}' >/dev/null
for u in alice bob; do
  curl -fsS -X PUT -H @"$sec/$u.hdr" -H 'Content-Type: image/png' --data-binary @"$tmp/$u.png" "$url/v1/me/profile/avatar" >/dev/null
done

# --- Alice's model connection: the scripted model's allowlisted endpoint ---
api alice POST /v1/providers "$(printf '{"name":"Local fixture","provider_id":"custom","base_url":"%s","api_key":"local-not-a-real-key","model":"metro-scripted-test-model","is_default":true}' "$fixture_url")" >/dev/null

# --- a Space owned by Alice, Bob as member, its own runner with MCP and skills
ws="$tmp/workspace"; mkdir -p "$ws/src" "$ws/docs"
printf '# Acme demo workspace\n' >"$ws/README.md"
printf 'fn main() {}\n' >"$ws/src/main.rs"
printf 'notes\n' >"$ws/docs/notes.md"
printf '[package]\nname = "acme"\n' >"$ws/Cargo.toml"
cfg="$tmp/runner-cfg"; mkdir -p "$cfg/skills/release-notes" "$cfg/skills/rust-review"
cp "$fake_mcp" "$cfg/notes_mcp.py"
printf -- '---\nname: release-notes\ndescription: Drafts release notes from merged changes, grouped by area.\n---\nCollect the merged changes and group them.\n' >"$cfg/skills/release-notes/SKILL.md"
printf -- '---\nname: rust-review\ndescription: Reviews Rust changes for error handling and unsafe code.\n---\nRead the diff first.\n' >"$cfg/skills/rust-review/SKILL.md"
printf '{"mcp_servers": {"notes": {"argv": ["%s", "-I", "%s", "ok"], "timeout_secs": 30}}, "skills_dir": "%s"}\n' "$(command -v python3)" "$cfg/notes_mcp.py" "$cfg/skills" >"$cfg/config.json"

sid="$(api alice POST /v1/spaces '{"name":"Acme"}' | field id)"
api alice POST "/v1/spaces/$sid/members" '{"user_id":"bob"}' >/dev/null
api alice POST "/v1/spaces/$sid/runner-token" '{}' | field token >"$sec/runner"
launch METRO_RUNNER_TOKEN@"$sec/runner" -- PATH=/usr/bin:/bin HOME="$tmp" \
  METRO_SERVER_URL="$url" METRO_WORKSPACE="$ws" METRO_RUNNER_CONFIG="$cfg/config.json" \
  "$bin/metro-runner" >"$tmp/runner.log" 2>&1 &
pids+=($!)

# --- Settings: two named runners, and a Space the organization runner serves
api alice POST /v1/runners '{"name":"Shared build runner","visibility":"organization"}' >"$sec/org-runner.json"
field token <"$sec/org-runner.json" >"$sec/org-runner"
org_runner="$(field runner.id <"$sec/org-runner.json")"
api alice POST /v1/runners '{"name":"Alice workstation","visibility":"personal"}' | field token >"$sec/alice-runner"
rm -f "$sec/org-runner.json"
site_sid="$(api alice POST /v1/spaces '{"name":"Website"}' | field id)"
api alice PUT "/v1/spaces/$site_sid/runner" "{\"runner_id\":\"$org_runner\"}" >/dev/null
mkdir -p "$tmp/registered"
launch METRO_RUNNER_TOKEN@"$sec/org-runner" -- PATH=/usr/bin:/bin HOME="$tmp" \
  METRO_SERVER_URL="$url" METRO_WORKSPACE="$tmp/registered" \
  "$bin/metro-runner" >"$tmp/registered-runner.log" 2>&1 &
pids+=($!)

# --- a conversation, an agent answer, a page -------------------------------
say() { api "$1" POST "/v1/spaces/$sid/rooms/lobby/messages" "$2" >/dev/null; }
say bob '{"text":"@alice the runner is paired with Acme now. Can you check the release notes before Friday?","invoke_agent":false,"mentions":[{"kind":"user","id":"alice"}]}'
say alice '{"text":"Sure. I will ask the agent what is in the workspace first.","invoke_agent":false}'
say alice '{"text":"@agent what is in the workspace?","invoke_agent":false,"mentions":[{"kind":"agent"}]}'
for _ in $(seq 120); do api alice GET "/v1/spaces/$sid/rooms/lobby/events?after=0" | grep -q 'The workspace has' && break; sleep 0.5; done
say bob '{"text":"Thanks. The **README** and `Cargo.toml` are the two I need. I will draft the notes in docs/notes.md.","invoke_agent":false}'
python3 - "$sid" >"$tmp/page.json" <<'PY'
import json, sys
src = 'export default (\n  <Page title="Agents overview">\n    <Data name="agents" source="agents" />\n    <Section key="agents" title="Agents">\n      <List key="list" items={agents.items} as="a"><Text key="name">{a.name}</Text></List>\n    </Section>\n  </Page>\n);'
print(json.dumps({"scope": "space", "space_id": sys.argv[1], "source": src}))
PY
api alice POST /v1/pages "$(cat "$tmp/page.json")" >/dev/null || echo "page seed failed (non-fatal)"

scenarios="${ONLY:-$(node "$here/steps.mjs" --list)}"
capture_space="" capture_image=""
if [[ " $scenarios " == *" tagged-items "* ]]; then
  capture_space="$(api alice POST /v1/spaces '{"name":"Harbour wayfinding"}' | field id)"
  api alice POST "/v1/spaces/$capture_space/members" '{"user_id":"bob"}' >/dev/null
  python3 - "$tmp/entrance.png" <<'PY'
import struct, sys, zlib

# A drawn wayfinding plan, not a photo or map of a real site.
w, h = 360, 184
def pixel(x, y):
    if (20 <= x < 340 and 24 <= y < 70) or (236 <= x < 340 and 78 <= y < 156):
        return (209, 223, 217)
    if (92 <= x <= 102 and 56 <= y <= 128) or (97 <= x <= 250 and 117 <= y <= 128):
        return (27, 103, 152)
    if min((x - 97) ** 2 + (y - 53) ** 2, (x - 252) ** 2 + (y - 123) ** 2) <= 100:
        return (27, 103, 152)
    if x % 12 == 0 or y % 12 == 0:
        return (224, 229, 225)
    return (237, 242, 239)

def chunk(kind, data):
    return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))

rows = b"".join(b"\x00" + b"".join(bytes(pixel(x, y)) for x in range(w)) for y in range(h))
with open(sys.argv[1], "wb") as f:
    f.write(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(rows, 9)) + chunk(b"IEND", b""))
PY
  asset="$(curl -fsS -H @"$sec/alice.hdr" -H 'Content-Type: image/png' --data-binary @"$tmp/entrance.png" \
    "$url/v1/library/assets?scope=space&space_id=$capture_space&name=Entrance%20plan.png" | field id)"
  event="$(api bob POST "/v1/spaces/$capture_space/rooms/lobby/messages" \
    "{\"text\":\"Updated plan: #Entrance plan.png\nThe blue route is step-free.\",\"refs\":[{\"kind\":\"file\",\"id\":\"$asset\",\"start\":14,\"end\":32}]}" | field id)"
  capture_image="ref-image:$event:$asset"
fi
if [[ " $scenarios " == *" voice-settings "* ]]; then
  for profile in 'Dictation fixture|custom-transcription|whisper-1' 'Read aloud fixture|custom-speech|tts-1'; do
    IFS='|' read -r name provider model <<<"$profile"
    api alice POST /v1/providers "$(printf '{"name":"%s","provider_id":"%s","model":"%s","base_url":"%s","api_key":"local-not-a-real-key"}' \
      "$name" "$provider" "$model" "$fixture_url")" >/dev/null
  done
fi

# --- the app, natively, in the container ----------------------------------
# Prints NSH's output with every secret in $sec replaced, never the raw text.
redact() {
  python3 -c '
import pathlib, sys
secrets = [p.read_text().strip() for p in pathlib.Path(sys.argv[1]).iterdir() if p.is_file() and p.suffix != ".hdr"]
secrets = sorted({s for s in secrets if len(s) >= 8}, key=len, reverse=True)
for line in sys.stdin:
    for s in secrets:
        line = line.replace(s, "[redacted]")
    sys.stdout.write(line)
' "$sec"
}
run_app() { # stdin: steps
  # A private, uncommon X display per run: --network host shares abstract X sockets.
  # The proxy route is the launcher's (direct for loopback), so no plain-HTTP question.
  local display=$((200 + RANDOM % 600))
  docker run --rm -i --init --network host --user "$(id -u):$(id -g)" -e HOME=/tmp \
    -e METRO_PROXY_ROUTE=direct -e METRO_PROXY_DIRECT_FOR=localhost,127.0.0.1,::1,[::1] \
    -e DISPLAY_NUM="$display" -e SCREEN="${SCREEN:-1600x1000x24}" \
    -v "$NSH_DIST":/opt/nsh:ro -v "$stage":/app:ro \
    --tmpfs "/app/.nsh:rw,exec,mode=0700,uid=$(id -u),gid=$(id -g)" \
    -v "$out":/shots -w /app "$image" \
    sh /app/dev/screenshots/with-display.sh /opt/nsh/bin/nsh test App.tsx --target linux 2>&1 | redact # pipefail: a failed run fails the script
}
failed=0
for theme in ${THEMES:-dark light}; do
  for sc in $scenarios; do
    # Scenarios that write nothing in this theme are skipped.
    steps="$(TOKEN_FILE="$sec/alice" URL="$url" SPACE="$sid" SITE="$site_sid" CAPTURE_SPACE="$capture_space" \
      CAPTURE_IMAGE="$capture_image" SHOTS=/shots THEME="$theme" REVIEW="${REVIEW:-}" node "$here/steps.mjs" "$sc")"
    [ -n "$steps" ] || continue
    echo "== $sc ($theme)"
    # One retry: Xvfb sometimes isn't ready for the host's first connection.
    status=0
    printf '%s\n' "$steps" | run_app >"$tmp/run.log" || status=$?
    if grep -q "Failed to open display" "$tmp/run.log"; then
      status=0
      printf '%s\n' "$steps" | run_app >"$tmp/run.log" || status=$?
    fi
    grep -v '^✓' "$tmp/run.log" || true
    [ "$status" -eq 0 ] || failed=1
    grep -q "STEP-FAIL\|✗" "$tmp/run.log" && failed=1
  done
done
# Tokens only ever lived in $sec; make sure none reached the output or the app.
for f in "$sec/alice" "$sec/bob" "$sec/runner" "$sec/org-runner" "$sec/alice-runner" "$sec/provider.key"; do
  [ -s "$f" ] || continue
  if grep -rqF -f "$f" -- "$out" "$app" "$stage" 2>/dev/null; then # -f: the token never reaches argv
    echo "a token was found under $out, $app or the staged app; refusing to keep the output" >&2
    exit 1
  fi
done
grep -q "mcp=1 server(s): notes" "$tmp/runner.log" || { echo "the Space runner didn't load its config" >&2; failed=1; }
echo "== wrote"; ls "$out" | wc -l
echo "note: agent replies come from scripted_model.py (a model double); server, runner, MCP server and skills are real."
exit "$failed"
