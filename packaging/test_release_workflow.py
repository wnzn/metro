"""Contract tests for the release DAG in .github/workflows (ci.yml, release.yml, release-publish.yml).

They read the YAML (PyYAML; CI installs python3-yaml) and check what GitHub would
only reveal at run time: the permission ceiling of every nested reusable
workflow (validated before any `if:`), the input contracts of each call, who
sees which secret, and the order in which release jobs run.
"""

from copy import deepcopy
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile
import unittest

try:
    import yaml
except ImportError:  # pragma: no cover
    yaml = None

import macos_release

ROOT = Path(__file__).resolve().parent.parent
WF = ROOT / ".github/workflows"
LEVEL = {"none": 0, "read": 1, "write": 2}
SCOPES = ("actions", "attestations", "checks", "contents", "deployments", "id-token", "issues", "discussions",
          "packages", "pages", "pull-requests", "security-events", "statuses")
MAIN_IF = """github.event_name == 'push' && github.repository == 'wnzn/metro' && github.ref == 'refs/heads/main'
&& github.repository_id == '1467654868' && github.ref_protected
&& github.event.deleted == false && github.event.forced == false && github.event.after == github.sha
&& github.workflow_ref == 'wnzn/metro/.github/workflows/ci.yml@refs/heads/main'"""


GATES = ("rust", "desktop", "containers", "containers-arm64", "workflows", "packaging")
# The read-only release builds start beside the gates; publication needs them all.
RELEASE_IF = "needs.release-policy.outputs.release == 'true' && needs.workflows.result == 'success'"
PUBLISH_GATES = "needs.release-policy.outputs.release == 'true' && " + " && ".join(
    f"needs.{job}.result == 'success'" for job in ("release",) + GATES)
E2E_RELEASE_MARKERS = ("e2e-test-release", "metro-release/e2e", "--all-features",
                       "METRO_TEST_RELEASE_", "METRO_TEST_CRASH_VERSION",
                       "metro-update-e2e-target")
E2E_RELEASE_WORKFLOW_MARKERS = E2E_RELEASE_MARKERS + ("tests/e2e/updates.py",)
NATIVE_UPDATE_E2E = ROOT / "packaging/windows_update_e2e.py"
CI_UPDATER_FIXTURE = {
    "name": "Build and run the isolated updater fixture",
    "if": "${{ needs.workflows.outputs.updates != 'false' || needs.release-policy.outputs.release == 'true' }}",
    "timeout-minutes": 15,
    "run": (
        'set -eu\n'
        'target="$RUNNER_TEMP/metro-update-e2e-target"\n'
        'CARGO_PROFILE_DEV_DEBUG=0 CARGO_INCREMENTAL=0 \\\n'
        '  cargo build --locked -p metro-server -p metro-runner --target-dir "$target" \\\n'
        '    --features metro-server/e2e-test-release,metro-runner/e2e-test-release\n'
        'python3 tests/e2e/updates.py --bin-dir "$target/debug" --timeout 120\n'
    ),
}


def load(name):
    data = yaml.safe_load((WF / name).read_text())
    data["on"] = data.pop(True, data.get("on"))
    return data


def perms(value, inherited):
    """Effective permission map for a `permissions:` value (None = inherit)."""
    if value is None:
        return dict(inherited)
    if value in ("read-all", "write-all"):
        return {s: value.split("-")[0] for s in SCOPES}
    return {s: (value or {}).get(s, "none") for s in SCOPES}


def exceeds(requested, allowed):
    return sorted(s for s in SCOPES if LEVEL[requested.get(s, "none")] > LEVEL[allowed.get(s, "none")])


def steps_text(job):
    return "\n".join(str(s.get("run", "")) + str(s.get("with", "")) + str(s.get("env", ""))
                     for s in job.get("steps", []))


def uploads(job):
    return [s["with"]["name"] for s in job.get("steps", []) if "upload-artifact" in str(s.get("uses", ""))]


def downloads(job):
    return [s.get("with", {}) for s in job.get("steps", []) if "download-artifact" in str(s.get("uses", ""))]


def matches_conjunction(expression, context):
    # Evaluate the actual YAML guard; intentionally accepts only simple
    # conjunctions. Actions string comparisons are case-insensitive, so the
    # separate executable provenance test also checks exact casing.
    def value(token):
        if token.startswith("'"):
            return token[1:-1].lower()
        if token == "false":
            return False
        out = context[token]
        return out.lower() if isinstance(out, str) else out

    def matches(term):
        words = term.split()
        if len(words) == 1:
            return bool(value(words[0]))
        left, operator, right = words
        if operator != "==":
            raise AssertionError(f"unexpected guard operator: {operator!r}")
        return value(left) == value(right)

    return all(matches(term) for term in expression.split("&&"))


class E2eTestHooksNeverShipTests(unittest.TestCase):
    """metro-server/metro-runner `e2e-test-release` (tests/e2e/updates.py) loads
    a loopback release source and the test verifier. No build path that makes
    shipped binaries may enable it (metro-release also refuses to compile it
    with METRO_RELEASE_CHANNEL=release)."""

    def test_no_release_build_enables_the_e2e_feature(self):
        paths = sorted(WF.glob("*.yml")) + [ROOT / "Dockerfile", ROOT / "packaging/Dockerfile.build"]
        paths += sorted((ROOT / "packaging").glob("*.py")) + sorted((ROOT / "packaging").glob("*.sh"))
        for path in paths:
            # ci.yml and release.yml each have one step-level exception, checked on the
            # parsed workflows below.
            if path in (WF / "ci.yml", WF / "release.yml", Path(__file__).resolve()) or not path.is_file():
                continue
            text = path.read_text(encoding="utf-8")
            markers = E2E_RELEASE_WORKFLOW_MARKERS if path.parent == WF else E2E_RELEASE_MARKERS
            if path == NATIVE_UPDATE_E2E:
                # It runs e2e builds made elsewhere (its docstring says how),
                # pointing them at its fixture; it never builds anything.
                text = text.split('"""', 2)[2]
                self.assertNotIn("cargo", text)
                self.assertIn('"METRO_TEST_RELEASE_BASE": f"http://127.0.0.1:', text)
                markers = tuple(m for m in markers if m != "METRO_TEST_RELEASE_")
            for needle in markers:
                self.assertNotIn(needle, text, f"{path.name} mentions {needle}")


