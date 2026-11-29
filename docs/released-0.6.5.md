# New in Metro 0.6.5

These changes are included in the published
[Metro 0.6.5 release](https://github.com/wnzn/metro/releases/tag/v0.6.5).
See [Acceptance](acceptance.md#published-metro-065-2026-11-28-github-release-v065)
for the release files and image digests, and [New in Metro 0.6.4](released-0.6.4.md)
for earlier features.

## Changes

- Windows script and MSI installations can download and verify a published
  update in **Settings → About & updates** and install it when you choose
  **Restart now**. Older script installs need one manual update to turn
  this on. Portable ZIP copies still update manually. See
  [Updates](updates.md) for migration, backups and recovery.
  [Unattended native Windows CI](acceptance.md#pre-release-gate-metro-065-2026-11-28-github-ci-and-local)
  exercised both managed update paths with fixtures, not with a
  published update or a person at the desktop.
- An Apple-silicon Mac download, `Metro-0.6.5-macos-arm64.tar.gz`, ships
  with `install-metro-macos.sh`. It's ad hoc signed and not notarized, so
  macOS may refuse to open it, and it updates only through the installer.
  There's no Intel Mac build. The release build passed an unattended
  install and headless check, not a GUI launch. See
  [macOS](install.md#desktop-on-macos).
- CI runs its Linux and macOS jobs, release builds included, on two
  self-hosted runners for trusted pushes and pull requests, and on GitHub's
  machines for everything else. Tagging, images, signing and publishing
  stay on GitHub's machines. The release build used both self-hosted
  runners. See [Which machines run CI](deploy.md#which-machines-run-ci).

The [0.7.0 changes](released-0.7.0.md) came in the next release.
