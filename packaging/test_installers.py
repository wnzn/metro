"""Isolated tests for the installer scripts.

Every test works in a throwaway HOME under a temporary directory (set TMPDIR
to choose where). Package managers, sudo, systemctl and docker are replaced
by recording fakes on PATH, so nothing on the host is installed, started or
changed. Real engines are exercised only by the CI jobs.
"""

import fcntl
import hashlib
import io
import json
import os
from pathlib import Path
import shlex
import shutil
import stat
import subprocess
import sys
import tarfile
import tempfile
import unittest
import zipfile

import package

HERE = Path(__file__).resolve().parent
DESKTOP = HERE / "install-metro-linux.sh"
RUNNER = HERE / "install-metro-runner-linux.sh"
CONTAINER = HERE / "metro-runner-container.sh"
MACOS = HERE / "install-metro-macos.sh"
WINDOWS = HERE / "install-metro-windows.ps1"
CONTAINER_PS1 = HERE / "metro-runner-container.ps1"
TRUE = shutil.which("true")
# Validation only: none of these is ever connected to.
BAD_LOOPBACK = (
    "http://127.0.0.2:8787", "http://127.1:8787", "http://localhost",
    "http://localhost:", "http://localhost:0", "http://localhost:65536", "http://localhost:99999",
    "http://localhost:80x", "http://localhost:+80", "http://localhost:8787:1",
    "http://LOCALHOST:80", "http://[::1]", "http://[::1]80", "http://[::1:80", "http://[::1]]:80",
    "http://[0:0:0:0:0:0:0:1]:80", "http://u@localhost:80", "http://localhost@evil.example:80",
    "http://0.0.0.0:80", "http://127.0.0.1 :80",
)
GOOD_LOOPBACK = ("http://127.0.0.1:41234", "http://localhost:1", "http://[::1]:65535",
                 "http://localhost:41234/base")
# Plain http beyond loopback is allowed: Tailscale silently, anything else with a warning.
TAILSCALE_HTTP = ("http://100.64.0.1", "http://100.127.255.255:8787", "http://[fd7a:115c:a1e0::1]:8787",
                  "http://metro.tail1234.ts.net", "http://Metro.Tail1234.TS.NET:8787/base",
                  "http://office.metro.ts.net.:8787")
OTHER_HTTP = ("http://metro.example", "http://10.0.0.5:8787", "http://192.168.1.10:8787/base",
              "http://100.128.0.1", "http://100.63.255.255:80", "http://[fe80::1]:8787", "http://ts.net",
              # Real DNS labels, not prefix tests: these are ordinary names.
              "http://localhost-office.example:8787", "http://localhostx:80", "http://127.0.0.1.evil.example:80")
BAD_HTTP = ("http://1.2.3.999", "http://.metro.example", "http://a..b", "http://-x:80", "http://[::]:80",
            "http://[fd7a::1", "http://metro.example:0", "http://metro.example:65536", "http://metro.example:",
            "http://[fd7a:115c:a1e0:::]:8787", "http://[fd7a:115c:a1e0::1::2]",
            # Numeric spellings resolvers read differently (octal, hex, shorthand).
            "http://100.077.0.1", "http://100.00077.0.1:8787", "http://0x64.64.0.1", "http://100.64.1",
            "http://1681915905:8787",
            # Strict authorities and DNS characters.
            "http://[::1]:99]:8787", "http://[::1]x:8787", "http://*.ts.net:8787", "http://box..:8787")
VECTORS = HERE.parent / "crates/url-policy/testdata/host_vectors.json"
HOST_MUTATORS = {"docker", "podman", "sudo", "doas", "pkexec", "su", "systemctl", "apt", "apt-get", "dpkg",
                 "pacman", "dnf", "yum", "rpm", "zypper", "flatpak", "snap"}


def sha(data):
    return hashlib.sha256(data).hexdigest()


def write_exec(path, text):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text)
    path.chmod(0o755)


def build_archive(out_dir, top, files, kind, target, version, extra_members=(), tamper=None, fields=None):
    """A package.py-shaped archive: <top>/... plus RELEASE.json, and its .sha256."""
    manifest = {"kind": kind, "target": target, "version": version,
                "files": {name: sha(data) for name, (data, _) in files.items()}, **(fields or {})}
    if tamper:
        tamper(manifest)
    members = dict(files)
    members["RELEASE.json"] = ((json.dumps(manifest, indent=2, sort_keys=True) + "\n").encode(), 0o644)
    is_zip = top.endswith("windows-x64")
    name = top + (".zip" if is_zip else ".tar.gz")
    path = out_dir / name
    if is_zip:
        with zipfile.ZipFile(path, "w") as z:
            for rel, (data, mode) in sorted(members.items()):
                info = zipfile.ZipInfo(f"{top}/{rel}")
                info.external_attr = (stat.S_IFREG | mode) << 16
                z.writestr(info, data)
    else:
        with tarfile.open(path, "w:gz", format=tarfile.USTAR_FORMAT) as t:
            for rel, (data, mode) in sorted(members.items()):
                info = tarfile.TarInfo(f"{top}/{rel}")
                info.size, info.mode = len(data), mode
                t.addfile(info, io.BytesIO(data))
            for info, data in extra_members:
                t.addfile(info, io.BytesIO(data) if data is not None else None)
    (out_dir / (name + ".sha256")).write_text(f"{sha(path.read_bytes())}  {name}\n")
    return path


def desktop_files(with_menu=True):
    binary = Path(TRUE).read_bytes()
    files = {
        "Metro": (binary, 0o755), "metro-server": (binary, 0o755), "ui/Metro": (binary, 0o755),
        "ui/nsh/app.json": (b"{}", 0o644), "START.txt": (b"start\n", 0o644),
    }
    if with_menu:
        files["install-desktop"] = ((HERE / "install-desktop.sh").read_bytes(), 0o755)
        for dest, source in package.linux_icon_assets().items():
            files[dest] = (source.read_bytes(), 0o644)
    return files


class Sandbox:
    """Throwaway HOME, fake tools on PATH and a call log."""

    def __init__(self, root):
        self.root = root
        self.home = root / "home with space"
        self.home.mkdir()
        self.bin = root / "fakebin"
        self.bin.mkdir()
        self.log = root / "calls.log"
        self.log.touch()
        self.missing = root / "missing-libs"  # fake ldd reports these as missing
        self.os_release = root / "os-release"
        self.os_release.write_text('ID=debian\nVERSION_ID="13"\n')
        write_exec(self.bin / "ldd", f"""#!/bin/sh
[ -s "{self.missing}" ] && while IFS= read -r l; do printf '\\t%s => not found\\n' "$l"; done < "{self.missing}"
exit 0
""")
        for tool in ("sudo", "apt-get", "pacman", "dnf", "systemctl"):
            write_exec(self.bin / tool, f"""#!/bin/sh
printf '%s\\n' "{tool} $*" >> "{self.log}"
case "{tool}:$1" in
    sudo:*) exec "$@" ;;
    apt-get:install|pacman:-S|dnf:install) : > "{self.missing}" ;;
esac
""")
        # Host tools minus anything that could change the system: those are
        # only ever the recording fakes above (or absent).
        self.tools = root / "tools"
        self.tools.mkdir()
        for directory in ("/usr/bin", "/bin"):
            for tool in Path(directory).iterdir():
                if tool.name not in HOST_MUTATORS and not (self.tools / tool.name).exists():
                    (self.tools / tool.name).symlink_to(tool)
        self.env = {
            "PATH": f"{self.bin}:{self.tools}", "HOME": str(self.home), "LANG": "C.UTF-8",
            "METRO_OS_RELEASE_FILE": str(self.os_release),
        }

    def run(self, script, *args, check=False, env=None, stdin=None):
        result = subprocess.run(["/bin/sh", str(script), *map(str, args)], env={**self.env, **(env or {})},
                                cwd=self.root, text=True, capture_output=True, timeout=60, stdin=stdin)
        if check and result.returncode != 0:
            raise AssertionError(f"{script.name} {args} failed:\n{result.stdout}\n{result.stderr}")
        return result

    def calls(self):
        return self.log.read_text().splitlines()

    def reciprocal_published_lock(self, modern, archive, marker):
        # The fixture is the actual published script, not a lock mock.
        name = modern.name
        published = HERE / "test-fixtures" / name.replace(".sh", "-0.4.0.sh")
        sums = (HERE.parent / "crates/release/tests/fixtures/v0.4.0/SHA256SUMS").read_text()
        assert f"{sha(published.read_bytes())}  {name}" in sums.splitlines()
        self.run(published, "install", "--archive", archive, check=True)
        assert marker.read_text() != "metro-update-lock-v2\n"
        tar = shlex.quote(str(self.tools / "tar"))
        probe = self.root / "lock-probe"
        hook = self.bin / "tar"
        for holder, contender in [(published, modern), (modern, published)]:
            nested = shlex.join(["/bin/sh", str(contender), "update", "--archive", str(archive)])
            write_exec(hook, f"""#!/bin/sh
if [ -z "${{METRO_LOCK_PROBING:-}}" ]; then
    METRO_LOCK_PROBING=1 {nested} >{shlex.quote(str(probe))} 2>&1
fi
exec {tar} "$@"
""")
            self.run(holder, "update", "--archive", archive, check=True)
            assert "another install" in probe.read_text(), probe.read_text()
            assert not (marker.parent / ".lock").exists()
        hook.unlink()
        self.run(modern, "update", "--archive", archive, "--migrate-update-lock", check=True)
        assert marker.read_text() == "metro-update-lock-v2\n"
        self.run(published, "update", "--archive", archive, check=True)
        assert marker.read_text() != "metro-update-lock-v2\n"
        lock = marker.parent / ".lock"
        lock.mkdir()
        owner = lock / "owner.metro-lock-v2"
        invalid = "metro-lock-v2:.looks-valid\nforeign bytes"
        owner.write_text(invalid)
        result = self.run(modern, "update", "--archive", archive)
        assert result.returncode and "another install" in result.stderr, result.stderr
        assert owner.read_text() == invalid
        owner.write_text("metro-lock-v2:.interrupted\n")
        self.run(modern, "update", "--archive", archive, check=True)
        assert not lock.exists()


class DesktopInstallerTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        self.box = Sandbox(self.root)
        self.dist = self.root / "downloads with space"
        self.dist.mkdir()
        self.app_root = self.box.home / ".local/share/metro-desktop-app"
        self.data = self.box.home / ".config/metro-desktop"
        self.data.mkdir(parents=True)
        (self.data / "desktop.json").write_text("keep")

    def tearDown(self):
        self.tmp.cleanup()

    def archive(self, version="0.3.0", **kw):
        top = f"Metro-{version}-linux-x64"
        files = kw.pop("files", None) or desktop_files()
        kw.setdefault("fields", {"local_runner": package.LOCAL_RUNNER})
        return build_archive(self.dist, top, files, "desktop", "linux-x64", version, **kw)

    def test_install_update_uninstall_keep_data_and_local_runner_choice(self):
        a = self.archive()
        out = self.box.run(DESKTOP, "install", "--archive", a, check=True).stdout
        self.assertIn("Checksum OK", out)
        current = self.app_root / "current"
        self.assertEqual(os.readlink(current), "versions/0.3.0")
        marker = current / "enable-local-runner"
        self.assertTrue(marker.is_file() and not marker.is_symlink() and marker.stat().st_size == 0)
        entry = self.box.home / ".local/share/applications/dev.metro.desktop.desktop"
        self.assertIn(str(self.app_root / "versions/0.3.0/Metro"), entry.read_text())

        b = self.archive("0.3.1")
        self.box.run(DESKTOP, "update", "--archive", b, "--no-local-runner", check=True)
        self.assertEqual(os.readlink(current), "versions/0.3.1")
        self.assertEqual(sorted(p.name for p in (self.app_root / "versions").iterdir()), ["0.3.0", "0.3.1"])
        self.assertFalse(marker.exists())
        self.box.run(DESKTOP, "update", "--archive", b, check=True)  # keeps "off"
        self.assertFalse(marker.exists())
        self.box.run(DESKTOP, "update", "--archive", b, "--local-runner", check=True)
        self.assertTrue(marker.is_file())
        self.box.run(DESKTOP, "update", "--archive", b, check=True)  # keeps "on"
        self.assertTrue(marker.is_file())
        self.assertIn("Local runner support: on", self.box.run(DESKTOP, "status", check=True).stdout)

        out = self.box.run(DESKTOP, "uninstall", check=True).stdout
        self.assertIn(str(self.data), out)
        self.assertFalse(self.app_root.exists())
        self.assertFalse(entry.exists())
        self.assertEqual((self.data / "desktop.json").read_text(), "keep")
        self.assertEqual(self.box.calls(), [])  # no package manager, sudo or systemctl

    def test_in_app_updates_are_never_clobbered(self):
        self.box.run(DESKTOP, "install", "--archive", self.archive(), check=True)
        journal = self.app_root / ".update.json"
        b = self.archive("0.3.1")
        for phase in ("trial", "committing"):
            journal.write_text(json.dumps({"version": 1, "id": "ab12" * 4, "from": "0.3.0", "to": "0.3.2", "phase": phase, "started_at": 0},
                                          separators=(",", ":")))
            for args in (("update", "--archive", b), ("uninstall",)):
                r = self.box.run(DESKTOP, *args)
                self.assertNotEqual(r.returncode, 0, (phase, args))
                self.assertIn("in the middle of updating itself to 0.3.2", r.stderr, (phase, args))
            self.assertEqual(os.readlink(self.app_root / "current"), "versions/0.3.0")
            self.assertTrue(journal.exists())
        journal.write_text('{"phase":"exploded"}')
        self.assertIn("unknown in-app update state", self.box.run(DESKTOP, "update", "--archive", b).stderr)
        self.assertEqual(journal.read_text(), '{"phase":"exploded"}')
        # The app holding the lock while it stages.
        journal.unlink()
        fd = os.open(self.app_root, os.O_RDONLY | os.O_DIRECTORY)
        try:
            fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
            for args in (("update", "--archive", b), ("uninstall",)):
                self.assertIn("another install is running", self.box.run(DESKTOP, *args).stderr)
        finally:
            os.close(fd)
        # Legacy .lock is respected but never reaped.
        lock = self.app_root / ".lock"
        lock.mkdir()
        (lock / "owner").write_text('{"by":"metro-desktop","pid":1,"started_at":1}')
        r = self.box.run(DESKTOP, "update", "--archive", b)
        self.assertIn("preparing an in-app update right now", r.stderr)
        self.assertTrue(lock.is_dir(), "the app's lock is left alone")
        self.assertIn("preparing an in-app update right now", self.box.run(DESKTOP, "uninstall").stderr)
        (lock / "owner").unlink()
        self.assertIn("another install is running", self.box.run(DESKTOP, "update", "--archive", b).stderr)
        shutil.rmtree(lock)
        # A staged (not started) in-app update is superseded and its journal removed.
        (self.app_root / "versions/0.3.2").mkdir()
        journal.write_text('{"version":1,"id":"ab12ab12ab12ab12","from":"0.3.0","to":"0.3.2","phase":"staged","started_at":0}')
        self.box.run(DESKTOP, "update", "--archive", b, check=True)
        self.assertEqual(os.readlink(self.app_root / "current"), "versions/0.3.1")
        self.assertFalse(journal.exists())
        self.assertFalse((self.app_root / "versions/0.3.2").exists())

    def test_manual_installer_leaves_backup_cleanup_to_the_journal_owner(self):
        self.box.run(DESKTOP, "install", "--archive", self.archive(), check=True)
        journal = self.app_root / ".update.json"
        b = self.archive("0.3.1")
        record = {"version": 2, "id": "ab12" * 4, "from": "0.3.0", "to": "0.3.2", "started_at": 0}
        for extra in ({"phase": "backing_up"},
                      {"phase": "failed", "backup_manifest": "a" * 64, "outcome": "rolled_back"}):
            text = json.dumps(record | extra)
            journal.write_text(text)
            for args in (("update", "--archive", b), ("uninstall",)):
                result = self.box.run(DESKTOP, *args)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("start it once", result.stderr)
            self.assertEqual(journal.read_text(), text)

    def test_malformed_journal_has_read_only_diagnostics_and_preserves_workspace(self):
        self.box.run(DESKTOP, "install", "--archive", self.archive(), check=True)
        journal = self.app_root / ".update.json"
        journal.write_bytes(b"{")
        current = self.app_root / "current"
        backup = self.data / "update/db-snapshot-0123456789abcdef/metro.sqlite3"
        live = self.data / "local/db/metro.sqlite3"
        gate = self.data / "desktop-update.json"
        for path, content in [(backup, b"backup"), (live, b"live"), (gate, b"private gate")]:
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(content)
        archive = self.archive("0.3.1")
        for args in (("status",), ("update", "--archive", archive), ("uninstall",)):
            result = self.box.run(DESKTOP, *args)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("[update_journal_unknown]", result.stderr)
            self.assertIn("read-only diagnosis", result.stderr)
            self.assertIn("https://github.com/wnzn/metro/issues", result.stderr)
            self.assertNotIn("private gate", result.stdout + result.stderr)
            self.assertEqual(journal.read_bytes(), b"{")
            self.assertEqual(os.readlink(current), "versions/0.3.0")
            self.assertEqual(backup.read_bytes(), b"backup")
            self.assertEqual(live.read_bytes(), b"live")
            self.assertEqual(gate.read_bytes(), b"private gate")
        # A matching stage can be reported without giving the installer
        # authority to retire the workspace's separate gate.
        valid = b'{"version":1,"id":"0123456789abcdef","from":"0.3.0","to":"0.3.2","phase":"staged","started_at":0}'
        journal.write_bytes(valid)
        status = self.box.run(DESKTOP, "status", check=True)
        self.assertIn("Update journal phase: staged (read-only diagnosis", status.stdout)
        self.assertIn("[update_recovery_required]", self.box.run(DESKTOP, "update", "--archive", archive).stderr)
        self.assertEqual(journal.read_bytes(), valid)
        self.assertEqual(os.readlink(current), "versions/0.3.0")
        self.assertEqual(gate.read_bytes(), b"private gate")
        self.assertEqual(backup.read_bytes(), b"backup")
        # A gate without its journal is not a reason to select a version or
        # run the installer to reconstruct a missing record.
        journal.unlink()  # simulate lost journal in this disposable fixture
        for args in (("status",), ("update", "--archive", archive), ("uninstall",)):
            result = self.box.run(DESKTOP, *args)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("[update_journal_unknown]", result.stderr)
            self.assertIn("update journal is missing", result.stderr)
            self.assertEqual(os.readlink(current), "versions/0.3.0")
            self.assertEqual(backup.read_bytes(), b"backup")
            self.assertEqual(live.read_bytes(), b"live")
            self.assertEqual(gate.read_bytes(), b"private gate")

    def test_published_desktop_installer_and_the_current_installer_exclude_each_other(self):
        self.box.reciprocal_published_lock(DESKTOP, self.archive(), self.app_root / ".metro-desktop-install")

    def test_update_requires_install_and_old_archives_without_menu_script(self):
        # Like the early 0.2.0 candidates: no menu script, no local_runner capability.
        a = self.archive(files=desktop_files(with_menu=False), fields={})
        r = self.box.run(DESKTOP, "update", "--archive", a)
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("use install", r.stderr)
        out = self.box.run(DESKTOP, "install", "--archive", a, check=True).stdout
        self.assertIn("no applications-menu integration", out)
        self.assertIn("predates it, so no runner will be set up", out)
        self.assertNotIn("Local runner support is on", out)
        self.assertTrue((self.app_root / "current/enable-local-runner").is_file())  # the choice is kept
        self.assertIn("requested (this build predates it", self.box.run(DESKTOP, "status", check=True).stdout)
        out = self.box.run(DESKTOP, "update", "--archive", self.archive("0.3.1"), check=True).stdout
        self.assertIn("Local runner support is on", out)

    def assert_refused(self, archive, message, *extra):
        r = self.box.run(DESKTOP, "install", "--archive", archive, *extra)
        self.assertNotEqual(r.returncode, 0, r.stdout)
        self.assertIn(message, r.stderr)
        self.assertFalse((self.app_root / "current").exists())
        self.assertFalse(self.app_root.exists() and any(self.app_root.iterdir()))

    def test_refuses_bad_checksums_and_tampered_archives(self):
        a = self.archive()
        self.assert_refused(a, "checksum mismatch", "--sha256", "0" * 64)
        Path(f"{a}.sha256").write_text(f"{'1' * 64}  {a.name}\n")
        self.assert_refused(a, "checksum mismatch")
        Path(f"{a}.sha256").unlink()
        self.assert_refused(a, "no checksum")
        sums = self.dist / "SHA256SUMS"
        sums.write_text(f"{sha(a.read_bytes())}  {a.name}\n")
        self.box.run(DESKTOP, "install", "--archive", a, check=True)  # SHA256SUMS fallback works
        self.box.run(DESKTOP, "uninstall", check=True)

        def wrong_hash(m):
            m["files"]["Metro"] = "0" * 64
        self.assert_refused(self.archive("0.4.0", tamper=wrong_hash), "do not match its RELEASE.json")

        def unlisted(m):
            del m["files"]["START.txt"]
        self.assert_refused(self.archive("0.4.1", tamper=unlisted), "does not list")

        link = tarfile.TarInfo("Metro-0.4.2-linux-x64/evil")
        link.type, link.linkname = tarfile.SYMTYPE, "/etc/passwd"
        self.assert_refused(self.archive("0.4.2", extra_members=[(link, None)]), "other than regular files")

        escape = tarfile.TarInfo("Metro-0.4.3-linux-x64/../../escape")
        escape.size = 1
        self.assert_refused(self.archive("0.4.3", extra_members=[(escape, b"x")]), "must all be inside")
        self.assertFalse((self.root / "escape").exists())

        def runner_kind(m):
            m["kind"] = "runner"
        self.assert_refused(self.archive("0.4.4", tamper=runner_kind), "does not describe")

    def test_refuses_foreign_install_directory(self):
        self.app_root.mkdir(parents=True)
        (self.app_root / "someone-elses-file").write_text("x")
        self.assert_refused_keep = self.box.run(DESKTOP, "install", "--archive", self.archive())
        self.assertIn("not created by this installer", self.assert_refused_keep.stderr)
        r = self.box.run(DESKTOP, "uninstall")
        self.assertNotEqual(r.returncode, 0)
        self.assertTrue((self.app_root / "someone-elses-file").exists())

    def test_refuses_foreign_install_directory_with_newline_entry(self):
        self.app_root.mkdir(mode=0o700, parents=True)
        foreign = self.app_root / "\n"
        foreign.write_text("keep")
        result = self.box.run(DESKTOP, "install", "--archive", self.archive())
        self.assertNotEqual(result.returncode, 0, result.stdout)
        self.assertIn("not created by this installer", result.stderr)
        self.assertEqual(list(self.app_root.iterdir()), [foreign])
        self.assertEqual(foreign.read_text(), "keep")

    def test_missing_runtime_explains_then_install_deps_runs_fixed_list(self):
        a = self.archive()
        self.box.missing.write_text("libasound.so.2\n")
        r = self.box.run(DESKTOP, "install", "--archive", a)
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("libasound.so.2", r.stderr)
        self.assertIn("sudo apt-get install --no-install-recommends libgtk-4-1 libwebkitgtk-6.0-4 "
                      "gstreamer1.0-plugins-base libasound2t64", r.stderr)
        self.assertIn("--install-deps", r.stderr)
        self.assertEqual(self.box.calls(), [])
        self.assertFalse(self.app_root.exists())

        self.box.os_release.write_text('ID=cachyos\nID_LIKE=arch\n')
        r = self.box.run(DESKTOP, "install", "--archive", a)
        self.assertIn("sudo pacman -S --needed webkitgtk-6.0 gtk4 gst-plugins-base-libs gst-plugins-base alsa-lib", r.stderr)
        self.assertEqual(self.box.calls(), [])

        self.box.run(DESKTOP, "install", "--archive", a, "--install-deps", check=True)
        self.assertEqual(self.box.calls(), [
            "sudo pacman -S --needed webkitgtk-6.0 gtk4 gst-plugins-base-libs gst-plugins-base alsa-lib",
            "pacman -S --needed webkitgtk-6.0 gtk4 gst-plugins-base-libs gst-plugins-base alsa-lib",
        ])
        self.assertTrue((self.app_root / "current/Metro").is_file())

    def test_install_deps_still_missing_and_unknown_distro(self):
        a = self.archive()
        self.box.os_release.write_text("ID=fedora\n")
        write_exec(self.box.bin / "dnf", f'#!/bin/sh\nprintf "%s\\n" "dnf $*" >> "{self.box.log}"\n')
        self.box.missing.write_text("libwebkitgtk-6.0.so.4\n")
        r = self.box.run(DESKTOP, "install", "--archive", a, "--install-deps")
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("still missing", r.stderr)
        self.assertIn("dnf install webkitgtk6.0 gtk4 gstreamer1-plugins-base alsa-lib", self.box.calls())
        self.assertFalse(self.app_root.exists())
        self.box.os_release.write_text("ID=gentoo\n")
        r = self.box.run(DESKTOP, "install", "--archive", a, "--install-deps")
        self.assertIn("with your distribution's package manager", r.stderr)