@unittest.skipIf(yaml is None and not os.environ.get("CI"), "PyYAML is not installed (CI installs python3-yaml)")
class ReleaseWorkflowTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        if yaml is None:
            raise AssertionError("PyYAML is required in CI")
        cls.ci = load("ci.yml")
        cls.release = load("release.yml")
        cls.publish = load("release-publish.yml")

    def walk(self, caller, file, allowed, chain):
        """Recursively apply GitHub's nested permission ceiling; returns the problems found."""
        problems = []
        path = WF / file
        if not path.is_file():
            return [f"{' > '.join(chain)}: {file} does not exist"]
        wf = load(file)
        top = perms(wf.get("permissions"), allowed)
        for name, job in wf["jobs"].items():
            requested = perms(job.get("permissions"), top)
            where = " > ".join(chain + [f"{file}:{name}"])
            if job.get("permissions") is not None:
                over = exceeds(requested, allowed)
                if over:
                    problems.append(f"{where} requests {over} beyond the caller's grant")
            if str(job.get("uses", "")).startswith("./"):
                target = job["uses"].removeprefix("./.github/workflows/")
                problems += self.check_call(job, target, where)
                problems += self.walk(name, target, {s: min(requested[s], allowed[s], key=LEVEL.get)
                                                     for s in SCOPES}, chain + [f"{file}:{name}"])
        return problems

    def check_call(self, job, target, where):
        path = WF / target
        if not path.is_file():
            return []
        call = load(target)["on"]["workflow_call"] or {}
        inputs = call.get("inputs") or {}
        given = job.get("with") or {}
        problems = [f"{where}: unknown input {k!r} for {target}" for k in given if k not in inputs]
        problems += [f"{where}: missing required input {k!r} for {target}"
                     for k, v in inputs.items() if v.get("required") and k not in given]
        declared = set((call.get("secrets") or {}))
        passed = job.get("secrets") or {}
        if passed == "inherit":
            problems.append(f"{where}: secrets: inherit is not allowed")
        else:
            problems += [f"{where}: passes undeclared secret {k}" for k in passed if k not in declared]
        return problems

    def test_every_call_tree_fits_its_callers_grant(self):
        """GitHub refuses to start a run when any nested job, even one skipped by `if:`,
        requests more than its caller granted."""
        problems = []
        ci_top = perms(self.ci.get("permissions"), {s: "none" for s in SCOPES})
        for name, job in self.ci["jobs"].items():
            if str(job.get("uses", "")).startswith("./"):
                granted = perms(job.get("permissions"), ci_top)
                target = job["uses"].removeprefix("./.github/workflows/")
                problems += self.check_call(job, target, f"ci.yml:{name}")
                problems += self.walk(name, target, granted, [f"ci.yml:{name}"])
        self.assertEqual(problems, [])

    def test_pull_requests_get_a_read_only_secretless_tree(self):
        smoke = self.ci["jobs"]["package-smoke"]
        self.assertEqual(smoke["uses"], "./.github/workflows/release.yml")
        self.assertEqual(smoke["with"], {"release": False,
                                         "self_hosted": "${{ needs.workflows.outputs.self_hosted == 'true' }}",
                                         "update_tests": "${{ needs.workflows.outputs.windows_updates != 'false' }}"})
        self.assertEqual(smoke["permissions"], {"contents": "read"})
        self.assertNotIn("secrets", smoke)
        for name, job in self.release["jobs"].items():
            self.assertIn(job.get("permissions", {"contents": "read"}), ({"contents": "read"}, {}), name)

    def test_triggers_and_official_jobs(self):
        on = self.ci["on"]
        self.assertEqual(set(on), {"pull_request", "push"})
        self.assertEqual(on["push"], {"branches": ["main"]})
        self.assertEqual(set(self.release["on"]), {"workflow_call"})
        self.assertEqual(set(self.publish["on"]), {"workflow_call"})
        for name in ("ci.yml", "release.yml", "release-publish.yml"):
            self.assertNotIn("pull_request_target", (WF / name).read_text())
            self.assertNotIn("secrets: inherit", (WF / name).read_text())
        release, publish = self.ci["jobs"]["release"], self.ci["jobs"]["publish"]
        self.assertEqual(" ".join(self.ci["jobs"]["release-policy"]["if"].split()), " ".join(MAIN_IF.split()))
        self.assertEqual(" ".join(publish["if"].split()), PUBLISH_GATES + " && " + " ".join(MAIN_IF.split()))
        self.assertEqual(" ".join(release["if"].split()), RELEASE_IF)
        self.assertEqual(release["with"], {"release": True, "version": "${{ needs.release-policy.outputs.version }}",
                                           "self_hosted": "${{ needs.workflows.outputs.self_hosted == 'true' }}"})
        self.assertEqual(release["permissions"], {"contents": "read"})
        self.assertEqual(release["needs"], ["workflows", "release-policy"])
        self.assertEqual(publish["needs"], ["release-policy", "release", *GATES])
        self.assertEqual(publish["uses"], "./.github/workflows/release-publish.yml")
        self.assertEqual(publish["permissions"], {"contents": "write", "packages": "write", "id-token": "write"})
        self.assertEqual(publish["with"], {"version": "${{ needs.release-policy.outputs.version }}"})
        self.assertEqual(publish["concurrency"], {"group": "metro-official-release", "cancel-in-progress": False})

    def test_a_release_needs_every_gate_to_have_run_and_passed(self):
        """A gate skipped by its CI segment, failed or cancelled stops the release; it never waives it.

        The read-only builds (`release`) start beside the gates; the gates guard `publish`,
        the first job that tags, signs or publishes anything."""
        publish = self.ci["jobs"]["publish"]
        self.assertEqual(set(publish["needs"]), set(GATES) | {"release-policy", "release"})
        main = {"github.event_name": "push", "github.repository": "wnzn/metro", "github.repository_id": "1467654868",
                "github.ref": "refs/heads/main", "github.ref_protected": True, "github.event.deleted": False,
                "github.event.forced": False, "github.event.after": "a" * 40, "github.sha": "a" * 40,
                "github.workflow_ref": "wnzn/metro/.github/workflows/ci.yml@refs/heads/main"}
        base = main | {"needs.release-policy.outputs.release": "true"} | {
            f"needs.{job}.result": "success" for job in ("release",) + GATES}
        self.assertTrue(matches_conjunction(publish["if"], base))
        self.assertFalse(matches_conjunction(publish["if"], base | {"needs.release-policy.outputs.release": "false"}))
        for job in ("release",) + GATES:
            for result in ("skipped", "failure", "cancelled"):
                with self.subTest(job=job, result=result):
                    self.assertFalse(matches_conjunction(publish["if"], base | {f"needs.{job}.result": result}))
        # Nothing in the release build tree can publish: contents: read, no secrets, no OIDC.
        release = self.ci["jobs"]["release"]
        self.assertEqual(release["permissions"], {"contents": "read"})
        self.assertNotIn("secrets", release)
        self.assertTrue(matches_conjunction(release["if"], {"needs.release-policy.outputs.release": "true",
                                                            "needs.workflows.result": "success"}))
        for update in ({"needs.release-policy.outputs.release": "false"}, {"needs.workflows.result": "failure"}):
            self.assertFalse(matches_conjunction(release["if"], {"needs.release-policy.outputs.release": "true",
                                                                 "needs.workflows.result": "success"} | update))
        # And on a release run every gated job runs whatever its segment says.
        for gate, segment in (("rust", "rust"), ("desktop", "desktop"), ("containers", "containers"),
                              ("containers-arm64", "containers"), ("packaging", "packaging")):
            job = self.ci["jobs"][gate]
            self.assertIn("release-policy", job["needs"], gate)
            self.assertIn(f"(needs.workflows.outputs.{segment} != 'false' || needs.release-policy.outputs.release == 'true')",
                          " ".join(job["if"].split()), gate)
        self.assertNotIn("if", self.ci["jobs"]["workflows"])

    def test_arm64_images_are_built_and_smoked_before_any_release_tags(self):
        """release-publish.yml builds arm64 only after `tag`; this gate proves the same
        Dockerfile on GitHub's hosted arm64 runner first, with no secrets."""
        job = self.ci["jobs"]["containers-arm64"]
        self.assertEqual(job["runs-on"], "ubuntu-24.04-arm")
        self.assertNotIn("secrets", job)
        self.assertNotIn("permissions", job)  # the workflow's contents: read
        text = json.dumps(job)
        self.assertNotIn("secrets.", text)
        runs = [step.get("run", "") for step in job["steps"]]
        self.assertIn("docker build --target server -t metro-server:ci-arm64 .", runs)
        self.assertIn("docker build --target runner -t metro-runner:ci-arm64 .", runs)
        self.assertTrue(any('test "$(uname -m)" = aarch64' in run for run in runs))
        self.assertTrue(any("web/index.html" in run and "licenses/NOTICES.txt" in run for run in runs))
        smoke, = [run for run in runs if "image_smoke.py" in run]
        self.assertIn("--platform linux/arm64", smoke)
        self.assertIn("containers-arm64", self.ci["jobs"]["publish"]["needs"])

    def test_main_is_the_only_release_branch(self):
        for path in sorted(WF.glob("*.yml")):
            self.assertNotIn("refs/heads/master", path.read_text(), path.name)

    def test_version_bump_is_decided_and_rechecked_from_the_push_before_commit(self):
        policy = self.ci["jobs"]["release-policy"]
        jobs = {"release-policy": (policy, "decide"), "authorize": (self.publish["jobs"]["authorize"], "authorize"),
                "tag": (self.publish["jobs"]["tag"], "tag")}
        for name, (job, command) in jobs.items():
            with self.subTest(job=name):
                checkout = job["steps"][0]
                self.assertEqual(checkout["with"], {"ref": "${{ github.sha }}", "fetch-depth": 0,
                                                    "persist-credentials": False})
                step, = [s for s in job["steps"] if f"release_policy.py {command}" in str(s.get("run", ""))]
                self.assertEqual(step["env"]["EVENT_BEFORE"], "${{ github.event.before }}")
                self.assertEqual(step["env"]["EVENT_AFTER"], "${{ github.event.after }}")

    def test_only_pull_requests_cancel_superseded_runs(self):
        concurrency = self.ci["concurrency"]
        self.assertEqual(concurrency["cancel-in-progress"], "${{ github.event_name == 'pull_request' }}")
        self.assertEqual(concurrency["group"],
                         "${{ github.event_name == 'pull_request' && "
                         "format('ci-pr-{0}', github.event.pull_request.number) || format('ci-{0}', github.run_id) }}")
        # Pushes never take the cancelling branch, and no push shares a workflow-level group,
        # so a waiting version-bump run is never replaced by a later push.
        self.assertNotIn("push", concurrency["cancel-in-progress"])
        self.assertNotIn("refs/heads", concurrency["group"])

    def test_only_actual_releases_are_serialized(self):
        """Exactly one job-level group, on `publish`, which runs only for an eligible version bump."""
        grouped = {name: job["concurrency"] for name, job in self.ci["jobs"].items() if "concurrency" in job}
        self.assertEqual(grouped, {"publish": {"group": "metro-official-release", "cancel-in-progress": False}})
        self.assertTrue(self.ci["jobs"]["publish"]["if"].startswith("needs.release-policy.outputs.release == 'true'"))
        # Inside the release tree nothing cancels or reuses the release group (which
        # would deadlock): the only other group is release-images' per-version push.
        inner = {}
        for name in ("release.yml", "release-publish.yml", "release-images.yml", "sign-release-assets.yml",
                     "windows-sign.yml", "windows-distribution.yml"):
            wf = load(name)
            self.assertNotIn("concurrency", wf, name)
            inner |= {f"{name}:{job}": spec["concurrency"] for job, spec in wf["jobs"].items() if "concurrency" in spec}
        self.assertEqual(inner, {"release-images.yml:publish": {
            "group": "release-images-${{ github.repository }}-v${{ inputs.version }}", "cancel-in-progress": False}})

    def test_real_job_guards_admit_only_eligible_official_pushes(self):
        jobs = self.ci["jobs"]
        official = {"github.event_name": "push", "github.repository": "wnzn/metro", "github.repository_id": "1467654868",
                    "github.ref": "refs/heads/main", "github.ref_protected": True,
                    "github.event.deleted": False, "github.event.forced": False,
                    "github.event.after": "a" * 40, "github.sha": "a" * 40,
                    "github.workflow_ref": "wnzn/metro/.github/workflows/ci.yml@refs/heads/main",
                    "needs.release-policy.outputs.release": "true"} | {
            f"needs.{job}.result": "success" for job in ("release",) + GATES}
        cases = (
            ("main", {}, True),
            ("no version bump or already public", {"needs.release-policy.outputs.release": "false"}, True),
            ("tag", {"github.ref": "refs/tags/v0.3.0"}, False),
            ("master (no longer the release branch)", {"github.ref": "refs/heads/master"}, False),
            ("master with master's ci.yml", {"github.ref": "refs/heads/master",
                                             "github.workflow_ref": "wnzn/metro/.github/workflows/ci.yml@refs/heads/master"},
             False),
            ("ci.yml from master", {"github.workflow_ref": "wnzn/metro/.github/workflows/ci.yml@refs/heads/master"}, False),
            ("other branch", {"github.ref": "refs/heads/main-copy"}, False),
            ("PR to main", {"github.event_name": "pull_request", "github.ref": "refs/pull/1/merge"}, False),
            ("manual main", {"github.event_name": "workflow_dispatch"}, False),
            ("deleted main", {"github.event.deleted": True}, False),
            ("forced main", {"github.event.forced": True}, False),
            ("unprotected main", {"github.ref_protected": False}, False),
            ("wrong repo ID", {"github.repository_id": "123"}, False),
            ("fork", {"github.repository": "someone/metro"}, False),
            ("wrong workflow", {"github.workflow_ref": "wnzn/metro/.github/workflows/extra.yml@refs/heads/main"}, False),
            ("wrong revision", {"github.event.after": "b" * 40}, False),
        )
        for name, update, policy in cases:
            with self.subTest(name=name):
                context = official | update
                self.assertIs(matches_conjunction(jobs["release-policy"]["if"], context), policy)
                self.assertIs(matches_conjunction(jobs["publish"]["if"], context),
                              policy and name != "no version bump or already public")

    def test_one_ad_hoc_apple_silicon_build_and_no_apple_signing(self):
        """Restored from 106e5da without the Intel Mac, the matrix or Developer ID signing."""
        jobs = self.release["jobs"]
        mac = jobs["desktop-macos"]
        self.assertEqual(mac["needs"], "meta")
        self.assertNotIn("if", mac)  # every preview and every release builds and smokes the Mac
        self.assertNotIn("strategy", mac)
        self.assertEqual(mac["runs-on"], "${{ inputs.self_hosted && 'metro-ci-macos-arm64' || 'macos-15' }}")
        self.assertEqual(mac["timeout-minutes"], 90)
        self.assertEqual({k: mac["env"][k] for k in ("TARGET", "RUST_TARGET", "NSH_ASSET")},
                         {"TARGET": "macos-arm64", "RUST_TARGET": "aarch64-apple-darwin",
                          "NSH_ASSET": "nsh-macos-arm64.tar.gz"})
        self.assertRegex(mac["env"]["NSH_ASSET_SHA256"], r"^[0-9a-f]{64}$")
        self.assertEqual(uploads(mac), ["smoke-macos-arm64-screenshot", "dist-desktop-macos-arm64"])
        self.assertNotIn("macos-sign", self.publish["jobs"])
        self.assertNotIn("macos_matrix", jobs["meta"].get("outputs", {}))
        text = steps_text(mac)
        for needle in ('test "$(uname -m)" = arm64', "shasum -a 256 -c -", 'package.py desktop --target "$TARGET"',
                       'cargo test --locked --release --target "$RUST_TARGET" -p metro-desktop',
                       "install-metro-macos.sh", "codesign --verify --deep --strict", "smoke-macos-launch.sh"):
            self.assertIn(needle, text)
        for forbidden in ("macos_release.py", "notarytool", "stapler", "Developer ID", "--options runtime"):
            self.assertNotIn(forbidden, text)
        # No Intel Mac and no macOS runner anywhere else.
        for path in sorted(WF.glob("*.yml")):
            text = path.read_text()
            self.assertNotIn("macos-15-intel", text, path.name)
            self.assertNotIn("x86_64-apple-darwin", text, path.name)
            self.assertNotIn("MACOS_BUILDS", text, path.name)
            if path.name != "release.yml":
                self.assertIsNone(re.search(r"runs-on:.*macos", text), path.name)

    def test_no_workflow_references_the_apple_secrets(self):
        names = set(macos_release.SECRET_ENV)
        self.assertEqual(len(names), 5)
        self.assertNotIn("secrets", self.ci["jobs"]["publish"])
        self.assertNotIn("secrets", self.publish["on"]["workflow_call"] or {})
        self.assertNotIn("secrets", self.release["on"]["workflow_call"])
        for path in sorted(WF.glob("*.yml")):
            text = path.read_text()
            for name in names:
                self.assertNotIn(name, text, path.name)
            self.assertNotIn("APPLE_", text, path.name)
            self.assertNotIn("vars.MACOS_SIGNING_TEAM_ID", text, path.name)
        # The only secrets any workflow reads are none at all (signing uses OIDC and the workflow token).
        for path in sorted(WF.glob("*.yml")):
            self.assertEqual(re.findall(r"secrets\.([A-Z0-9_]+)", path.read_text()), [], path.name)

    def test_only_official_release_builds_are_stamped_for_updates(self):
        """METRO_RELEASE_CHANNEL=release (update checks) only on official releases.

        release.yml stamps its three binary builds from inputs.release, which
        ci.yml sets only on the release job; the PR package smoke calls it
        with release: false. release-images.yml stamps from inputs.push.
        Nothing else in the workflows sets the variable."""
        expr = "${{ inputs.release && 'release' || '' }}"
        builds = {
            "runner-linux": "Build metro-runner in the bookworm toolchain image",
            "desktop-windows": "Build metro-desktop, metro-server and metro-tui (native, locked)",
            "desktop-linux": "Build metro-desktop, metro-server and metro-tui (locked, in the pinned bookworm build image)",
            "desktop-macos": "Build metro-desktop, metro-server and metro-tui (native, locked)",
        }
        for job, step_name in builds.items():
            steps = self.release["jobs"][job]["steps"]
            stamped = [st for st in steps if "METRO_RELEASE_CHANNEL" in str(st)]
            self.assertEqual([st.get("name") for st in stamped], [step_name], job)
            self.assertEqual(stamped[0]["env"]["METRO_RELEASE_CHANNEL"], expr, job)
        runner = next(st for st in self.release["jobs"]["runner-linux"]["steps"] if st.get("name") == builds["runner-linux"])
        self.assertIn('--build-arg METRO_RELEASE_CHANNEL="$METRO_RELEASE_CHANNEL"', runner["run"])
        self.assertNotIn("METRO_RELEASE_CHANNEL", str(self.release.get("env")))
        for name, job in self.release["jobs"].items():
            self.assertNotIn("METRO_RELEASE_CHANNEL", str(job.get("env")), name)
            if name not in builds:
                self.assertNotIn("METRO_RELEASE_CHANNEL", str(job), name)
        # Previews and PR smoke are release: false; only the release job is true.
        callers = {name: job for name, job in self.ci["jobs"].items() if job.get("uses") == "./.github/workflows/release.yml"}
        for name, job in callers.items():
            self.assertEqual(job["with"]["release"] is True, name == "release", name)
        self.assertNotIn("METRO_RELEASE_CHANNEL", (WF / "ci.yml").read_text())
        # Images: from inputs.push only, server and runner, never the media image.
        images = load("release-images.yml")
        step = next(st for st in images["jobs"]["build"]["steps"] if "RELEASE_CHANNEL" in str(st))
        self.assertEqual(step["env"]["RELEASE_CHANNEL"], "${{ inputs.push && 'release' || '' }}")
        self.assertIn('--release-channel "$RELEASE_CHANNEL"', step["run"])
        self.assertNotIn("RELEASE_CHANNEL", str(images["jobs"]["media"]))
        # The Dockerfile defaults to a source build.
        self.assertIn("ARG METRO_RELEASE_CHANNEL=\n", (ROOT / "Dockerfile").read_text())

    def test_shipped_linux_binaries_are_built_in_pinned_bookworm_images(self):
        """Never against a self-hosted runner's newer glibc; package.py's limits stay the safety net."""
        build = (ROOT / "packaging/Dockerfile.build").read_text()
        linux_from = re.search(r"(?m)^FROM (\S+) AS linux$", build).group(1)
        self.assertRegex(linux_from, r"^rust:1\.98\.1-bookworm@sha256:[0-9a-f]{64}$")
        root = (ROOT / "Dockerfile").read_text()
        self.assertRegex(root, r"(?m)^FROM rust:1\.98\.1-bookworm@sha256:[0-9a-f]{64} AS rust-base$")
        job = self.release["jobs"]["desktop-linux"]
        step, = [s for s in job["steps"] if "cargo build" in str(s.get("run", ""))]
        run = step["run"]
        self.assertIn("docker build --quiet --target linux -t metro-linux-build:ci - < packaging/Dockerfile.build", run)
        self.assertIn("docker run --rm --network none --user \"$user\"", run)
        self.assertIn("--env METRO_RELEASE_CHANNEL", run)
        cargo = [line.strip() for line in run.splitlines() if "cargo build" in line]
        self.assertEqual(cargo, ["cargo build --locked --release --target x86_64-unknown-linux-gnu --bin metro-desktop "
                                 "--bin metro-server --bin metro-tui --offline"])
        self.assertLess(run.index("metro-linux-build:ci \\\n"), run.index("cargo build"))
        # The runner binary comes from the root Dockerfile's bookworm `build` stage.
        runner = steps_text(self.release["jobs"]["runner-linux"])
        self.assertIn("docker build --target build", runner)
        self.assertNotIn("cargo build", runner)
        # No other Linux job in release.yml compiles shipped binaries on the host.
        for name in ("meta", "ui", "assets", "runner-linux"):
            self.assertNotIn("cargo build", steps_text(self.release["jobs"][name]), name)
        package = (ROOT / "packaging/package.py").read_text()
        self.assertEqual(package.count("(2, 39)"), 4)  # launcher, renderer, server, tui
        self.assertIn("elf(args.binary, (2, 36))", package)  # runner

    def test_macos_smoke_runs_the_window_launch_only_with_a_gui_session(self):
        step, = [s for s in self.release["jobs"]["desktop-macos"]["steps"]
                 if s.get("name") == "Install into a path with spaces, then a clean start and shutdown"]
        self.assertEqual(step["env"]["RUNNER_KIND"], "${{ runner.environment }}")
        run = step["run"]
        self.assertTrue(run.startswith("set -Eeuo pipefail\n"))
        self.assertIn('session="$(launchctl managername 2>/dev/null || true)"', run)
        branch = run[run.index('if [ "$session" = Aqua ]; then'):run.index("\nfi\n")]
        aqua, headless = branch.split("\nelse\n")
        self.assertIn("sh packaging/smoke-macos-launch.sh", aqua)
        self.assertNotIn("headless", aqua)
        # Without Aqua: only on a self-hosted runner, announced, and its failure fails the step.
        lines = [line.strip() for line in headless.splitlines()]
        self.assertEqual(lines[0], 'test "$RUNNER_KIND" = self-hosted')
        self.assertIn("::notice title=macOS launch smoke::No Aqua (GUI) session", headless)
        self.assertIn('sh packaging/smoke-macos-headless.sh "$app" "$manifest" "$RUNNER_TEMP/headless"', lines)
        self.assertNotIn("|| true", headless)
        self.assertNotIn("continue-on-error", step)

    def test_linux_desktop_job_has_only_blocking_steps(self):
        # The best-effort Xvfb launch could never fail CI, so it and its screenshot are gone.
        job = self.release["jobs"]["desktop-linux"]
        self.assertFalse([s for s in job["steps"] if "continue-on-error" in s])
        self.assertNotIn("xvfb", steps_text(job).lower())
        self.assertEqual(uploads(job), ["dist-desktop-linux-x64"])

    def test_linux_desktop_installer_check_needs_no_network(self):
        step, = [s for s in self.release["jobs"]["desktop-linux"]["steps"]
                 if "install-metro-linux.sh" in str(s.get("run", ""))]
        run = step["run"]
        # The real refusal on this runner: the exact command, and nothing installed.
        self.assertIn("grep -F 'sudo apt-get install --no-install-recommends libgtk-4-1 libwebkitgtk-6.0-4 "
                      "gstreamer1.0-plugins-base libasound2t64' \"$RUNNER_TEMP/deps.err\"", run)
        self.assertIn('test ! -e "$app" && test ! -e "$entry"', run)
        # --install-deps and apt only in what it checks, never run (packaging/test_installers.py covers them).
        commands = [line.strip() for line in run.splitlines() if line.strip().startswith(("sh ", "yes ", "sudo "))]
        self.assertTrue(commands)
        for command in commands:
            self.assertNotIn("--install-deps", command)
        self.assertNotRegex(run, r"(?m)^\s*(sudo\s+)?apt(-get)?\s")
        self.assertNotIn("yes |", run)

    def test_platform_build_jobs_have_timeouts(self):
        jobs = self.release["jobs"]
        self.assertEqual({name: jobs[name].get("timeout-minutes")
                          for name in ("desktop-linux", "desktop-windows", "desktop-macos", "runner-linux")},
                         {"desktop-linux": 30, "desktop-windows": 30, "desktop-macos": 90, "runner-linux": 20})
        self.assertEqual(jobs["windows-tests"]["timeout-minutes"], 40)

    def test_only_final_outputs_are_named_dist(self):
        names = {(job, u) for job, j in self.release["jobs"].items() for u in uploads(j) if u.startswith("dist-")}
        self.assertEqual(names, {("runner-linux", "dist-runner-linux-x64"),
                                 ("desktop-linux", "dist-desktop-linux-x64"),
                                 ("desktop-macos", "dist-desktop-macos-arm64")})
        self.assertEqual(uploads(self.release["jobs"]["desktop-windows"])[-1], "seed-desktop-windows-x64")
        win = self.release["jobs"]["windows-distribution"]
        self.assertEqual(win["uses"], "./.github/workflows/windows-distribution.yml")
        self.assertEqual(win["with"], {"release": "${{ inputs.release }}",
                                       "version": "${{ needs.meta.outputs.version }}",
                                       "update_tests": "${{ needs.windows-update-builds.result == 'success' }}"})
        self.assertEqual(win["needs"], ["meta", "desktop-windows", "windows-update-builds"])
        # Runs on releases too (the update builds are skipped there), never after a failed build.
        self.assertEqual(win["if"], "${{ !cancelled() && needs.meta.result == 'success' "
                                    "&& needs.desktop-windows.result == 'success' }}")

    def test_preview_aggregate_runs_only_in_read_only_mode(self):
        assets = self.release["jobs"]["assets"]
        self.assertEqual(set(assets["needs"]), {"meta", "runner-linux", "windows-tests", "windows-distribution",
                                                "desktop-linux", "desktop-macos"})
        self.assertEqual(assets["if"], "${{ !inputs.release }}")
        self.assertIn("--mode smoke", steps_text(assets))
        self.assertEqual(uploads(assets), ["preview-assets"])

    def test_official_work_checks_exact_revision_before_credentials(self):
        meta = steps_text(self.release["jobs"]["meta"])
        self.assertIn("release_policy.py provenance", meta)
        tag = self.publish["jobs"]["tag"]
        self.assertEqual(tag["permissions"], {"contents": "write"})
        self.assertEqual(tag["steps"][0]["with"]["ref"], "${{ github.sha }}")
        self.assertIn('release_policy.py tag --version "$VERSION"', steps_text(tag))
        for name, job in self.publish["jobs"].items():
            if name not in ("authorize", "windows-sign", "tag"):
                self.assertIn("tag", job["needs"] if isinstance(job["needs"], list) else [job["needs"]], name)
        # Nothing after the tag runs unless tag pinned v<version> at this commit: assets is
        # gated directly, and images, sign and publish all need assets, each succeeded.
        self.assertEqual(self.publish["jobs"]["assets"]["if"],
                         "${{ !cancelled() && needs.tag.result == 'success' && needs.tag.outputs.proceed == 'true' }}")
        for name in ("images", "sign", "publish"):
            self.assertIn("assets", self.publish["jobs"][name]["needs"], name)
            for need in self.publish["jobs"][name]["needs"]:
                self.assertIn(f"needs.{need}.result == 'success'", self.publish["jobs"][name]["if"], name)

    def test_publication_order_and_promotion(self):
        jobs = self.publish["jobs"]
        self.assertEqual(set(jobs), {"authorize", "tag", "windows-sign", "assets", "images", "sign", "publish"})
        self.assertIn('release_policy.py authorize --version "$VERSION"', steps_text(jobs["authorize"]))
        self.assertEqual(jobs["windows-sign"]["needs"], "authorize")
        self.assertEqual(jobs["windows-sign"]["if"], "needs.authorize.outputs.proceed == 'true' "
                                                     "&& needs.authorize.outputs.windows_signing == 'signed'")
        self.assertEqual(jobs["windows-sign"]["uses"], "./.github/workflows/windows-sign.yml")
        self.assertEqual(jobs["windows-sign"]["with"], {"version": "${{ inputs.version }}"})
        self.assertEqual(jobs["windows-sign"]["permissions"], {"contents": "read", "id-token": "write"})
        self.assertEqual(jobs["tag"]["needs"], ["authorize", "windows-sign"])
        self.assertEqual(jobs["authorize"]["outputs"]["windows_signing"], "${{ steps.check.outputs.windows_signing }}")
        assets = jobs["assets"]
        self.assertEqual(assets["needs"], "tag")
        self.assertNotIn("permissions", assets)
        self.assertEqual(downloads(assets), [{"pattern": "dist-*", "path": "${{ runner.temp }}/collected",
                                               "merge-multiple": True, "digest-mismatch": "error"}])
        self.assertIn("release_assets.py assemble --version \"$VERSION\" --mode release", steps_text(assets))
        self.assertEqual(uploads(assets), ["release-assets"])
        self.assertEqual(set(jobs["images"]["needs"]), {"tag", "assets"})
        self.assertEqual(jobs["images"]["uses"], "./.github/workflows/release-images.yml")
        self.assertEqual(jobs["images"]["with"], {"version": "${{ inputs.version }}", "push": True})
        self.assertEqual(jobs["images"]["permissions"], {"contents": "read", "packages": "write", "id-token": "write"})
        self.assertEqual(set(jobs["sign"]["needs"]), {"tag", "assets", "images"})
        self.assertEqual(jobs["sign"]["uses"], "./.github/workflows/sign-release-assets.yml")
        self.assertEqual(jobs["sign"]["with"], {"version": "${{ inputs.version }}", "revision": "${{ github.sha }}"})
        self.assertEqual(jobs["sign"]["permissions"], {"contents": "read", "id-token": "write"})
        self.assertEqual(set(jobs["publish"]["needs"]), {"tag", "assets", "images", "sign"})
        self.assertEqual(jobs["publish"]["permissions"], {"contents": "write"})
        self.assertEqual(self.publish.get("permissions"), {"contents": "read"})
        draft = jobs["publish"]
        self.assertEqual([d["name"] for d in downloads(draft)], ["signed-release-assets"])
        text = steps_text(draft)
        self.assertIn("install_cosign.sh", text)
        self.assertIn('release_signatures.py verify --version "$VERSION"', text)
        self.assertIn('--revision "$GITHUB_SHA"', text)
        self.assertIn("release_policy.py publish", text)
        self.assertLess(text.find("release_signatures.py verify"), text.find("release_policy.py publish"))
        self.assertEqual(draft["steps"][0]["with"]["ref"], "${{ github.sha }}")

    def simulate_publication(self, windows, proceed="true", failing=()):
        """Each release-publish.yml job's result under GitHub's rules: a job without a status
        function in its `if` needs every ancestor to have succeeded; `!cancelled()` lifts that."""
        jobs = self.publish["jobs"]
        results, outputs = {}, {"authorize": {"proceed": proceed, "windows_signing": windows},
                                "tag": {"proceed": proceed}}

        def ancestors(name):
            needs = jobs[name].get("needs", [])
            needs = [needs] if isinstance(needs, str) else needs
            return set(needs).union(*(ancestors(n) for n in needs)) if needs else set()

        def evaluate(expression):
            text = expression.strip().removeprefix("${{").removesuffix("}}")
            text = re.sub(r"needs\.([a-z-]+)\.result", lambda m: repr(results[m[1]]), text)
            text = re.sub(r"needs\.([a-z-]+)\.outputs\.([a-z_]+)",
                          lambda m: repr(outputs.get(m[1], {}).get(m[2], "") if results[m[1]] == "success" else ""), text)
            text = text.replace("!cancelled()", "True").replace("&&", " and ").replace("||", " or ")
            self.assertRegex(text, r"^[\sA-Za-z_'()=-]*$")  # nothing but the comparisons above
            return eval(text, {"__builtins__": {}}, {})  # noqa: S307 (the workflow's own guard, sanitized)

        for name in ("authorize", "windows-sign", "tag", "assets", "images", "sign", "publish"):
            guard = jobs[name].get("if")
            implicit = guard is None or "cancelled()" not in guard
            runs = (not implicit or all(results[a] == "success" for a in ancestors(name))) \
                and (guard is None or evaluate(guard))
            results[name] = ("failure" if name in failing else "success") if runs else "skipped"
        return results

    def test_unsigned_mode_skips_only_windows_signing_and_signed_mode_fails_closed(self):
        everything = {"authorize", "windows-sign", "tag", "assets", "images", "sign", "publish"}
        after = everything - {"authorize", "windows-sign"}
        signed = self.simulate_publication("signed")
        self.assertEqual({n for n, r in signed.items() if r == "success"}, everything)
        unsigned = self.simulate_publication("unsigned")
        self.assertEqual(unsigned["windows-sign"], "skipped")
        self.assertEqual({n for n, r in unsigned.items() if r == "success"}, everything - {"windows-sign"})
        # A signed release whose Windows signing fails (e.g. no azure/kms backend) stops before the tag.
        failed = self.simulate_publication("signed", failing={"windows-sign"})
        self.assertEqual({failed[n] for n in after}, {"skipped"})
        # An unknown mode, or no release to make, starts nothing at all.
        for case in (self.simulate_publication(""), self.simulate_publication("maybe"),
                     self.simulate_publication("unsigned", proceed="false"),
                     self.simulate_publication("signed", proceed="false")):
            self.assertEqual({case[n] for n in after | {"windows-sign"}}, {"skipped"})
        # Every later failure still stops everything after it, in both modes.
        for mode in ("signed", "unsigned"):
            for broken, stopped in (("tag", after - {"tag"}), ("assets", {"images", "sign", "publish"}),
                                    ("images", {"sign", "publish"}), ("sign", {"publish"})):
                with self.subTest(mode=mode, broken=broken):
                    run = self.simulate_publication(mode, failing={broken})
                    self.assertEqual({run[n] for n in stopped}, {"skipped"})

    def test_unsigned_windows_dist_comes_only_from_the_release_tree(self):
        """With windows-sign skipped, the only dist-desktop-windows-x64 producer in the run is
        windows-distribution.yml's natively tested preview job (contents: read)."""
        dist = load("windows-distribution.yml")
        self.assertIn("dist-desktop-windows-x64", uploads(dist["jobs"]["preview"]))
        self.assertEqual(dist["jobs"]["preview"]["permissions"], {"contents": "read"})
        self.assertEqual(dist["jobs"]["preview"]["if"],
                         "needs.seed.outputs.mode == 'preview' || needs.seed.outputs.mode == 'unsigned-release'")
        sign = load("windows-sign.yml")
        self.assertIn("dist-desktop-windows-x64", uploads(sign["jobs"]["verify"]))
        self.assertNotIn("dist-desktop-windows-x64", uploads(dist["jobs"]["seed"]))

    def test_every_desktop_build_ships_and_runs_the_terminal_client(self):
        jobs = self.release["jobs"]
        for name in ("desktop-windows", "desktop-linux", "desktop-macos"):
            text = steps_text(jobs[name])
            self.assertNotIn("steps.tui", yaml.safe_dump(jobs[name]), name)  # no optional discovery
            self.assertRegex(text, r"cargo build --locked --release --target \S+ --bin metro-desktop --bin metro-server "
                                   r"--bin metro-tui", name)
            self.assertIn("--package metro-desktop --package metro-server --package metro-tui", text, name)
            self.assertRegex(text, r'--tui "\$rel[\\/]metro-tui(\.exe)?"', name)
            self.assertIn("--help", text[text.find("--tui"):], name)
            self.assertIn("Metro conversations", text, name)

    def test_rust_caches_are_written_by_main_only_and_never_reach_official_builds(self):
        """Official release runs never restore a cache, the Windows tests included (a
        release builds clean). The two jobs that only test upload no dist or seed
        artifact and stamp nothing, and the update builds never run on a release."""
        pin = "Swatinem/rust-cache@d1527c8f67ef9af357290475d4af4b0fab8f12e0"
        test_only = {"windows-tests", "windows-update-builds"}
        main_only = "${{ github.ref == 'refs/heads/main' }}"
        found = {}
        for file, wf in (("ci.yml", self.ci), ("release.yml", self.release), ("release-publish.yml", self.publish)):
            for name, job in wf["jobs"].items():
                for index, step in enumerate(job.get("steps", [])):
                    if "rust-cache" not in str(step.get("uses", "")):
                        continue
                    found.setdefault(file, set()).add(name)
                    self.assertEqual(step["uses"], pin, name)
                    self.assertEqual(step["with"]["save-if"], main_only, name)
                    # The toolchain is installed before the cache restores, and nothing compiles earlier.
                    before = " ".join(str(s.get("run", "")) for s in job["steps"][:index])
                    self.assertIn("rustup toolchain install", before, name)
                    self.assertNotRegex(before, r"cargo (build|test|clippy)", name)
                    if file != "ci.yml" and name != "windows-update-builds":  # that whole job is skipped on releases
                        self.assertEqual(step["if"], "${{ !inputs.release }}", name)
        self.assertEqual(found, {"ci.yml": {"rust"},
                                 "release.yml": {"desktop-linux", "desktop-windows", "desktop-macos"} | test_only})
        jobs = self.release["jobs"]
        for name in test_only:
            with self.subTest(job=name):
                self.assertFalse([u for u in uploads(jobs[name]) if u.startswith(("dist-", "seed-", "unsigned-"))])
                self.assertNotIn("METRO_RELEASE_CHANNEL", str(jobs[name]))
                self.assertNotIn("needs", jobs[name])  # they start at once
        self.assertEqual(uploads(jobs["windows-tests"]), [])
        self.assertEqual(jobs["windows-update-builds"]["if"], "${{ !inputs.release && inputs.update_tests }}")
        e2e, = [s for s in jobs["windows-update-builds"]["steps"] if "rust-cache" in str(s.get("uses", ""))]
        self.assertEqual(e2e["with"], {"key": "windows-update-e2e", "workspaces": ". -> target-e2e",
                                       "save-if": main_only})
        self.assertEqual({name: next(s["with"]["key"] for s in jobs[name]["steps"] if "rust-cache" in str(s.get("uses", "")))
                          for name in found["release.yml"] - {"windows-update-builds"}},
                         {"desktop-linux": "x86_64-unknown-linux-gnu", "desktop-windows": "x86_64-pc-windows-msvc",
                           "desktop-macos": "aarch64-apple-darwin",
                           "windows-tests": "x86_64-pc-windows-msvc-tests-debug"})
        # Every other use in release.yml is in a guarded step of an official build job.
        self.assertEqual((WF / "release.yml").read_text().count("rust-cache@"), 5)
        self.assertEqual((WF / "release.yml").read_text().count("if: ${{ !inputs.release }}\n        with:\n"
                                                                "          key: "), 4)

    def assert_ci_normal_build(self, steps):
        # Exempt only the exact isolated updater step, pinned at the end of the job.
        self.assertEqual(steps[-1], CI_UPDATER_FIXTURE)
        expected = ("cargo build --locked --bin metro-server --bin metro-runner --bin metro-connector "
                    "--bin metro-tui --bin metro-desktop")
        # Look throughout each script, not just at the start of a line: build
        # commands may have environment assignments or follow another command.
        builds = [i for i, step in enumerate(steps[:-1])
                  for _ in re.finditer(r"\bcargo[ \t]+build\b", step.get("run", "").replace("\\\n", ""))]
        self.assertEqual(len(builds), 1)
        self.assertEqual(steps[builds[0]]["run"], expected)
        return builds[0]

    def test_ci_rejects_extra_rust_builds(self):
        steps = self.ci["jobs"]["rust"]["steps"]
        build = "CARGO_INCREMENTAL=0 cargo build --locked --bin metro-runner --bin metro-desktop"
        for extra in (build, f"set -eu; {build}", f"{build}\npython3 tests/e2e/updates.py"):
            with self.subTest(extra=extra), self.assertRaises(AssertionError):
                self.assert_ci_normal_build([*steps[:-1], {"run": extra}, steps[-1]])
        with self.assertRaises(AssertionError):
            self.assert_ci_normal_build([*steps[:-1], {**steps[-1], "run": steps[-1]["run"] + build}])

    def test_ci_compiles_each_profile_once(self):
        steps = self.ci["jobs"]["rust"]["steps"]
        build = self.assert_ci_normal_build(steps)
        rust = [s.get("run", "") for s in steps]
        self.assertLess(build, rust.index("cargo test --locked --workspace"))
        self.assertEqual([r for r in rust if "--release" in r], [])
        linux = steps_text(self.release["jobs"]["desktop-linux"])
        self.assertNotIn("cargo test", linux)
        self.assertIn("cargo fetch --locked --target x86_64-unknown-linux-gnu", linux)
        self.assertIn("sys.version_info >= (3, 11)", linux)
        self.assertRegex(steps_text(self.release["jobs"]["desktop-macos"]),
                         r"cargo test --locked --release --target \S+ -p metro-desktop")
        # The Windows package build compiles only what it ships; its tests are windows-tests.
        self.assertNotIn("cargo test", steps_text(self.release["jobs"]["desktop-windows"]))
        self.assertNotIn("cargo build", steps_text(self.release["jobs"]["windows-tests"]))

    def test_native_windows_tests_use_release_profile_only_for_official_releases(self):
        job = self.release["jobs"]["windows-tests"]
        self.assertEqual(job["env"]["PROFILE_FLAG"], "${{ inputs.release && '--release' || '' }}")
        self.assertEqual(job["defaults"]["run"]["shell"], "pwsh")
        # An empty flag must splat as zero arguments, not as an empty argument.
        profile_args = "$profileArgs = @(if ($env:PROFILE_FLAG) { $env:PROFILE_FLAG })"
        prefix = "cargo test --locked @profileArgs --target x86_64-pc-windows-msvc "
        commands = []
        for step in job["steps"]:
            lines = step.get("run", "").splitlines()
            tests = [line for line in lines if line.startswith("cargo test ")]
            if tests:
                self.assertLess(lines.index(profile_args), lines.index(tests[0]), step["name"])
                self.assertNotIn("env", step, step["name"])  # don't override the job's flag
                commands.extend(tests)
        self.assertEqual(commands, [prefix + args for args in (
            "-p metro-desktop",
            "-p metro-connector --lib -- desktop::store::handoff_tests desktop::update::msi "
            "desktop::update::install::state_share_tests",
            "-p metro-release --lib -- win_rename",
            "-p metro-connector --test desktop_sign_in --test openai_oauth",
            "-p metro-connector --lib openai_oauth::store::tests",
            "-p metro-server --test desktop_local_runner --test desktop_tools --test desktop_runner",
        )])

    def test_alsa_headers_wherever_metro_desktop_builds_on_linux(self):
        """cpal (the desktop app's microphone) links ALSA on Linux."""
        build = (ROOT / "packaging/Dockerfile.build").read_text()
        linux = build.split(" AS linux\n", 1)[1].split("\nFROM ", 1)[0]
        self.assertIn("apt-get install -y --no-install-recommends libasound2-dev", linux)
        rust = self.ci["jobs"]["rust"]["steps"]
        alsa, = [s for s in rust if "libasound2-dev" in str(s.get("run", ""))]
        self.assertEqual(alsa["if"], "runner.environment != 'self-hosted'")
        clippy = [i for i, s in enumerate(rust) if "cargo clippy" in str(s.get("run", ""))][0]
        self.assertLess(rust.index(alsa), clippy)
        host = (ROOT / "ops/ci-hosts/linux/host-setup.sh").read_text()
        self.assertIn(" libasound2-dev ", host)

    def test_ci_runs_the_terminal_client_in_a_real_pty(self):
        rust = self.ci["jobs"]["rust"]["steps"]
        build = self.assert_ci_normal_build(rust)
        (index, pty), = [(i, s) for i, s in enumerate(rust) if "pty_qa.py" in s.get("run", "")]
        self.assertLess(build, index)
        self.assertLessEqual(pty["timeout-minutes"], 10)
        self.assertIn("python3 -B crates/tui/tests/pty_qa.py --bin-dir target/debug", pty["run"])
        self.assertIn("timeout --kill-after=", pty["run"])

    def test_ci_built_in_runner_task_fixture_uses_the_normal_build(self):
        rust = self.ci["jobs"]["rust"]["steps"]
        build = self.assert_ci_normal_build(rust)
        (index, fixture), = [(i, s) for i, s in enumerate(rust)
                             if "METRO_TEST_BUILTIN_DESKTOP_BIN" in s.get("run", "")]
        self.assertLess(build, index)
        self.assertEqual(fixture["run"],
                         "METRO_TEST_BUILTIN_DESKTOP_BIN=target/debug/metro-desktop "
                         "python3 tests/e2e/tasks.py --timeout 90")
        self.assertEqual(set(fixture), {"name", "run"})

    def test_ci_feature_fixtures_use_the_normal_build_once(self):
        jobs = self.ci["jobs"]
        rust = jobs["rust"]["steps"]
        build = self.assert_ci_normal_build(rust)
        for fixture, timeout in (("pages.py", 60), ("agent_pages.py", 90), ("web_search.py", 90),
                                 ("messaging.py", 60), ("meta_agent.py", 90), ("compaction.py", 60),
                                 ("folders.py", 120), ("chat_runner.py", 120)):
            path = f"tests/e2e/{fixture}"
            with self.subTest(fixture=fixture):
                (job, index, step), = [(name, i, step) for name, job in jobs.items()
                                       for i, step in enumerate(job.get("steps", []))
                                       if path in str(step.get("run", ""))]
                self.assertEqual(job, "rust")
                self.assertGreater(index, build)
                self.assertEqual(step["run"], f"python3 {path} --bin-dir target/debug --timeout {timeout}")
                self.assertEqual(set(step), {"name", "run"})  # no independent skip, override, or allowed failure

    def test_ci_updater_fixture_is_blocking_and_confined_to_one_step(self):
        ci = deepcopy(self.ci)
        rust = ci["jobs"]["rust"]
        # Last step, still subject to implicit success() and part of the required rust check.
        self.assertEqual(rust["steps"].pop(), CI_UPDATER_FIXTURE)
        self.assertNotIn("continue-on-error", rust)
        self.assertEqual(uploads(rust), [])
        for needle in E2E_RELEASE_WORKFLOW_MARKERS:
            self.assertNotIn(needle, yaml.safe_dump(ci))
        # The native Windows update tests' builds: one step of their own preview-only
        # release.yml job, own target dir, uploaded only as a non-dist artifact.
        release = deepcopy(self.release)
        win = release["jobs"]["windows-update-builds"]
        step, = [s for s in win["steps"] if "e2e-test-release" in str(s)]
        win["steps"].remove(step)
        self.assertEqual(win["runs-on"], "windows-2025")
        self.assertEqual(win["permissions"], {"contents": "read"})
        self.assertEqual(set(step), {"name", "timeout-minutes", "run"})
        self.assertIn("cargo build --offline --release --target x86_64-pc-windows-msvc --target-dir target-e2e "
                      "-p metro-desktop `\n    --features e2e-test-release --bin metro-desktop "
                      "--bin metro-ui-stub --example msi_update_ui\n", step["run"])
        self.assertEqual(step["run"].count("cargo build"), 1)
        self.assertIn("git checkout -- Cargo.toml Cargo.lock", step["run"])
        self.assertEqual(uploads(win), ["windows-update-e2e-builds"])
        upload, = [s for s in win["steps"] if "upload-artifact" in str(s.get("uses", ""))]
        self.assertEqual(upload["with"]["path"], "${{ runner.temp }}/windows-update-e2e-builds/")
        self.assertNotIn("target-e2e", str(upload))
        self.assertEqual(win["if"], "${{ !inputs.release && inputs.update_tests }}")
        self.assertNotIn("windows-update-builds", self.ci["jobs"])
        self.assertEqual(self.ci["jobs"]["package-smoke"]["needs"], ["workflows", "release-policy"])
        for needle in E2E_RELEASE_WORKFLOW_MARKERS:
            self.assertNotIn(needle, yaml.safe_dump(release))

    def test_windows_update_tests_run_only_on_previews_and_ship_nothing(self):
        dist = load("windows-distribution.yml")
        seed, updates = dist["jobs"]["seed"], dist["jobs"]["updates"]
        self.assertEqual(updates["if"], "needs.seed.outputs.mode == 'preview' && inputs.update_tests")
        spec = dist["on"]["workflow_call"]["inputs"]["update_tests"]
        self.assertEqual((spec["type"], spec["default"]), ("boolean", False))
        self.assertEqual(updates["runs-on"], "windows-2025")
        self.assertEqual(uploads(updates), ["windows-update-logs"])
        self.assertEqual({d["name"] for d in downloads(updates)},
                         {"windows-update-e2e-builds", "windows-update-msi-fixtures"})
        # The seed job uses the test builds only in preview mode, and only for the update fixtures.
        uses = [s for s in seed["steps"] if "update-builds" in str(s) or "update-fixtures" in str(s)]
        self.assertEqual(len(uses), 3)
        for s in uses:
            self.assertEqual(s["if"], "steps.mode.outputs.mode == 'preview' && inputs.update_tests")
        self.assertIn("windows-update-msi-fixtures", uploads(seed))
        for name, job in dist["jobs"].items():
            for u in uploads(job):
                if u.startswith("dist-"):
                    self.assertNotIn("update", str([s for s in job["steps"] if "upload-artifact" in str(s.get("uses", ""))
                                                    and s["with"]["name"] == u]), name)
        text = steps_text(updates)
        self.assertIn("packaging/windows_update_e2e.py", text)
        self.assertIn("test-msi-update.ps1", text)
        self.assertIn("-StandardUser", text)
        self.assertNotIn("cargo", text)

    def test_signer_and_image_contracts_line_up(self):
        signer = (WF / "sign-release-assets.yml").read_text()
        self.assertIn("name: release-assets", signer)
        self.assertIn("name: release-image-digests", signer)
        self.assertIn("name: signed-release-assets", signer)
        images = (WF / "release-images.yml").read_text()
        self.assertIn("name: release-image-digests", images)


if __name__ == "__main__":
    unittest.main()
