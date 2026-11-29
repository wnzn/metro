#!/usr/bin/env bash
# Screenshots of the web app and /admin (web-shots.mjs): the real
# metro-server serving the packaged web build, in headless Chromium from the
# Playwright image. A throwaway database and a random dev token in a mode-600
# file, removed on exit; no model or vendor is called.
#
#   apps/desktop/dev/screenshots/capture-web.sh [OUT_DIR]   # default: docs/screenshots
#
# Env:
#   METRO_BIN  dir with metro-server; default: target/debug
#   WEB_DIR    a packaged web build (…/Metro); default: built here with
#              `nsh package App.tsx --target web` (nsh on PATH)
#   REVIEW     a directory for every screen at 1440, 768 and 390 in both schemes
#   PLAYWRIGHT the image; default mcr.microsoft.com/playwright:v1.58.2-noble
# Writes web-app.png, web-app-phone.png and admin-prompts.png.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
app="$(cd "$here/../.." && pwd)"
repo="$(cd "$app/../.." && pwd)"
out_arg="${1:-$repo/docs/screenshots}"
mkdir -p "$out_arg"
out="$(cd "$out_arg" && pwd)"
server="$(cd "${METRO_BIN:-$repo/target/debug}" && pwd)/metro-server"
image="${PLAYWRIGHT:-mcr.microsoft.com/playwright:v1.58.2-noble}"
[ -x "$server" ] || { echo "missing $server (cargo build)" >&2; exit 1; }
docker image inspect "$image" >/dev/null 2>&1 || { echo "pull the image first: docker pull $image" >&2; exit 1; }

umask 077
tmp="$(mktemp -d "${TMPDIR:-/tmp}/metro-web-shots-XXXXXX")"
trap 'rm -rf "$tmp"' EXIT INT TERM
mkdir -p "$tmp/work"; chmod 777 "$tmp/work"
if [ -n "${WEB_DIR:-}" ]; then
  web="$(cd "$WEB_DIR" && pwd)"
else
  (cd "$app" && nsh package App.tsx --target web --icon assets/metro-256.png --out "$tmp/web" >/dev/null)
  web="$tmp/web/Metro"
fi
[ -f "$web/index.html" ] || { echo "no web build at $web" >&2; exit 1; }
[ -z "${REVIEW:-}" ] || mkdir -p "$REVIEW"
chmod -R a+rX "$web" "$tmp" 2>/dev/null || true

docker run --rm --ipc=host --init --user "$(id -u):$(id -g)" -e HOME=/tmp \
  -v "$here":/tools:ro -v "$server":/bin-metro/metro-server:ro -v "$web":/web:ro \
  -v "$tmp/work":/work -v "$out":/shots ${REVIEW:+-v "$(cd "${REVIEW:-.}" && pwd)":/review} -w /tools "$image" \
  sh -c 'CHROME=$(ls -d /ms-playwright/chromium-*/chrome-linux*/chrome | head -1) METRO_TEST_TMP=/work node /tools/web-shots.mjs --server-bin /bin-metro/metro-server --web-dir /web --shots /shots '"${REVIEW:+--review /review}"
echo "== wrote"; ls -l "$out"/web-app.png "$out"/web-app-phone.png "$out"/admin-prompts.png