def runner_files(fake_runner):
    return {
        "metro-runner": (fake_runner.encode(), 0o755),
        "run-runner": ((HERE / "run-runner.sh").read_bytes(), 0o755),
        "START.txt": (b"start\n", 0o644),
    }


# Prints what the real runner would get, never the token itself.
FAKE_RUNNER = """#!/bin/sh
printf 'url=%s ws=%s token_sha=%s insecure=%s file=%s\\n' "$METRO_SERVER_URL" "$METRO_WORKSPACE" \
  "$(printf %s "$METRO_RUNNER_TOKEN" | sha256sum | cut -c1-16)" "${METRO_ALLOW_INSECURE_HTTP:-unset}" \
  "${METRO_RUNNER_TOKEN_FILE:-unset}"
printf 'NO_PROXY=%s no_proxy=%s HTTP_PROXY=%s\\n' "${NO_PROXY:-unset}" "${no_proxy:-unset}" "${HTTP_PROXY:-unset}"
"""


# The runner script as published in Metro 0.4.0 (before METRO_RUNNER_SELF_UPDATE).
OLD_RUNNER_SCRIPT = HERE / "test-fixtures/install-metro-runner-linux-0.4.0.sh"


class RunnerInstallerTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        self.box = Sandbox(self.root)
        self.archive = build_archive(self.root, "Metro-runner-0.3.0-linux-x64", runner_files(FAKE_RUNNER),
                                     "runner", "linux-x64", "0.3.0")
        self.ws = self.box.home / "work space"
        self.ws.mkdir()
        (self.ws / "spaces/s1").mkdir(parents=True)
        self.token = self.box.home / "runner token"
        self.token.write_text("metro_rt_v2_secret-value")
        self.token.chmod(0o600)
        self.config = self.box.home / ".config/metro-runner/runner.env"
        self.install_root = self.box.home / ".local/share/metro-runner"

    def tearDown(self):
        self.tmp.cleanup()

    def configure(self, url="https://metro.example", **kw):
        return self.box.run(RUNNER, "configure", "--server-url", url, "--workspace", kw.get("ws", self.ws),
                            "--token-file", kw.get("token", self.token))

    def test_published_runner_installer_and_the_current_installer_exclude_each_other(self):
        self.box.reciprocal_published_lock(RUNNER, self.archive, self.install_root / ".metro-runner-install")

    def test_refuses_foreign_install_directory_with_newline_entry(self):
        self.install_root.mkdir(mode=0o700, parents=True)
        foreign = self.install_root / ".lock\n.lock"
        foreign.write_text("keep")
        result = self.box.run(RUNNER, "install", "--archive", self.archive)
        self.assertNotEqual(result.returncode, 0, result.stdout)
        self.assertIn("not created by this installer", result.stderr)
        self.assertEqual(list(self.install_root.iterdir()), [foreign])
        self.assertEqual(foreign.read_text(), "keep")

    def test_full_lifecycle_never_exposes_the_token(self):
        self.box.run(RUNNER, "install", "--archive", self.archive, check=True)
        self.assertEqual(os.readlink(self.install_root / "current"), "versions/0.3.0")
        self.assertEqual(self.configure("https://metro.example/").returncode, 0)
        text = self.config.read_text()
        self.assertEqual(stat.S_IMODE(self.config.stat().st_mode), 0o600)
        self.assertNotIn("secret-value", text)
        self.assertIn('METRO_SERVER_URL="https://metro.example"', text)
        self.assertIn("Everything looks ready", self.box.run(RUNNER, "doctor", check=True).stdout)

        r = self.box.run(RUNNER, "run", check=True, env={"METRO_ALLOW_INSECURE_HTTP": "1", "METRO_RUNNER_TOKEN": "x"})
        expected = sha(b"metro_rt_v2_secret-value")[:16]
        self.assertIn(f"url=https://metro.example ws={self.ws} token_sha={expected} insecure=unset file=unset", r.stdout)
        self.assertNotIn("secret-value", r.stdout + r.stderr)
        # Plain http to a LAN host: a warning at configure time, and the old
        # opt-in passed so runners up to 0.4.0 accept it too.
        r = self.configure("http://192.168.1.10:8787")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(r.stderr.count("isn't encrypted"), 1, r.stderr)
        self.assertIn("192.168.1.10", r.stderr)
        self.assertNotIn("secret-value", r.stdout + r.stderr)
        proxy_env = {"METRO_RUNNER_TOKEN": "x", "HTTP_PROXY": "http://proxy.invalid:3128", "NO_PROXY": "corp.example"}
        r = self.box.run(RUNNER, "run", check=True, env=proxy_env)
        self.assertIn("url=http://192.168.1.10:8787 ", r.stdout)
        self.assertIn("insecure=1 ", r.stdout)
        # An ordinary host keeps the person's proxy settings untouched.
        self.assertIn("NO_PROXY=corp.example no_proxy=unset HTTP_PROXY=http://proxy.invalid:3128", r.stdout)
        # A Tailscale or loopback server is always reached without the proxy,
        # also by runners up to 0.4.0: NO_PROXY gains exactly its host.
        for url, entries in (("http://100.101.102.103:8787", "100.101.102.103"),
                             ("http://[fd7a:115c:a1e0::1]:8787", "[fd7a:115c:a1e0::1],fd7a:115c:a1e0::1"),
                             ("http://office.metro.ts.net.:8787", "office.metro.ts.net."),
                             ("http://127.0.0.1:41234", "127.0.0.1")):
            self.assertEqual(self.configure(url).returncode, 0, url)
            r = self.box.run(RUNNER, "run", check=True, env=proxy_env)
            self.assertIn(f"NO_PROXY=corp.example,{entries} no_proxy=corp.example,{entries} "
                          "HTTP_PROXY=http://proxy.invalid:3128", r.stdout, url)
        r = self.box.run(RUNNER, "run", check=True, env={"METRO_RUNNER_TOKEN": "x"})
        self.assertIn("NO_PROXY=127.0.0.1 no_proxy=127.0.0.1 ", r.stdout)
        self.assertEqual(self.configure("https://metro.example").returncode, 0)

        out = self.box.run(RUNNER, "install-service", check=True).stdout
        self.assertIn("not started", out)
        unit = self.box.home / ".config/systemd/user/metro-runner.service"
        self.assertIn(f'ExecStart="{self.install_root}/install-metro-runner-linux.sh" run', unit.read_text())
        self.assertIn("\nKillMode=mixed\n", unit.read_text())
        self.assertEqual(self.box.calls(), [])  # writing the unit starts nothing

        update = build_archive(self.root, "Metro-runner-0.3.1-linux-x64", runner_files(FAKE_RUNNER),
                               "runner", "linux-x64", "0.3.1")
        out = self.box.run(RUNNER, "update", "--archive", update, check=True).stdout
        self.assertIn("Existing settings kept", out)
        self.assertEqual(os.readlink(self.install_root / "current"), "versions/0.3.1")

        self.box.run(RUNNER, "uninstall", check=True)
        self.assertEqual(self.box.calls(), ["systemctl --user disable --now metro-runner.service",
                                            "systemctl --user daemon-reload"])
        self.assertFalse(self.install_root.exists() or unit.exists())
        self.assertTrue(self.config.exists() and self.token.exists() and (self.ws / "spaces/s1").is_dir())
        self.box.run(RUNNER, "uninstall", "--purge-config", check=True)
        self.assertFalse(self.config.exists())
        self.assertTrue(self.token.exists() and (self.ws / "spaces/s1").is_dir())

    def test_reinstall_configured_runner_without_service(self):
        self.box.run(RUNNER, "install", "--archive", self.archive, check=True)
        self.assertEqual(self.configure().returncode, 0)
        config = self.config.read_bytes()
        token_digest = sha(self.token.read_bytes())
        marker = self.ws / "spaces/s1/keep.txt"
        marker.write_text("keep")

        result = self.box.run(RUNNER, "update", "--archive", self.archive)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn("Existing settings kept", result.stdout)
        self.assertNotIn("Restart it", result.stdout)
        current = self.install_root / "current"
        self.assertEqual(os.readlink(current), "versions/0.3.0")
        self.assertEqual(current.resolve(strict=True), self.install_root.resolve() / "versions/0.3.0")
        self.assertTrue(os.access(current / "metro-runner", os.X_OK))
        self.assertEqual(self.config.read_bytes(), config)

        self.box.run(RUNNER, "uninstall", check=True)
        self.assertFalse(self.install_root.exists() or self.install_root.is_symlink())
        self.assertEqual(self.config.read_bytes(), config)
        self.assertEqual(sha(self.token.read_bytes()), token_digest)
        self.assertEqual(stat.S_IMODE(self.token.stat().st_mode), 0o600)
        self.assertEqual(marker.read_text(), "keep")
        self.assertEqual(self.box.calls(), [])

    def test_manual_runner_install_respects_a_live_update_lock_and_journal(self):
        self.box.run(RUNNER, "install", "--archive", self.archive, check=True)
        fd = os.open(self.install_root, os.O_RDONLY | os.O_DIRECTORY)
        try:
            fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
            self.assertIn("another install is running", self.box.run(RUNNER, "update", "--archive", self.archive).stderr)
            self.assertIn("another install is running", self.box.run(RUNNER, "uninstall").stderr)
            self.assertIn("another install is running", self.configure().stderr)
        finally:
            os.close(fd)
        journal = self.install_root / ".update-pending.json"
        journal.write_text("malformed; leave for recovery")
        self.assertIn("finish recovery", self.box.run(RUNNER, "uninstall").stderr)
        self.assertEqual(journal.read_text(), "malformed; leave for recovery")
        self.assertEqual(os.readlink(self.install_root / "current"), "versions/0.3.0")

    def test_configuration_is_validated(self):
        self.box.run(RUNNER, "install", "--archive", self.archive, check=True)
        for url in ("ftp://x", "https://u:p@metro.example", "http://u:p@metro.example",
                    "https://metro.example/?q", "https://", "https://:443", *BAD_LOOPBACK, *BAD_HTTP):
            r = self.configure(url)
            self.assertNotEqual(r.returncode, 0, url)
        for url in GOOD_LOOPBACK + TAILSCALE_HTTP + ("https://metro.example",):
            r = self.configure(url)
            self.assertEqual(r.returncode, 0, url + r.stderr)
            self.assertNotIn("isn't encrypted", r.stderr, url)
        for url in OTHER_HTTP:
            r = self.configure(url)
            self.assertEqual(r.returncode, 0, url + r.stderr)
            self.assertEqual(r.stderr.count("isn't encrypted"), 1, url)
        self.token.chmod(0o644)
        self.assertIn("mode 600", self.configure().stderr)
        self.token.chmod(0o600)
        link = self.box.home / "token-link"
        link.symlink_to(self.token)
        self.assertIn("not a link", self.configure(token=link).stderr)
        self.assertIn("existing directory", self.configure(ws=self.box.home / "nope").stderr)
        self.assertEqual(self.configure().returncode, 0)
        with self.config.open("a") as f:
            f.write("METRO_RUNNER_TOKEN=inline\n")
        r = self.box.run(RUNNER, "run")
        self.assertIn("unsupported setting METRO_RUNNER_TOKEN", r.stderr)

    def test_self_update_choice(self):
        self.box.run(RUNNER, "install", "--archive", self.archive, check=True)
        # A new configuration: on, with a line saying so.
        r = self.configure()
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn('METRO_RUNNER_SELF_UPDATE="1"', self.config.read_text())
        self.assertIn("Self-update is on", r.stdout)
        self.assertIn("self-update: on", self.box.run(RUNNER, "status", check=True).stdout)
        # Explicit off, then reconfiguring keeps it off.
        args = ["configure", "--server-url", "https://metro.example", "--workspace", self.ws, "--token-file", self.token]
        self.assertEqual(self.box.run(RUNNER, *args, "--self-update", "off").returncode, 0)
        self.assertIn('METRO_RUNNER_SELF_UPDATE="0"', self.config.read_text())
        self.assertEqual(self.configure().returncode, 0)
        self.assertIn('METRO_RUNNER_SELF_UPDATE="0"', self.config.read_text())
        self.assertIn("self-update: off", self.box.run(RUNNER, "status", check=True).stdout)
        # A configuration from before this option stays off.
        self.config.write_text(self.config.read_text().replace('METRO_RUNNER_SELF_UPDATE="0"\n', ""))
        self.assertEqual(self.configure().returncode, 0)
        self.assertIn('METRO_RUNNER_SELF_UPDATE="0"', self.config.read_text())
        # Explicit on, and the run passes it to the runner.
        self.assertEqual(self.box.run(RUNNER, *args, "--self-update", "on").returncode, 0)
        self.assertIn('METRO_RUNNER_SELF_UPDATE="1"', self.config.read_text())
        self.assertEqual(self.box.run(RUNNER, "run").returncode, 0)
        self.assertIn("--self-update must be on or off", self.box.run(RUNNER, *args, "--self-update", "yes").stderr)

    def test_configure_upgrades_an_old_installed_script_copy(self):
        # The script as shipped before METRO_RUNNER_SELF_UPDATE existed (0.4.0).
        old = self.root / "old" / "install-metro-runner-linux.sh"
        old.parent.mkdir()
        old.write_bytes(OLD_RUNNER_SCRIPT.read_bytes())
        old.chmod(0o755)
        self.assertNotIn(b"METRO_RUNNER_SELF_UPDATE", old.read_bytes())
        self.box.run(old, "install", "--archive", self.archive, check=True)
        installed = self.install_root / "install-metro-runner-linux.sh"
        self.assertEqual(installed.read_bytes(), old.read_bytes())
        # Configuring with the new script writes the new key and replaces the old copy...
        r = self.configure()
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn('METRO_RUNNER_SELF_UPDATE="1"', self.config.read_text())
        self.assertEqual(installed.read_bytes(), RUNNER.read_bytes())
        self.assertIn("Updated the installed copy", r.stdout)
        # ...so the installed copy (what the unit runs) accepts the settings.
        r = self.box.run(installed, "run")
        self.assertEqual(r.returncode, 0, r.stderr)
        # A copy with both capabilities is left alone.
        self.assertNotIn("Updated the installed copy", self.configure().stdout)

    def test_configure_refreshes_an_update_aware_script_without_http_support(self):
        self.box.run(RUNNER, "install", "--archive", self.archive, check=True)
        installed = self.install_root / RUNNER.name
        write_exec(installed, "#!/bin/sh\n# METRO_RUNNER_SELF_UPDATE\nexit 1\n")
        marker = self.install_root / ".metro-runner-install"
        before = marker.read_bytes()
        result = self.configure("http://100.101.102.103:8787")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(installed.read_bytes(), RUNNER.read_bytes())
        self.assertEqual(marker.read_bytes(), before)
        run = self.box.run(installed, "run", check=True, env={"NO_PROXY": "corp.example"})
        self.assertIn("insecure=1 ", run.stdout)
        self.assertIn("NO_PROXY=corp.example,100.101.102.103 ", run.stdout)
        self.assertFalse((self.install_root / ".lock").exists())

    def test_refuses_desktop_archive_and_bad_checksum(self):
        desk = build_archive(self.root, "Metro-runner-0.3.2-linux-x64", runner_files(FAKE_RUNNER),
                             "desktop", "linux-x64", "0.3.2")
        self.assertIn("does not describe", self.box.run(RUNNER, "install", "--archive", desk).stderr)
        r = self.box.run(RUNNER, "install", "--archive", self.archive, "--sha256", "a" * 64)
        self.assertIn("checksum mismatch", r.stderr)
        self.assertIn("not configured", self.box.run(RUNNER, "doctor").stdout)


