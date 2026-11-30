#!/usr/bin/env bash
# Run the real GTK WebView regression using the existing native screenshot
# harness (the locally built Trixie image, Xvfb and stock NSH 0.6.1).
set -euo pipefail
umask 077
here="$(cd "$(dirname "$0")" && pwd)"
repo="$(git -C "$here" rev-parse --show-toplevel)"
mkdir -p "$repo/target"
run="$(mktemp -d "$repo/target/browser-layout.XXXXXX")"
app="$run/apps/desktop"
printf 'Native evidence: %s\n' "$run/native.log"

git -C "$repo" ls-files -z --cached --others --exclude-standard -- apps/desktop/ \
  | rsync -a --from0 --files-from=- --ignore-missing-args \
      --exclude='.env*' --exclude='*.pem' --exclude='*.key' "$repo/" "$run/"
mkdir -p "$app/.nsh"
cp "$app/dev/screenshots/browser-layout.test.tsx.in" "$app/dev/screenshots/browser-layout.test.tsx"

# The prior Xvfb harness uses this WebKit setting for the disposable,
# network-isolated container only (nested user namespaces are unavailable).
docker run --rm --init --network none --user "$(id -u):$(id -g)" \
  --cap-drop=ALL --security-opt=no-new-privileges \
  -e HOME=/tmp -e SCREEN=1600x1000x24 \
  -e WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS=1 \
  -v "$(command -v node)":/opt/node:ro \
  -v "${NSH_DIST:-$HOME/.cache/nsh-v0.6.1/x/nsh}":/opt/nsh:ro \
  -v "$app":/app:ro --tmpfs "/app/.nsh:rw,exec,mode=0700,uid=$(id -u),gid=$(id -g)" \
  -w /app "${IMAGE:-metro-desktop-shots:trixie-media-xdo}" sh -ec '
    dpkg-query -W libgtk-4-1 libwebkitgtk-6.0-4
    /opt/nsh/bin/nsh --version
    /opt/node dev/screenshots/browser-layout-site.cjs &
    exec sh dev/screenshots/with-display.sh /opt/nsh/bin/nsh test dev/screenshots/browser-layout.test.tsx --target linux --foreground
  ' 2>&1 | tee "$run/native.log"