FAKE_DOCKER = r"""#!/bin/sh
printf '%s\n' "docker $*" >> "{log}"
state="{state}"
case "$1 $2" in
    "info "*) exit 0 ;;
    "image inspect") [ -f "$state/image" ] ;;
    "pull "*) : > "$state/image" ;;
    "volume inspect") [ -f "$state/volume" ] ;;
    "volume create") : > "$state/volume"; echo "$3" ;;
    "container inspect")
        [ -f "$state/container" ] || exit 1
        case "$*" in *managed-by*) cat "$state/container" ;; *Running*) echo false ;; *) echo ok ;; esac ;;
    "rm -f") rm -f "$state/container" ;;
    "stop "*|"start "*) exit 0 ;;
    "run -d") echo "{label}" > "$state/container"; echo id ;;
    "run --rm") exit 0 ;;
    *) exit 0 ;;
esac
"""


class ContainerScriptTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        self.box = Sandbox(self.root)
        self.state = self.root / "engine"
        self.state.mkdir()
        self.fake_docker("metro-runner-container")
        self.token = self.box.home / "runner token"
        self.token.write_text("metro_rt_v2_secret-value")
        self.token.chmod(0o600)
        self.config = self.box.home / ".config/metro-runner/container.env"

    def tearDown(self):
        self.tmp.cleanup()

    def fake_docker(self, label):
        write_exec(self.box.bin / "docker", FAKE_DOCKER.format(log=self.box.log, state=self.state, label=label))

    def docker_calls(self):
        return [c for c in self.box.calls() if c.startswith("docker ")]

    def test_setup_start_update_remove(self):
        r = self.box.run(CONTAINER, "setup", "--server-url", "https://metro.example", "--token-file", self.token,
                         "--version", "0.3.0", check=True)
        self.assertNotIn("secret-value", r.stdout + r.stderr + self.config.read_text())
        self.assertEqual(stat.S_IMODE(self.config.stat().st_mode), 0o600)
        calls = self.docker_calls()
        self.assertIn("docker pull ghcr.io/wnzn/metro-runner:v0.3.0", calls)
        self.assertIn("docker volume create metro-runner-workspace", calls)
        self.assertTrue(any(c.startswith("docker run --rm") and 'test -r "$1" && test -s "$1" metro-probe '
                            "/run/secrets/metro_runner_token" in c
                            for c in calls))
        self.box.run(CONTAINER, "start", check=True)
        run = next(c for c in self.docker_calls() if c.startswith("docker run -d"))
        self.assertNotIn("secret-value", "\n".join(self.box.calls()))
        for part in ("--restart unless-stopped", "--read-only", "--cap-drop ALL",
                     "--security-opt no-new-privileges:true",
                     "type=volume,source=metro-runner-workspace,target=/workspace",
                     f"type=bind,source={self.token},target=/run/secrets/metro_runner_token,readonly",
                     "METRO_SERVER_URL=https://metro.example"):
            self.assertIn(part, run)
        for forbidden in (" -p ", "--publish", "--network=host", "METRO_ALLOW_INSECURE_HTTP", "--privileged"):
            self.assertNotIn(forbidden, run)

        self.box.run(CONTAINER, "update", "--version", "0.3.1", check=True)
        self.assertIn("IMAGE=ghcr.io/wnzn/metro-runner:v0.3.1", self.config.read_text())
        self.assertIn("docker rm -f metro-runner", self.docker_calls())
        self.box.run(CONTAINER, "remove", "--purge-config", check=True)
        self.assertFalse(self.config.exists())
        self.assertFalse(any("volume rm" in c for c in self.docker_calls()))
        self.assertTrue(self.token.exists())

    def test_plain_http_elsewhere_warns_and_uses_the_default_network(self):
        r = self.box.run(CONTAINER, "setup", "--server-url", "http://192.168.1.10:8787", "--token-file", self.token,
                         "--version", "0.3.0", check=True)
        self.assertEqual(r.stderr.count("isn't encrypted"), 1, r.stderr)
        self.assertIn("192.168.1.10", r.stderr)
        self.assertNotIn("secret-value", r.stdout + r.stderr)
        self.assertIn("NETWORK=default", self.config.read_text())
        self.box.run(CONTAINER, "start", check=True)
        run = next(c for c in self.docker_calls() if c.startswith("docker run -d"))
        self.assertNotIn("--network=host", run)
        self.assertIn("METRO_SERVER_URL=http://192.168.1.10:8787", run)
        self.assertIn("--env METRO_ALLOW_INSECURE_HTTP=1", run)  # for runner images up to 0.4.0
        # An ordinary host keeps the engine's proxy settings.
        self.assertNotIn("--env NO_PROXY", run)
        self.assertNotIn("--env METRO_DIRECT_NO_PROXY", run)
        # Checking the URL never touches the script's own settings.
        self.assertIn("--name metro-runner ", run)
        self.assertIn("NAME=metro-runner\n", self.config.read_text())
        self.assertFalse(any("/dev/tcp/" in c for c in self.docker_calls()))
        self.box.run(CONTAINER, "remove", check=True)

        for url in TAILSCALE_HTTP:
            r = self.box.run(CONTAINER, "setup", "--server-url", url, "--token-file", self.token, "--image", "m:ci",
                             check=True)
            self.assertNotIn("isn't encrypted", r.stderr, url)
            self.assertIn("NETWORK=default", self.config.read_text())
        # A Tailscale server is reached without any proxy the engine injects.
        self.box.run(CONTAINER, "setup", "--server-url", "http://[fd7a:115c:a1e0::1]:8787", "--token-file", self.token,
                     "--image", "m:ci", check=True)
        self.box.run(CONTAINER, "start", check=True)
        run = [c for c in self.docker_calls() if c.startswith("docker run -d")][-1]
        entries = "[fd7a:115c:a1e0::1],fd7a:115c:a1e0::1"
        self.assertIn(f"--env METRO_DIRECT_NO_PROXY={entries} ", run)
        self.assertNotIn("--env NO_PROXY", run)  # the container's own exclusions are kept (entry script)
        self.box.run(CONTAINER, "remove", check=True)
        for url in BAD_HTTP:
            r = self.box.run(CONTAINER, "setup", "--server-url", url, "--token-file", self.token, "--image", "m:ci")
            self.assertNotEqual(r.returncode, 0, url)

    def test_loopback_uses_host_network(self):
        self.box.run(CONTAINER, "setup", "--server-url", "http://127.0.0.1:41234", "--token-file", self.token,
                     "--image", "metro-runner:ci", check=True)
        # The probe is fixed text; the host and port reach it as arguments.
        self.assertTrue(any("--network=host" in c and 'exec 3<>"/dev/tcp/$1/$2" metro-probe 127.0.0.1 41234' in c
                            for c in self.docker_calls()))
        self.box.run(CONTAINER, "start", check=True)
        run = next(c for c in self.docker_calls() if c.startswith("docker run -d"))
        self.assertIn("--network=host", run)
        self.assertNotIn("METRO_ALLOW_INSECURE_HTTP", run)
        self.assertIn("--env METRO_DIRECT_NO_PROXY=127.0.0.1 ", run)

    def test_loopback_urls_are_exact_literals_with_a_port(self):
        for url in BAD_LOOPBACK:
            r = self.box.run(CONTAINER, "setup", "--server-url", url, "--token-file", self.token, "--image", "m:ci")
            self.assertNotEqual(r.returncode, 0, url)
        self.assertEqual(self.docker_calls(), [])
        for url in GOOD_LOOPBACK:
            self.box.run(CONTAINER, "setup", "--server-url", url, "--token-file", self.token, "--image", "m:ci",
                         check=True)
            self.assertIn("NETWORK=host", self.config.read_text())
        self.assertTrue(any('"/dev/tcp/$1/$2" metro-probe ::1 65535' in c for c in self.docker_calls()))

    def test_token_file_checks_and_foreign_container(self):
        self.token.chmod(0o640)
        r = self.box.run(CONTAINER, "setup", "--server-url", "https://m.example", "--token-file", self.token,
                         "--version", "0.3.0")
        self.assertIn("mode 600", r.stderr)
        self.token.chmod(0o600)
        self.box.run(CONTAINER, "setup", "--server-url", "https://m.example", "--token-file", self.token,
                     "--version", "0.3.0", check=True)
        (self.state / "container").write_text("someone-else\n")
        r = self.box.run(CONTAINER, "remove")
        self.assertIn("not created by this script", r.stderr)
        self.assertTrue((self.state / "container").exists())

    def test_missing_engine_fails_clearly(self):
        (self.box.bin / "docker").unlink()
        r = self.box.run(CONTAINER, "setup", "--server-url", "https://m.example", "--token-file", self.token,
                         "--version", "0.3.0")
        self.assertIn("Docker or Podman is required", r.stderr)


def url_rule_block(script, comment):
    """The installer's own URL rule, between its url-rule markers."""
    text = script.read_text()
    begin, end = text.index(f"{comment} url-rule:begin"), text.index(f"{comment} url-rule:end")
    return text[begin:end]


def vector_cases():
    """(url, expected) for every shared host vector: loopback, tailscale, other or refused."""
    hosts = json.loads(VECTORS.read_text())["hosts"]
    assert len(hosts) > 40
    return [(f"http://{v['host']}:8787", v.get("installer", v["class"])) for v in hosts]


class UrlRuleVectorTests(unittest.TestCase):
    """The installers classify every shared host vector like metro-url-policy,
    the desktop app and the admin panel (crates/url-policy/testdata/host_vectors.json)."""

    def check(self, got_lines, cases):
        self.assertEqual(len(got_lines), len(cases), got_lines)
        wrong = [f"{u}: {g}, expected {e}" for (u, e), g in zip(cases, got_lines) if g != e]
        self.assertEqual(wrong, [])

    def test_shell_scripts(self):
        """Under every POSIX-ish shell present (sh, dash, bash), from a directory
        holding a file, so a stray pathname expansion would show (*.ts.net)."""
        cases = vector_cases()
        shells = [sh for sh in ("sh", "dash", "bash") if shutil.which(sh)]
        self.assertIn("sh", shells)
        for script in (RUNNER, CONTAINER):
            for sh in shells:
                with self.subTest(script=script.name, shell=sh), tempfile.TemporaryDirectory() as d, \
                        tempfile.TemporaryDirectory() as cwd:
                    (Path(cwd) / "sample").write_text("")
                    harness = Path(d) / "rule.sh"
                    harness.write_text("PROG=t\n" + url_rule_block(script, "#") +
                                       'for u in "$@"; do if http_class "$u"; then echo "$url_class"; '
                                       'else echo refused; fi; done\n')
                    r = subprocess.run([sh, harness, *[u for u, _ in cases]], text=True, capture_output=True,
                                       check=True, cwd=cwd)
                    self.check(r.stdout.splitlines(), cases)

    @unittest.skipUnless(shutil.which("pwsh"), "PowerShell 7 (pwsh) is not installed")
    def test_powershell_script(self):
        cases = vector_cases()
        with tempfile.TemporaryDirectory() as d:
            harness = Path(d) / "rule.ps1"
            harness.write_text("$Prog = 't'\nfunction Fail([string] $Message) { throw $Message }\n" +
                               url_rule_block(CONTAINER_PS1, "#") +
                               "foreach ($u in $args) { try { Test-Url $u } catch { 'refused' } }\n")
            r = subprocess.run(["pwsh", "-NoLogo", "-NoProfile", "-NonInteractive", "-File", harness,
                                *[u for u, _ in cases]], text=True, capture_output=True, timeout=120, check=True)
            self.check(r.stdout.splitlines(), cases)

    @unittest.skipUnless(shutil.which("pwsh"), "PowerShell 7 (pwsh) is not installed")
    def test_powershell_direct_args(self):
        with tempfile.TemporaryDirectory() as d:
            harness = Path(d) / "direct.ps1"
            harness.write_text("$Prog = 't'\nfunction Fail([string] $Message) { throw $Message }\n" +
                               url_rule_block(CONTAINER_PS1, "#") +
                               "foreach ($u in $args) { (Get-DirectArgs ([pscustomobject]@{ ServerUrl = $u })) -join ' ' }\n")
            urls = ["http://100.101.102.103:8787", "http://[fd7a:115c:a1e0::1]:8787", "http://127.0.0.1:41234",
                    "http://192.168.1.10:8787", "https://metro.example"]
            r = subprocess.run(["pwsh", "-NoLogo", "-NoProfile", "-NonInteractive", "-File", harness, *urls],
                               text=True, capture_output=True, timeout=120, check=True)
            self.assertEqual(r.stdout.splitlines(), [
                "--env METRO_DIRECT_NO_PROXY=100.101.102.103",
                "--env METRO_DIRECT_NO_PROXY=[fd7a:115c:a1e0::1],fd7a:115c:a1e0::1",
                "--env METRO_DIRECT_NO_PROXY=127.0.0.1",
                "", "",
            ])


def runner_entry(script):
    """The container entry text of metro-runner-container.sh / .ps1."""
    text = script.read_text()
    if script.suffix == ".ps1":
        return text.split("$RunnerEntry = '", 1)[1].split("'\n", 1)[0]
    return text.split("RUNNER_ENTRY='", 1)[1].split("'\n", 1)[0]


class ContainerEntryTests(unittest.TestCase):
    """The runner container's fixed entry script, run here with sh."""

    def run_entry(self, env, *, script=CONTAINER, shell="sh"):
        self.assertEqual(runner_entry(CONTAINER), runner_entry(CONTAINER_PS1),
                         "the .sh and .ps1 entries must be the same text")
        entry = runner_entry(script)
        with tempfile.TemporaryDirectory() as d:
            token = Path(d) / "token"
            token.touch(mode=0o600)
            token.write_text("metro_rt_v2_secret-value\n")
            # Only the secret's path and the final exec are swapped for the test.
            local = entry.replace("/run/secrets/metro_runner_token", str(token)).replace(
                "exec /usr/local/bin/metro-runner", 'printf "NO_PROXY=%s|no_proxy=%s|direct=%s\\n" '
                '"${NO_PROXY-unset}" "${no_proxy-unset}" "${METRO_DIRECT_NO_PROXY-unset}"')
            return subprocess.run([shell, "-c", local], text=True, capture_output=True, check=True,
                                  env={"PATH": os.environ["PATH"], **env}).stdout.strip()

    def test_metro_host_is_appended_and_engine_exclusions_survive(self):
        self.assertEqual(self.run_entry({"NO_PROXY": "corp.internal,.svc", "METRO_DIRECT_NO_PROXY": "100.101.102.103"}),
                         "NO_PROXY=corp.internal,.svc,100.101.102.103|no_proxy=corp.internal,.svc,100.101.102.103|direct=unset")
        # Docker may inject only the lowercase form.
        self.assertEqual(self.run_entry({"no_proxy": "corp.internal", "METRO_DIRECT_NO_PROXY": "[fd7a::1],fd7a::1"}),
                         "NO_PROXY=corp.internal,[fd7a::1],fd7a::1|no_proxy=corp.internal,[fd7a::1],fd7a::1|direct=unset")
        self.assertEqual(self.run_entry({"METRO_DIRECT_NO_PROXY": "127.0.0.1"}),
                         "NO_PROXY=127.0.0.1|no_proxy=127.0.0.1|direct=unset")
        # An ordinary destination: the engine's settings stay exactly as they were.
        self.assertEqual(self.run_entry({"NO_PROXY": "corp.internal"}),
                         "NO_PROXY=corp.internal|no_proxy=unset|direct=unset")

    def test_empty_uppercase_exclusions_do_not_inherit_lowercase_exclusions(self):
        for script in (CONTAINER, CONTAINER_PS1):
            for shell in ("sh", "dash", "bash"):
                if shutil.which(shell):
                    with self.subTest(script=script.name, shell=shell):
                        got = self.run_entry({"NO_PROXY": "", "no_proxy": "corp.internal",
                                              "METRO_DIRECT_NO_PROXY": "127.0.0.1"}, script=script, shell=shell)
                        self.assertEqual(got, "NO_PROXY=127.0.0.1|no_proxy=127.0.0.1|direct=unset")


class MacosInstallerTests(unittest.TestCase):
    """Installer logic only, with recording stand-ins for the macOS tools.

    Nothing is launched: the native CI job is the only place Metro.app runs.
    """

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        self.box = Sandbox(self.root)
        fakes = {
            "uname": 'case "$1" in -s) echo Darwin ;; -m) echo arm64 ;; *) echo Darwin ;; esac',
            "sw_vers": "echo 15.1",
            "codesign": f'printf "%s\\n" "codesign $*" >> "{self.box.log}"',
            "plutil": "echo dev.metro.desktop",
            "ps": "exit 0",
            # Gatekeeper stand-ins: record the call; fail when the test asks for it.
            "xcrun": f'printf "%s\\n" "xcrun $*" >> "{self.box.log}"; [ ! -e "{self.root}/no-ticket" ]',
            "spctl": f'printf "%s\\n" "spctl $*" >> "{self.box.log}"; [ ! -e "{self.root}/gatekeeper-rejects" ]',
        }
        for name, body in fakes.items():
            write_exec(self.box.bin / name, f"#!/bin/sh\n{body}\n")
        self.install = self.box.home / "Applications/Metro Desktop"
        self.state = self.box.home / "Library/Application Support/Metro/Installer"
        self.data = self.box.home / "Library/Application Support/Metro/Desktop"
        self.data.mkdir(parents=True)
        (self.data / "desktop.json").write_text("keep")

    def tearDown(self):
        self.tmp.cleanup()

    def archive(self, arch="arm64", version="0.3.0", signing="adhoc"):
        exe = b"\xcf\xfa\xed\xfe macho"
        files = {
            "Metro.app/Contents/Info.plist": (b"<plist/>", 0o644),
            "Metro.app/Contents/MacOS/Metro": (exe + b"launcher", 0o755),
            "Metro.app/Contents/MacOS/metro-server": (exe + b"server", 0o755),
            "Metro.app/Contents/Helpers/MetroUI.app/Contents/MacOS/Metro": (exe + b"ui", 0o755),
            "START.txt": (b"preview", 0o644), "licenses/NSH-LICENSE-APACHE.txt": (b"license", 0o644),
        }

        def adhoc(m):
            if signing is None:
                m.pop("signing", None)
            else:
                m["signing"] = signing
        return build_archive(self.root, f"Metro-{version}-macos-{arch}", files, "desktop", f"macos-{arch}",
                             version, tamper=adhoc)

    def test_install_folder_holds_only_the_app_and_marker(self):
        a = self.archive()
        out = self.box.run(MACOS, "install", "--archive", a, check=True).stdout
        self.assertIn("ad hoc signed preview", out)
        self.assertEqual(sorted(p.name for p in self.install.iterdir()), ["Metro.app", "enable-local-runner"])
        self.assertEqual(stat.S_IMODE(self.install.stat().st_mode), 0o700)
        self.assertEqual((self.install / "enable-local-runner").stat().st_size, 0)
        self.assertEqual(sorted(p.name for p in self.install.parent.iterdir()), ["Metro Desktop"])  # no leftovers
        self.assertTrue((self.state / "RELEASE.json").is_file() and (self.state / "licenses").is_dir())
        self.assertIn(f"codesign --verify --deep --strict {self.install.parent}/.metro-desktop-stage.",
                      "\n".join(self.box.calls()))

        self.box.run(MACOS, "update", "--archive", self.archive(version="0.3.1"), "--no-local-runner", check=True)
        self.assertEqual(sorted(p.name for p in self.install.iterdir()), ["Metro.app"])
        self.box.run(MACOS, "update", "--archive", self.archive(version="0.3.1"), check=True)  # keeps "off"
        self.assertEqual(sorted(p.name for p in self.install.iterdir()), ["Metro.app"])
        self.assertIn("Metro 0.3.1", self.box.run(MACOS, "status", check=True).stdout)

        (self.install / ".DS_Store").write_bytes(b"finder")
        self.box.run(MACOS, "update", "--archive", self.archive(version="0.3.1"), "--local-runner", check=True)
        (self.install / "notes.txt").write_text("mine")
        r = self.box.run(MACOS, "uninstall")
        self.assertIn("did not put there", r.stderr)
        (self.install / "notes.txt").unlink()
        self.box.run(MACOS, "uninstall", check=True)
        self.assertFalse(self.install.exists() or self.state.exists())
        self.assertEqual((self.data / "desktop.json").read_text(), "keep")

    def test_notarized_release_needs_its_ticket_and_gatekeeper(self):
        a = self.archive(signing="developer-id")
        out = self.box.run(MACOS, "install", "--archive", a, check=True).stdout
        self.assertIn("Developer ID signed and notarized", out)
        calls = "\n".join(self.box.calls())
        self.assertIn(f"xcrun stapler validate {self.install.parent}/.metro-desktop-stage.", calls)
        self.assertIn(f"spctl --assess --type execute {self.install.parent}/.metro-desktop-stage.", calls)
        for marker, message in (("no-ticket", "no valid stapled notarization ticket"),
                                ("gatekeeper-rejects", "Gatekeeper does not accept")):
            (self.root / marker).touch()
            r = self.box.run(MACOS, "update", "--archive", self.archive(version="0.3.1", signing="developer-id"))
            self.assertIn(message, r.stderr)
            self.assertIn("Metro 0.3.0", self.box.run(MACOS, "status", check=True).stdout)  # unchanged
            (self.root / marker).unlink()
        # The installer never touches quarantine or Gatekeeper settings.
        self.assertFalse(any(c.startswith(("xattr", "spctl --master", "spctl --add")) for c in self.box.calls()))

    def test_unknown_signing_is_refused(self):
        for signing in (None, "self-signed"):
            r = self.box.run(MACOS, "install", "--archive", self.archive(signing=signing))
            self.assertIn("does not say how Metro.app is signed", r.stderr)
            self.assertFalse((self.install / "Metro.app").exists())

    def test_wrong_architecture_and_tampering_are_refused(self):
        r = self.box.run(MACOS, "install", "--archive", self.archive("x64"))
        self.assertIn("use the macos-arm64 archive", r.stderr)
        a = self.archive()
        r = self.box.run(MACOS, "install", "--archive", a, "--sha256", "f" * 64)
        self.assertIn("checksum mismatch", r.stderr)
        self.assertFalse(self.install.exists())

    def test_refuses_non_macos_hosts(self):
        with tempfile.TemporaryDirectory() as d:
            box = Sandbox(Path(d))
            a = Path(d) / "Metro-0.3.0-macos-arm64.tar.gz"
            a.write_bytes(b"x")
            r = box.run(MACOS, "install", "--archive", a)
            self.assertNotEqual(r.returncode, 0)
            self.assertIn("for macOS", r.stderr)


class WindowsInAppUpdateGuardTests(unittest.TestCase):
    """Static checks (pwsh isn't needed): install and uninstall check the
    journal under the installer lock before changing anything."""

    def test_guard_runs_before_any_change(self):
        text = WINDOWS.read_text()
        install = text[text.index("function Install-Metro {"):text.index("function Uninstall-Metro {")]
        uninstall = text[text.index("function Uninstall-Metro {"):]
        self.assertLess(install.index("$lock = Enter-InstallLock"), install.index("Assert-NoInAppUpdate"))
        self.assertLess(install.index("Assert-NoInAppUpdate"), install.index("Set-Content"))
        self.assertLess(uninstall.index("$lock = Enter-InstallLock"), uninstall.index("Assert-NoInAppUpdate"))
        self.assertLess(uninstall.index("Assert-NoInAppUpdate"), uninstall.index("Remove-Item"))
        self.assertIn("$lock.Dispose()", uninstall)
        guard = text[text.index("function Assert-NoInAppUpdate"):text.index("function Get-LockBusyMessage")]
        self.assertIn("@('trial', 'committing', 'rolling_back')", guard)
        self.assertIn("$handle.Lock(0, 1)", text)
        self.assertIn('"by":"metro-desktop"', text)
        self.assertLess(install.index("Remove-Item -LiteralPath (Join-Path $Root '.update.json')"),
                        install.index("Keep a copy of this script"))


    def test_managed_layout_and_migration(self):
        text = WINDOWS.read_text()
        install = text[text.index("function Install-Metro {"):text.index("function Uninstall-Metro {")]
        # The shortcut and the Installed-apps entry use the stable entry point.
        self.assertIn("$exe = Join-Path $Root 'Metro.exe'", install)
        self.assertIn("Set-FileAtomic (Join-Path $target 'Metro.exe') $null $exe", install)
        self.assertIn("$lnk.WorkingDirectory = $Root", install)
        self.assertIn("DisplayIcon = $exe", install)
        # In-app updates are turned on last, after every other change.
        migrate = install.index("Set-FileAtomic $null ([Text.Encoding]::ASCII.GetBytes($Migrated))")
        for before in ("[IO.File]::Replace($tmp, $current", "$lnk.Save()", "Set-ItemProperty -Path $UninstallKey -Name NoRepair"):
            self.assertLess(install.index(before), migrate, before)
        self.assertIn('$Migrated = "metro-update-lock-v2`n"', text)
        # A running entry point counts as running Metro.
        running = text[text.index("function Test-Running"):text.index("function Get-Current")]
        self.assertNotIn("'versions'", running)
        # The reader knows everything the app journals.
        reader = text[text.index("function Read-UpdateJournal"):text.index("function Assert-NoInAppUpdate")]
        for field in ("'backup_manifest'", "'backing_up'", "@(1, 2)", "'cleanup'"):
            self.assertIn(field, reader)
        self.assertIn("desktop-update.json", text)

    def test_reader_fields_match_the_app_journal(self):
        """The script reader's known fields are the Rust `Journal` fields a
        script install can hold: `source_pid` is MSI-only and the app itself
        rejects it in `<root>/.update.json`. The in-app MSI journal
        (update/msi-update.json, `MsiJournal`) is not in the install root."""
        import re
        text = WINDOWS.read_text()
        reader = text[text.index("function Read-UpdateJournal"):text.index("function Assert-NoInAppUpdate")]
        known = re.search(r"\$known = @\(([^)]*)\)", reader).group(1)
        ps = set(re.findall(r"'([a-z_]+)'", known))
        rust = (HERE.parent / "crates/connector/src/desktop/update/install.rs").read_text()
        body = rust[rust.index("pub struct Journal {"):]
        body = body[:body.index("\n}\n")]
        fields = set(re.findall(r"(?m)^\s*pub ([a-z_]+):", body))
        self.assertIn("source_pid", fields)
        self.assertIn("(msi || (phase != \"installing\" && self.source_pid.is_none()))", rust)
        self.assertEqual(ps, fields - {"source_pid"})


@unittest.skipUnless(shutil.which("pwsh"), "PowerShell 7 (pwsh) is not installed")
class PowerShellTests(unittest.TestCase):
    def pwsh(self, *args, env=None):
        return subprocess.run(["pwsh", "-NoLogo", "-NoProfile", "-NonInteractive", *map(str, args)],
                              text=True, capture_output=True, timeout=120, env={**os.environ, **(env or {})})

    def test_scripts_parse(self):
        for script in (WINDOWS, CONTAINER_PS1):
            r = self.pwsh("-Command", f"$e=$null; [System.Management.Automation.Language.Parser]::ParseFile("
                                      f"'{script}', [ref]$null, [ref]$e) | Out-Null; if ($e) {{ $e; exit 1 }}")
            self.assertEqual(r.returncode, 0, r.stdout + r.stderr)

    def test_windows_update_replaces_existing_pointer_without_backup(self):
        # Run the installer's actual pointer write without the Windows-only
        # prerequisite, shortcut and registry operations.
        text = WINDOWS.read_text()
        start = text.index("$current = Join-Path $Root 'current.txt'")
        end = text.index("if ($stagedVersion", start)
        with tempfile.TemporaryDirectory(prefix="metro pointer ") as d:
            root = Path(d) / "install"
            stage = root / "stage"
            stage.mkdir(parents=True)
            current = root / "current.txt"
            current.write_bytes(b"0.4.0")
            harness = Path(d) / "pointer.ps1"
            harness.write_text("param($Root, $stage, $version)\n$ErrorActionPreference = 'Stop'\n"
                               + text[start:end])
            r = self.pwsh("-File", harness, root, stage, "0.5.0")
            self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
            self.assertEqual(current.read_bytes(), b"0.5.0")
            self.assertEqual(set(root.rglob("*")), {current, stage})

    def test_published_windows_installer_and_current_installer_exclude_each_other(self):
        published = HERE / "test-fixtures/install-metro-windows-0.4.0.ps1"
        sums = (HERE.parent / "crates/release/tests/fixtures/v0.4.0/SHA256SUMS").read_text()
        self.assertIn(f"{sha(published.read_bytes())}  {WINDOWS.name}", sums.splitlines())
        with tempfile.TemporaryDirectory() as d:
            dest = Path(d) / "install"
            dest.mkdir()
            (dest / ".metro-desktop-install").write_text("managed\n")
            archive = Path(d) / "Metro-0.4.0-windows-x64.zip"
            archive.write_bytes(b"not extracted")
            harness = Path(d) / "hold.ps1"
            # Run the unmodified Install-Metro body and its lock functions
            # from each script; intercept prerequisite probes and stop at
            # extraction, before any Windows-only install operations.
            harness.write_text(r"""
param($Installer, $Root, $Archive, $Contender)
$ErrorActionPreference = 'Stop'
$Action = 'Install'
$Mark = '.metro-desktop-install'
$Sha256 = (Get-FileHash -LiteralPath $Archive -Algorithm SHA256).Hash
$Quiet = $true
$UserData = Join-Path $Root 'unused'
$WorkspaceData = $UserData
$tokens = $null
$errors = $null
$ast = [System.Management.Automation.Language.Parser]::ParseFile($Installer, [ref]$tokens, [ref]$errors)
if ($errors) { throw 'could not parse installer' }
$excluded = 'Test-Prerequisites', 'Get-MsiManagedMetro', 'Expand-Verified'
foreach ($def in $ast.EndBlock.Statements) {
    if ($def -is [System.Management.Automation.Language.FunctionDefinitionAst] -and $def.Name -notin $excluded) {
        . ([scriptblock]::Create($def.Extent.Text))
    }
}
function Test-Prerequisites {}
function Get-MsiManagedMetro {}
function Expand-Verified {
    if (-not $Contender) { throw 'contender got past the lock' }
    $child = Join-Path $PSHOME 'pwsh'
    $probe = & $child -NoProfile -NonInteractive -File $PSCommandPath $Contender $Root $Archive
    if ($LASTEXITCODE -ne 0 -or $probe -notmatch 'another install is running') { throw "lock not honored: $probe" }
    throw 'fixture stopped after verifying exclusion'
}
try {
    Install-Metro
    throw 'unexpected install result'
} catch {
    $message = $_.Exception.Message
    if ($message -match 'another install is running|fixture stopped after verifying exclusion') {
        Write-Output $message
        exit 0
    }
    throw
}
""")
            for holder, contender in ((published, WINDOWS), (WINDOWS, published)):
                with self.subTest(holder=holder.name):
                    result = self.pwsh("-File", harness, holder, dest, archive, contender)
                    self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
                    self.assertIn("fixture stopped after verifying exclusion", result.stdout)
                    self.assertFalse((dest / ".lock").exists())

    JOURNAL_HARNESS = r"""
param($Installer, $Root, $WorkspaceData, $Mode)
$ErrorActionPreference = 'Stop'
$Prog = 'install-metro-windows'
$Mark = '.metro-desktop-install'
$Migrated = "metro-update-lock-v2`n"
$tokens = $null
$errors = $null
$ast = [System.Management.Automation.Language.Parser]::ParseFile($Installer, [ref]$tokens, [ref]$errors)
if ($errors) { throw 'could not parse installer' }
foreach ($def in $ast.EndBlock.Statements) {
    if ($def -is [System.Management.Automation.Language.FunctionDefinitionAst]) { . ([scriptblock]::Create($def.Extent.Text)) }
}
try {
    switch ($Mode) {
        'read' { $j = Read-UpdateJournal; if ($j) { "phase=$($j.Phase) to=$($j.To)" } else { 'none' } }
        'assert' { $v = Assert-NoInAppUpdate; "allowed staged=$v" }
        'migrate' {
            "before=$(Test-Migrated)"
            Set-FileAtomic $null ([Text.Encoding]::ASCII.GetBytes($Migrated)) (Join-Path $Root $Mark)
            "after=$(Test-Migrated)"
        }
    }
} catch { "refused: $($_.Exception.Message)" }
"""

    @staticmethod
    def journal(phase, version=2, outcome=None, manifest=True, pid=True, **extra):
        """Serialized like the app's `Journal` (serde field order, compact)."""
        j = {"version": version, "id": "0123456789abcdef", "from": "0.9.0", "to": "0.9.1", "phase": phase}
        if outcome:
            j["outcome"] = outcome
        j["local_db_snapshot"] = phase not in ("staged", "backing_up")
        if version == 2 and manifest and phase not in ("staged", "backing_up"):
            j["backup_manifest"] = "ab" * 32
        if pid and phase not in ("staged", "backing_up"):
            j["watchdog_pid"] = 4242
        j.update(extra)
        j["reported"] = False
        j["started_at"] = 1800000000000
        return json.dumps(j, separators=(",", ":"))

    def test_windows_installer_reads_every_journal_the_app_writes(self):
        cases = [
            # (journal, current, gate, read, assert)
            (None, "0.9.0", False, "none", "allowed staged="),
            (self.journal("staged", 1), "0.9.0", False, "phase=staged to=0.9.1", "allowed staged=0.9.1"),
            (self.journal("staged"), "0.9.0", False, "phase=staged to=0.9.1", "allowed staged=0.9.1"),
            (self.journal("backing_up"), "0.9.0", False, "phase=backing_up", "middle of updating itself"),
            (self.journal("trial"), "0.9.0", False, "phase=trial", "[update_recovery_required]"),
            (self.journal("committing"), "0.9.1", False, "phase=committing", "[update_recovery_required]"),
            (self.journal("rolling_back", detail="exited with 3"), "0.9.0", False, "phase=rolling_back",
             "[update_recovery_required]"),
            (self.journal("committed", outcome="updated"), "0.9.1", False, "phase=cleanup", "middle of updating"),
            (self.journal("failed", outcome="rolled_back"), "0.9.0", False, "phase=cleanup", "middle of updating"),
            (self.journal("failed", 1, outcome="not_confirmed", pid=False), "0.9.0", False, "phase=failed",
             "allowed staged="),
            (self.journal("staged", 1), "0.9.0", True, "phase=staged", "workspace update gate is still present"),
            (None, "0.9.0", True, "none", "[update_journal_unknown]"),
            # Not something this installation could have written.
            (self.journal("trial", manifest=False), "0.9.0", False, "[update_journal_unknown]", "[update_journal_unknown]"),
            (self.journal("trial", source_pid=7), "0.9.0", False, "[update_journal_unknown]", "[update_journal_unknown]"),
            (self.journal("committed", outcome="updated"), "0.9.0", False, "[update_journal_unknown]",
             "[update_journal_unknown]"),
            (self.journal("backing_up", 1), "0.9.0", False, "[update_journal_unknown]", "[update_journal_unknown]"),
            (self.journal("staged", 3), "0.9.0", False, "[update_journal_unknown]", "[update_journal_unknown]"),
        ]
        with tempfile.TemporaryDirectory(prefix="metro journal ") as d:
            harness = Path(d) / "journal.ps1"
            harness.write_text(self.JOURNAL_HARNESS)
            for n, (journal, current, gate, want_read, want_assert) in enumerate(cases):
                with self.subTest(n=n, journal=journal):
                    root, workspace = Path(d) / f"root{n}", Path(d) / f"ws{n}"
                    for v in ("0.9.0", "0.9.1"):
                        (root / "versions" / v).mkdir(parents=True)
                        (root / "versions" / v / "Metro.exe").write_bytes(b"MZ")
                    (root / "current.txt").write_text(current)
                    workspace.mkdir()
                    if journal:
                        (root / ".update.json").write_text(journal)
                    if gate:
                        (workspace / "desktop-update.json").write_text("{}")
                    before = sorted((p, p.read_bytes() if p.is_file() else None) for p in Path(d).rglob("*")
                                    if p.name != "journal.ps1")
                    for mode, want in (("read", want_read), ("assert", want_assert)):
                        r = self.pwsh("-File", harness, WINDOWS, root, workspace, mode)
                        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
                        self.assertIn(want, r.stdout, mode)
                    after = sorted((p, p.read_bytes() if p.is_file() else None) for p in Path(d).rglob("*")
                                   if p.name != "journal.ps1")
                    self.assertEqual(before, after, "reading changes nothing")

    def test_windows_installer_migration_marker_is_exact(self):
        with tempfile.TemporaryDirectory(prefix="metro marker ") as d:
            harness = Path(d) / "journal.ps1"
            harness.write_text(self.JOURNAL_HARNESS)
            root = Path(d) / "root"
            root.mkdir()
            marker = root / ".metro-desktop-install"
            marker.write_bytes("\ufeffMetro desktop per-user install (managed by install-metro-windows).\r\n".encode())
            r = self.pwsh("-File", harness, WINDOWS, root, root, "migrate")
            self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
            self.assertIn("before=False", r.stdout)
            self.assertIn("after=True", r.stdout)
            # The same bytes the app checks (metro_release::installer_lock::MIGRATION).
            self.assertEqual(marker.read_bytes(), b"metro-update-lock-v2\n")
            self.assertEqual(sorted(p.name for p in root.iterdir()), [".metro-desktop-install"])

    def test_container_url_validation(self):
        missing = "/nonexistent/metro-token"  # a valid URL gets as far as the token file
        for url in BAD_LOOPBACK + BAD_HTTP + ("https://", "https://u@metro.example", "http://u@metro.example"):
            r = self.pwsh("-File", CONTAINER_PS1, "-Action", "Setup", "-ServerUrl", url, "-TokenFile", missing,
                          "-Version", "0.3.0")
            self.assertNotEqual(r.returncode, 0, url)
            self.assertNotIn("Cannot find path", r.stderr, url)
        for url in GOOD_LOOPBACK + TAILSCALE_HTTP + OTHER_HTTP + ("https://metro.example", "https://metro.example:8443/base"):
            r = self.pwsh("-File", CONTAINER_PS1, "-Action", "Setup", "-ServerUrl", url, "-TokenFile", missing,
                          "-Version", "0.3.0")
            self.assertNotEqual(r.returncode, 0, url)
            self.assertIn("Cannot find path", r.stderr, url)
            # Only plain http beyond loopback and Tailscale warns.
            self.assertEqual("isn't encrypted" in (r.stdout + r.stderr), url in OTHER_HTTP, url)

    def test_windows_installer_verifies_archives(self):
        with tempfile.TemporaryDirectory() as d:
            root = Path(d) / "dl dir"
            root.mkdir()
            files = {"Metro.exe": (b"MZ1", 0o755), "metro-server.exe": (b"MZ2", 0o755),
                     "ui/Metro.exe": (b"MZ3", 0o755), "START.txt": (b"s", 0o644)}
            good = build_archive(root, "Metro-0.3.0-windows-x64", files, "desktop", "windows-x64", "0.3.0")
            r = self.pwsh("-File", WINDOWS, "-Action", "Verify", "-Archive", good)
            self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
            self.assertIn("Archive verified", r.stdout)

            def wrong(m):
                m["files"]["Metro.exe"] = "0" * 64
            bad = build_archive(root, "Metro-0.3.1-windows-x64", files, "desktop", "windows-x64", "0.3.1", tamper=wrong)
            r = self.pwsh("-File", WINDOWS, "-Action", "Verify", "-Archive", bad)
            self.assertNotEqual(r.returncode, 0)
            self.assertIn("do not match", r.stderr)
            r = self.pwsh("-File", WINDOWS, "-Action", "Verify", "-Archive", good, "-Sha256", "0" * 64)
            self.assertIn("checksum mismatch", r.stderr)
            r = self.pwsh("-File", WINDOWS, "-Action", "Install", "-Archive", good)
            self.assertIn("for Windows", r.stderr)


class MacosPackagingTests(unittest.TestCase):
    def test_macho_header_and_platform_checks(self):
        with tempfile.TemporaryDirectory() as d:
            fake = Path(d) / "Metro"
            fake.write_bytes(b"\xcf\xfa\xed\xfe" + (0x01000007).to_bytes(4, "little") + bytes(8))
            with self.assertRaisesRegex(ValueError, "thin 64-bit Mach-O"):
                package.macho(fake, 0x0100000C)
    @unittest.skipIf(sys.platform == "darwin", "checks the refusal on other hosts")
    def test_macos_package_needs_a_mac(self):
        with tempfile.TemporaryDirectory() as d:
            r = subprocess.run([sys.executable, str(HERE / "package.py"), "desktop", "--target", "macos-arm64",
                                "--launcher", "l", "--server", "s", "--ui-dir", "Metro.app", "--nsh-root", "n",
                                "--version", "0.3.0", "--notices", "n", "--out-dir", str(Path(d) / "out")],
                               text=True, capture_output=True, cwd=d)
            self.assertNotEqual(r.returncode, 0)
            self.assertIn("assembled on macOS", r.stderr)
            self.assertEqual(list((Path(d) / "out").iterdir()), [])


if __name__ == "__main__":
    unittest.main()
